//! Moderator chat commands: `$kick`, `$mute`, `$unmute`, `$ban`, `$unban`, `$ann`, and `$event` / `$allevent`
//! (newserv's lobby holiday events: this lobby / every lobby; not audited, they only change decorations), and `$gm`
//! (tell everyone who you are; `hide` / `show` your orange arrow and name). They need the `moderator` role
//! (migration 0006), read from the database on every use so a revoked role stops working at once. Actions go
//! through `moderation` like the CLI (audited, actor `mod:<username>`), so the 5 s enforcement tick applies them.

use crate::gc::Db;
use crate::moderation;
use crate::ship::{Place, Room, ShipHandle};
use rappy_protocol::gc_game;

pub fn is_mod_command(name: &[u8]) -> bool {
    matches!(
        name,
        b"kick" | b"mute" | b"unmute" | b"ban" | b"unban" | b"ann" | b"event" | b"allevent" | b"gm"
    )
}

/// What a command line asks for, parsed before any database work.
#[derive(Debug, PartialEq, Eq)]
struct Request {
    command: String,
    /// Guild card number of the target (resolved from a name if needed); None for `$ann`.
    target: Option<u32>,
    hours: Option<u32>,
    /// Reason for the audit log, or the announcement text.
    text: String,
    /// `$event` / `$allevent`: the event to set.
    event: Option<u8>,
}

/// `who [hours] [reason…]`, or the whole text for `$ann`. `who` is a guild card number or the name of an online
/// character; `resolve` maps a name to the matching online guild cards.
fn parse(name: &[u8], args: &[u8], resolve: impl Fn(&[u8]) -> Vec<u32>) -> Result<Request, String> {
    let command = String::from_utf8_lossy(name).into_owned();
    let args = String::from_utf8_lossy(args);
    if command == "ann" {
        if args.trim().is_empty() {
            return Err("Usage: $ann <text>".into());
        }
        return Ok(Request {
            command,
            target: None,
            hours: None,
            text: args.trim().to_owned(),
            event: None,
        });
    }
    if command == "gm" {
        let text = args.trim().to_ascii_lowercase();
        if !matches!(text.as_str(), "" | "show" | "hide") {
            return Err("Usage: $gm\nor $gm hide, $gm show".into());
        }
        return Ok(Request {
            command,
            target: None,
            hours: None,
            text,
            event: None,
        });
    }
    if matches!(command.as_str(), "event" | "allevent") {
        let event = rappy_protocol::gc_lobby::event_for_name(args.trim())
            .ok_or_else(|| format!("Usage: ${command} <event>\nnone xmas val easter\nhallo sonic newyear\nsummer white wedding\nfall s-spring s-summer\nspring"))?;
        return Ok(Request {
            command,
            target: None,
            hours: None,
            text: String::new(),
            event: Some(event),
        });
    }
    let mut words = args.split_whitespace().peekable();
    let Some(who) = words.next() else {
        return Err(format!("Usage: ${command} <guild card or name>"));
    };
    let target = match who.parse::<u32>() {
        Ok(gc) => gc,
        Err(_) => match resolve(who.as_bytes()).as_slice() {
            [gc] => *gc,
            [] => return Err(format!("No player named\n{who} is online.")),
            _ => {
                return Err(format!(
                    "Several players are named\n{who}: use the guild\ncard number."
                ));
            }
        },
    };
    let hours = if matches!(command.as_str(), "mute" | "ban") {
        words
            .next_if(|w| w.parse::<u32>().is_ok())
            .map(|w| w.parse().expect("checked"))
    } else {
        None
    };
    let reason = words.collect::<Vec<_>>().join(" ");
    Ok(Request {
        command,
        target: Some(target),
        hours,
        text: if reason.is_empty() {
            "in game".into()
        } else {
            reason
        },
        event: None,
    })
}

enum Outcome {
    Reply(String),
    Announce(String),
    Event {
        all: bool,
        event: u8,
    },
    /// `$gm`: None = announce, Some = hide the marker or show it.
    Gm {
        hide: Option<bool>,
    },
}

/// Run a moderator command for `actor` (guild card = account id) at `place`; returns the 0xB0 reply for the
/// moderator.
pub async fn run(
    db: &Db,
    ship: &ShipHandle,
    actor: u32,
    place: Place,
    name: &[u8],
    args: &[u8],
) -> Vec<u8> {
    let parsed = {
        let ship = ship.lock().unwrap_or_else(|e| e.into_inner());
        parse(name, args, |n| ship.online_by_name(n))
    };
    let outcome = match parsed {
        Err(e) => Err(e),
        Ok(req) => {
            let db = db.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = db.lock().unwrap_or_else(|e| e.into_inner());
                execute(&mut conn, actor, req)
            })
            .await
            .unwrap_or_else(|e| Err(format!("Failed: {e}")))
        }
    };
    let reply = match outcome {
        Ok(Outcome::Reply(text)) => text,
        Ok(Outcome::Announce(text)) => {
            let notice = gc_game::text_message(format!("\tE{text}").as_bytes());
            ship.lock()
                .unwrap_or_else(|e| e.into_inner())
                .announce(&notice);
            "Announced.".into()
        }
        Ok(Outcome::Gm { hide }) => {
            let mut ship = ship.lock().unwrap_or_else(|e| e.into_inner());
            match hide {
                None => {
                    ship.announce_moderator(actor);
                    "Everyone was told.".into()
                }
                Some(hide) => {
                    ship.hide_marker(actor, hide);
                    let state = if hide { "off" } else { "on" };
                    format!("GM arrow {state}. Your name\nfollows in the next lobby.")
                }
            }
        }
        Ok(Outcome::Event { all, event }) => {
            let mut ship = ship.lock().unwrap_or_else(|e| e.into_inner());
            let name = rappy_protocol::gc_lobby::EVENT_NAMES[usize::from(event)];
            match (all, place.0) {
                (true, _) => {
                    ship.set_all_lobby_events(event);
                    tracing::info!(actor, event = name, "all lobby events set");
                    format!("Every lobby: {name}.")
                }
                (false, Room::Lobby(lobby)) => {
                    ship.set_lobby_event(lobby, event);
                    tracing::info!(actor, lobby, event = name, "lobby event set");
                    format!("This lobby: {name}.")
                }
                (false, Room::Game(_)) => "\tC4Use $event in a lobby.".into(),
            }
        }
        Err(e) => format!("\tC4{e}"),
    };
    gc_game::text_message(format!("\tE{reply}").as_bytes())
}

fn execute(conn: &mut rusqlite::Connection, actor: u32, req: Request) -> Result<Outcome, String> {
    let db_err = |e: rusqlite::Error| format!("Database error: {e}");
    let (actor_name, role) = moderation::account(conn, actor)
        .map_err(db_err)?
        .ok_or("Your account is gone.")?;
    if role != "moderator" {
        return Err("Only moderators can\ndo that.".into());
    }
    if let Some(event) = req.event {
        return Ok(Outcome::Event {
            all: req.command == "allevent",
            event,
        });
    }
    if req.command == "gm" {
        return Ok(Outcome::Gm {
            hide: (!req.text.is_empty()).then_some(req.text == "hide"),
        });
    }
    let Some(target) = req.target else {
        return Ok(Outcome::Announce(req.text));
    };
    let (target_name, target_role) = moderation::account(conn, target)
        .map_err(db_err)?
        .ok_or_else(|| format!("No account with\nguild card {target}."))?;
    if target_role == "moderator" {
        return Err("Moderators cannot act\non moderators.".into());
    }
    let actor = format!("mod:{actor_name}");
    let until = req.hours.map(|h| crate::clock::now() + i64::from(h) * 3600);
    let span = req
        .hours
        .map_or("permanently".into(), |h| format!("for {h} h"));
    let reason = req.text.as_str();
    let (result, done) = match req.command.as_str() {
        "kick" => (
            moderation::kick(conn, &actor, &target_name, reason),
            "Kicking".to_string(),
        ),
        "mute" => (
            moderation::mute(conn, &actor, &target_name, until, reason),
            format!("Muted {span}:"),
        ),
        "unmute" => (
            moderation::unmute(conn, &actor, &target_name, reason),
            "Unmuted".into(),
        ),
        "ban" => (
            moderation::ban(conn, &actor, &target_name, until, reason),
            format!("Banned {span}:"),
        ),
        "unban" => (
            moderation::unban(conn, &actor, &target_name, reason),
            "Unbanned".into(),
        ),
        other => return Err(format!("Unknown command {other}.")),
    };
    result.map_err(|e| e.to_string())?;
    Ok(Outcome::Reply(format!(
        "{done}\n{target_name} (guild card {target}).\nApplies within a few seconds."
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_parsed_and_names_resolved() {
        let resolve = |n: &[u8]| match n {
            b"BOB" => vec![2],
            b"TWIN" => vec![3, 4],
            _ => vec![],
        };
        let p = |name: &[u8], args: &[u8]| parse(name, args, resolve);
        assert_eq!(
            p(b"ban", b"BOB 24 item duping").unwrap(),
            Request {
                command: "ban".into(),
                target: Some(2),
                hours: Some(24),
                text: "item duping".into(),
                event: None,
            }
        );
        let kick = p(b"kick", b"7 3").unwrap();
        assert_eq!(
            (kick.target, kick.hours, kick.text.as_str()),
            (Some(7), None, "3"),
            "kick takes no hours"
        );
        assert_eq!(p(b"mute", b"BOB").unwrap().text, "in game");
        assert!(p(b"mute", b"").unwrap_err().contains("Usage"));
        assert!(p(b"kick", b"NOBODY").unwrap_err().contains("online"));
        assert!(p(b"kick", b"TWIN").unwrap_err().contains("guild"));
        assert_eq!(p(b"ann", b"  restart at 9  ").unwrap().text, "restart at 9");
        assert!(p(b"ann", b"").is_err());
        assert!(is_mod_command(b"ann") && !is_mod_command(b"li"));
        assert_eq!(p(b"event", b" xmas ").unwrap().event, Some(1));
        assert_eq!(p(b"allevent", b"0").unwrap().event, Some(0));
        assert_eq!(p(b"gm", b" Hide ").unwrap().text, "hide");
        assert!(p(b"gm", b"off").unwrap_err().contains("Usage"));
        assert!(p(b"event", b"party").unwrap_err().contains("xmas"));
    }
}
