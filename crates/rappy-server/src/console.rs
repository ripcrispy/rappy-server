//! Commands typed into the web admin console. They use the same functions as the command line and in-game
//! moderators; moderation is audited with the actor `console`. Command lines are never logged (a licence command
//! carries an access key).

use crate::gc::Db;
use crate::ship::ShipHandle;
use crate::{backup, identity, moderation, reload};
use rusqlite::{Connection, OptionalExtension};
use std::path::PathBuf;

const ACTOR: &str = "console";

/// Every command: (group, usage, what it does). `help` and the console's autocomplete both read this table.
pub const COMMANDS: &[(&str, &str, &str)] = &[
    ("Players", "players", "who is online, where"),
    ("Players", "msg <who> <text>", "message one player"),
    (
        "Players",
        "warp <who> [floor]",
        "move a stuck player (default 0 = Pioneer 2 / Lab)",
    ),
    (
        "Players",
        "items <who>",
        "a player's tracked inventory (in a team)",
    ),
    (
        "Players",
        "give <who> <item>",
        "put an item or a set at a player's feet, e.g. Monomate x5",
    ),
    (
        "Players",
        "close <team number>",
        "close an empty team now; its floor items are lost",
    ),
    (
        "Players",
        "kick <who> [reason]",
        "disconnect a player (they can reconnect)",
    ),
    (
        "Players",
        "mute <who> [hours] [reason]",
        "stop a player's chat",
    ),
    ("Players", "unmute <who>", "lift a mute"),
    (
        "Players",
        "ban <who> [hours] [reason]",
        "ban an account (permanent without hours)",
    ),
    ("Players", "unban <who>", "lift a ban"),
    (
        "Players",
        "ipban <address or net> [hours] [reason]",
        "ban an address or network",
    ),
    ("Players", "ipunban <net>", "lift an IP ban"),
    ("Players", "ipbans", "list IP bans"),
    (
        "Players",
        "role <account> <player|moderator>",
        "give an account a role",
    ),
    ("Players", "ann <text>", "announce to everyone"),
    (
        "Players",
        "event <name> [lobby 1-15]",
        "holiday event (all lobbies without a lobby)",
    ),
    ("Accounts", "account add <name>", "create an account"),
    (
        "Accounts",
        "suspend <account>",
        "stop an account from logging in, until activated",
    ),
    ("Accounts", "activate <account>", "lift a suspension"),
    (
        "Accounts",
        "newkey <serial>",
        "replace a lost access key (the old one stops working)",
    ),
    (
        "Accounts",
        "license add <account> <serial> <access key>",
        "add a GameCube licence",
    ),
    (
        "Server",
        "challenge",
        "fastest Challenge runs, with the server's own clock",
    ),
    ("Server", "reload", "re-read the config and quests now"),
    ("Server", "backup", "write a backup (safe while running)"),
    ("Server", "backups", "list backups"),
    ("Server", "audit", "recent moderation actions"),
    ("Server", "help", "this list"),
];

fn help() -> String {
    let mut out = String::from("who = guild card number, character name or account name");
    let mut group = "";
    for &(g, usage, about) in COMMANDS {
        if g != group {
            out.push_str(&format!("\n{g}:"));
            group = g;
        }
        out.push_str(&format!("\n  {usage:<40} {about}"));
    }
    out
}

/// What the commands work on.
pub struct Context {
    pub db: Db,
    pub ship: ShipHandle,
    pub config_path: PathBuf,
    pub data_dir: PathBuf,
}

/// Run one command line; the text to show.
pub async fn run(ctx: &Context, line: &str) -> String {
    let line = line.trim();
    let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = rest.trim();
    if !cmd.is_empty() {
        tracing::info!(command = cmd, "web console command");
    }
    let result = match cmd {
        "" => Ok(String::new()),
        "help" | "?" => Ok(help()),
        "players" => Ok(players(ctx)),
        "msg" => message(ctx, rest).await,
        "warp" => warp(ctx, rest).await,
        "items" => match resolve(ctx, rest).await {
            Ok(gc) => ctx
                .ship
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .player_items(gc),
            Err(e) => Err(e),
        },
        "give" => give(ctx, rest).await,
        "close" => close(ctx, rest).await,
        "ann" if rest.is_empty() => Err("usage: ann <text>".into()),
        "ann" => {
            let notice = rappy_protocol::gc_game::text_message(format!("\tE{rest}").as_bytes());
            ctx.ship
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .announce(&notice);
            Ok("announced".into())
        }
        "event" => event(ctx, rest),
        "kick" | "mute" | "unmute" | "ban" | "unban" => moderate(ctx, cmd, rest).await,
        "ipban" | "ipunban" | "ipbans" | "role" | "audit" | "account" | "license" | "challenge"
        | "suspend" | "activate" | "newkey" => {
            let (db, cmd, rest) = (ctx.db.clone(), cmd.to_string(), rest.to_string());
            blocking(move || {
                database_command(
                    &mut db.lock().unwrap_or_else(|e| e.into_inner()),
                    &cmd,
                    &rest,
                )
            })
            .await
        }
        "reload" => match reload::load_blocking(ctx.config_path.clone()).await {
            Ok((cfg, content)) => {
                let n = content.quests.len();
                reload::apply(
                    &mut ctx.ship.lock().unwrap_or_else(|e| e.into_inner()),
                    &cfg,
                    content,
                );
                Ok(format!("reloaded ({n} quests)"))
            }
            Err(e) => {
                let mut ship = ctx.ship.lock().unwrap_or_else(|e| e.into_inner());
                ship.reload_problem = Some(e.clone());
                Err(format!("not reloaded: {e}"))
            }
        },
        "backup" => {
            let db_path = ctx.data_dir.join("rappy.sqlite3");
            let out = backup::default_path(&ctx.data_dir, "rappy");
            blocking(move || {
                backup::create(&db_path, &out)
                    .map(|bytes| format!("backup written: {} ({bytes} bytes)", out.display()))
                    .map_err(|e| e.to_string())
            })
            .await
        }
        "backups" => backup::list(&ctx.data_dir)
            .map(|list| {
                if list.is_empty() {
                    "no backups yet".into()
                } else {
                    list.iter()
                        .map(|b| format!("{:>10} bytes  {}", b.bytes, b.path.display()))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            })
            .map_err(|e| e.to_string()),
        _ => Err(format!("unknown command {cmd:?}; type help")),
    };
    result.unwrap_or_else(|e| format!("error: {e}"))
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(format!("failed: {e}")))
}

fn players(ctx: &Context) -> String {
    let snap = ctx
        .ship
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .admin_snapshot();
    if snap.players.is_empty() {
        return "nobody is online".into();
    }
    snap.players
        .iter()
        .map(|p| {
            let floor = p
                .floor
                .as_deref()
                .map(|f| format!(" ({f})"))
                .unwrap_or_default();
            format!(
                "{:>6}  {:<12} {}{floor}  {}",
                p.guild_card, p.name, p.place, p.ip
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A guild card from a number, an online character name or an account name.
async fn resolve(ctx: &Context, who: &str) -> Result<u32, String> {
    if who.is_empty() {
        return Err("say who (guild card number, character or account name)".into());
    }
    if let Ok(gc) = who.parse::<u32>() {
        return Ok(gc);
    }
    let online = ctx
        .ship
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .online_by_name(who.as_bytes());
    match online.as_slice() {
        [gc] => return Ok(*gc),
        [_, _, ..] => {
            return Err(format!(
                "several players are called {who}: use the guild card number"
            ));
        }
        [] => {}
    }
    let (db, name) = (ctx.db.clone(), who.to_string());
    blocking(move || {
        db.lock()
            .unwrap_or_else(|e| e.into_inner())
            .query_row(
                "SELECT id FROM accounts WHERE username = ?1",
                [&name],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no player or account called {name}"))
    })
    .await
}

fn split_who(rest: &str) -> (&str, &str) {
    let (who, rest) = rest.split_once(' ').unwrap_or((rest, ""));
    (who, rest.trim())
}

async fn message(ctx: &Context, rest: &str) -> Result<String, String> {
    let (who, text) = split_who(rest);
    if text.is_empty() {
        return Err("usage: msg <who> <text>".into());
    }
    let gc = resolve(ctx, who).await?;
    if ctx
        .ship
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .message_player(gc, text)
    {
        Ok("sent".into())
    } else {
        Err("that player is not online".into())
    }
}

async fn warp(ctx: &Context, rest: &str) -> Result<String, String> {
    let (who, floor) = split_who(rest);
    let floor = if floor.is_empty() {
        0
    } else {
        floor
            .parse::<u16>()
            .map_err(|_| "the floor is a number (0 = Pioneer 2 / Lab)")?
    };
    let gc = resolve(ctx, who).await?;
    ctx.ship
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .warp_player(gc, floor)
}

async fn give(ctx: &Context, rest: &str) -> Result<String, String> {
    let (who, item) = split_who(rest);
    if item.is_empty() {
        return Err("usage: give <who> <item>".into());
    }
    let gc = resolve(ctx, who).await?;
    let done = {
        let mut ship = ctx.ship.lock().unwrap_or_else(|e| e.into_inner());
        let sets = ship.item_sets.clone();
        let items = ship.catalog.parse(&ship.item_names, &sets, item)?;
        let set = sets.iter().find(|s| s.name.eq_ignore_ascii_case(item));
        ship.give_items(gc, &items, set.map(|s| s.name.as_str()))?
    };
    let (db, detail) = (ctx.db.clone(), done.clone());
    let audited = blocking(move || {
        let conn = db.lock().unwrap_or_else(|e| e.into_inner());
        moderation::audit(&conn, ACTOR, "give-item", &gc.to_string(), &detail)
            .map_err(|e| e.to_string())
    });
    // The item is already there, so a failure here must not look like one that can be tried again.
    if let Err(why) = audited.await {
        tracing::warn!(%why, "could not audit a given item");
    }
    Ok(done)
}

async fn close(ctx: &Context, rest: &str) -> Result<String, String> {
    // Not a number: 0 is no team, and the answer lists the empty ones.
    let gid = rest.parse().unwrap_or(0);
    let name = ctx
        .ship
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .close_empty_team(gid)?;
    let (db, team) = (ctx.db.clone(), name.clone());
    let audited = blocking(move || {
        let conn = db.lock().unwrap_or_else(|e| e.into_inner());
        moderation::audit(&conn, ACTOR, "close-team", &gid.to_string(), &team)
            .map_err(|e| e.to_string())
    });
    if let Err(why) = audited.await {
        tracing::warn!(%why, "could not audit a closed team");
    }
    Ok(format!("{name} is closed"))
}

fn event(ctx: &Context, rest: &str) -> Result<String, String> {
    let (name, lobby) = split_who(rest);
    let event = rappy_protocol::gc_lobby::event_for_name(name).ok_or_else(|| {
        format!(
            "events: {}",
            rappy_protocol::gc_lobby::EVENT_NAMES.join(", ")
        )
    })?;
    let mut ship = ctx.ship.lock().unwrap_or_else(|e| e.into_inner());
    if lobby.is_empty() {
        ship.set_all_lobby_events(event);
        return Ok(format!("every lobby: {name}"));
    }
    match lobby.parse::<usize>() {
        Ok(n @ 1..=15) => {
            ship.set_lobby_event(n - 1, event);
            Ok(format!("lobby {n}: {name}"))
        }
        _ => Err("the lobby is 1-15".into()),
    }
}

async fn moderate(ctx: &Context, cmd: &str, rest: &str) -> Result<String, String> {
    let (who, rest) = split_who(rest);
    let gc = resolve(ctx, who).await?;
    let (hours, reason) = match cmd {
        "mute" | "ban" => match rest.split_once(' ').map_or((rest, ""), |(a, b)| (a, b)) {
            (h, r) if h.parse::<u32>().is_ok() => (h.parse::<u32>().ok(), r.trim()),
            _ => (None, rest),
        },
        _ => (None, rest),
    };
    let reason = if reason.is_empty() {
        "web console"
    } else {
        reason
    }
    .to_string();
    let (db, cmd) = (ctx.db.clone(), cmd.to_string());
    blocking(move || {
        let mut conn = db.lock().unwrap_or_else(|e| e.into_inner());
        let (name, role) = moderation::account(&conn, gc)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no account with guild card {gc}"))?;
        let until = hours.map(|h| crate::clock::now() + i64::from(h) * 3600);
        let span = hours.map_or("permanently".to_string(), |h| format!("for {h} h"));
        let done = match cmd.as_str() {
            "kick" => {
                moderation::kick(&mut conn, ACTOR, &name, &reason).map(|()| "kicking".to_string())
            }
            "mute" => moderation::mute(&mut conn, ACTOR, &name, until, &reason)
                .map(|()| format!("muted {span}")),
            "unmute" => {
                moderation::unmute(&mut conn, ACTOR, &name, &reason).map(|()| "unmuted".into())
            }
            "ban" => moderation::ban(&mut conn, ACTOR, &name, until, &reason)
                .map(|()| format!("banned {span}")),
            _ => moderation::unban(&mut conn, ACTOR, &name, &reason).map(|()| "unbanned".into()),
        }
        .map_err(|e| e.to_string())?;
        let note = if role == "moderator" {
            " (a moderator)"
        } else {
            ""
        };
        Ok(format!(
            "{done}: {name}{note}, guild card {gc}; applies within a few seconds"
        ))
    })
    .await
}

fn database_command(conn: &mut Connection, cmd: &str, rest: &str) -> Result<String, String> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let e = |e: moderation::ModerationError| e.to_string();
    match (cmd, words.as_slice()) {
        ("ipban", [net, more @ ..]) => {
            let net: moderation::IpNet = net.parse()?;
            let (hours, reason) = match more {
                [h, r @ ..] if h.parse::<u32>().is_ok() => (h.parse::<u32>().ok(), r.join(" ")),
                r => (None, r.join(" ")),
            };
            let until = hours.map(|h| crate::clock::now() + i64::from(h) * 3600);
            let reason = if reason.is_empty() {
                "web console".into()
            } else {
                reason
            };
            moderation::ip_ban(conn, ACTOR, net, until, &reason).map_err(e)?;
            Ok(format!(
                "{net} banned; matching players are disconnected within a few seconds"
            ))
        }
        ("ipunban", [net]) => {
            let net: moderation::IpNet = net.parse()?;
            moderation::ip_unban(conn, ACTOR, net, "web console").map_err(e)?;
            Ok(format!("{net} unbanned"))
        }
        ("ipbans", []) => {
            let bans = moderation::active_ip_bans(conn).map_err(|e| e.to_string())?;
            Ok(if bans.is_empty() {
                "no IP bans in force".into()
            } else {
                bans.iter()
                    .map(|b| b.to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
        ("role", [account, role]) => {
            moderation::set_role(conn, ACTOR, account, role).map_err(e)?;
            Ok(format!("{account} is now a {role}"))
        }
        ("audit", []) => {
            let log = moderation::audit_log(conn, 20).map_err(|e| e.to_string())?;
            Ok(log
                .iter()
                .map(|a| {
                    let at = crate::clock::display(a.at);
                    format!(
                        "{at}  {:<10} {:<8} {:<16} {}",
                        a.actor, a.action, a.target, a.detail
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        ("challenge", []) => {
            let runs = crate::challenge::rankings(conn, 10).map_err(|e| e.to_string())?;
            if runs.is_empty() {
                return Ok("no Challenge stage finished here yet".into());
            }
            let line = |r: &crate::challenge::Ranked| {
                format!(
                    "{}  {}  (server clock {})  {}  {}",
                    r.stage,
                    r.time,
                    r.server_time,
                    crate::clock::display(r.at),
                    r.players.join(", ")
                )
            };
            Ok(runs.iter().map(line).collect::<Vec<_>>().join("\n"))
        }
        ("account", ["add", name]) => {
            let id = identity::create_account(conn, name).map_err(|e| e.to_string())?;
            Ok(format!("account {name} created (guild card {id})"))
        }
        ("license", ["add", account, serial, key]) => {
            let n = identity::parse_serial(serial)
                .ok_or("the serial is the game's 10 digits (12-3456-7890) or 8 hex digits")?;
            identity::add_gc_license(conn, account, n, key).map_err(|e| e.to_string())?;
            Ok(format!(
                "licence {} added to {account}",
                identity::serial_text(n)
            ))
        }
        ("suspend" | "activate", [account]) => {
            moderation::set_suspended(conn, ACTOR, account, cmd == "suspend").map_err(e)?;
            Ok(if cmd == "suspend" {
                format!(
                    "{account} is suspended; an online player is disconnected within a few seconds"
                )
            } else {
                format!("{account} is active again")
            })
        }
        ("newkey", [serial]) => {
            let n = identity::parse_serial(serial)
                .ok_or("the serial is the game's 10 digits (12-3456-7890) or 8 hex digits")?;
            let (account, key) =
                moderation::replace_access_key(conn, ACTOR, n).map_err(|e| e.to_string())?;
            Ok(format!(
                "new access key for {account}, serial {}: {key} (shown only now)",
                identity::serial_text(n)
            ))
        }
        _ => Err(format!("usage: see help ({cmd})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn context() -> (tempfile::TempDir, Context) {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("rappy.sqlite3")).unwrap();
        let ctx = Context {
            db: Arc::new(Mutex::new(conn)),
            ship: Arc::new(Mutex::new(crate::ship::Ship::default())),
            config_path: dir.path().join("rappy.toml"),
            data_dir: dir.path().to_path_buf(),
        };
        (dir, ctx)
    }

    #[tokio::test]
    async fn accounts_moderation_and_errors() {
        let (_dir, ctx) = context();
        let help = run(&ctx, "help").await;
        assert!(
            help.contains("warp <who> [floor]") && help.contains("Accounts:"),
            "{help}"
        );
        // Every command in the table is one `run` knows.
        for &(_, usage, _) in COMMANDS {
            let name = usage.split(' ').next().unwrap();
            assert!(!run(&ctx, name).await.contains("unknown command"), "{name}");
        }
        assert!(run(&ctx, "account add bob").await.contains("guild card 1"));
        let lic = run(&ctx, "license add bob 12-3456-7890 123456789012").await;
        assert!(lic.contains("12-3456-7890 added to bob"), "{lic}");
        assert!(
            run(&ctx, "ban bob 2 spamming")
                .await
                .contains("banned for 2 h: bob")
        );
        assert!(
            run(&ctx, "unban 1").await.contains("unbanned: bob"),
            "by guild card"
        );
        assert!(run(&ctx, "suspend bob").await.contains("bob is suspended"));
        assert!(run(&ctx, "activate bob").await.contains("active again"));
        let new = run(&ctx, "newkey 12-3456-7890").await;
        assert!(new.contains("for bob, serial 12-3456-7890: "), "{new}");
        let key = new.split(": ").nth(1).unwrap().split(' ').next().unwrap();
        assert!(
            !run(&ctx, "audit").await.contains(key),
            "keys are not audited"
        );
        assert!(run(&ctx, "role bob moderator").await.contains("moderator"));
        let audit = run(&ctx, "audit").await;
        assert!(
            audit.contains("console") && audit.contains("ban"),
            "{audit}"
        );
        assert!(run(&ctx, "ipban 203.0.113.0/24 1").await.contains("banned"));
        assert!(run(&ctx, "ipbans").await.contains("203.0.113.0/24"));
        assert!(
            run(&ctx, "kick nobody")
                .await
                .starts_with("error: no player or account")
        );
        assert!(run(&ctx, "warp bob").await.contains("not in a team"));
        let give = run(&ctx, "give bob Meseta x5").await;
        assert!(give.contains("not in a team"), "{give}");
        assert!(run(&ctx, "give bob").await.contains("usage"));
        assert!(run(&ctx, "close 1").await.contains("no team is empty"));
        assert!(run(&ctx, "msg bob hi").await.contains("not online"));
        assert!(run(&ctx, "event xmas 3").await.contains("lobby 3: xmas"));
        assert!(run(&ctx, "event party").await.starts_with("error: events:"));
        assert!(run(&ctx, "frobnicate").await.contains("unknown command"));
        assert_eq!(run(&ctx, "players").await, "nobody is online");
        assert!(run(&ctx, "backup").await.contains("backup written"));
        assert!(run(&ctx, "backups").await.contains("rappy-"));
    }
}
