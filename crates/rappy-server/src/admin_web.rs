//! Web admin console (`[admin]`): live log, commands (`console`), players and teams, moderation, config editor.
//!
//! Security: its own listener, loopback-only unless the config allows otherwise; one admin password (Argon2id,
//! `rappy-server admin set-password`; without one nobody gets in); a random session token in an HttpOnly,
//! SameSite=Strict cookie, valid for 12 h; 5 wrong passwords from an address, then one try per 30 s; every POST must
//! be JSON and same-origin. The page loads only its own script and style (strict Content-Security-Policy) and
//! inserts server data as text, never as HTML.

use crate::config::Config;
use crate::console::{self, Context};
use crate::countdown::{self, Countdown};
use crate::http::{self, Request};
use crate::log_hub::hub;
use crate::port_check::Ports;
use crate::{backup, item_moves, moderation, motd, news};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast::error::RecvError;
use tracing::{debug, info, warn};

/// The config file travels in a request body.
const MAX_BODY: usize = 256 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONNECTIONS: usize = 32;
const SESSION_LIFETIME: Duration = Duration::from_secs(12 * 60 * 60);
const COOKIE: &str = "rappy_admin";
const LOGIN_BURST: u32 = 5;
const LOGIN_WAIT: Duration = Duration::from_secs(30);
const LOG_PING: Duration = Duration::from_secs(15);

/// The page with the item pictures it shares with the public site.
static PAGE: LazyLock<String> = LazyLock::new(|| {
    include_str!("../assets/console.html")
        .replace("<!--icons-->", include_str!("../assets/icons.html"))
});
const SCRIPT: &str = include_str!("../assets/console.js");
const STYLE: &str = include_str!("../assets/console.css");
const ICON: &[u8] = include_bytes!("../assets/rappy-server.png");

struct Site {
    ctx: Context,
    started: Instant,
    /// Session token -> expiry.
    sessions: Mutex<HashMap<String, Instant>>,
    /// Wrong passwords per address: (count, last failure).
    failures: Mutex<HashMap<IpAddr, (u32, Instant)>>,
    /// The announced restart or shutdown.
    countdown: Mutex<Option<Countdown>>,
    /// The ports as configured at start (a change needs a restart), and whether they were reachable.
    ports: Mutex<Ports>,
}

pub async fn serve(listener: TcpListener, ctx: Context) {
    let ports = Config::load(&ctx.config_path)
        .map(|c| Ports::from_config(&c))
        .unwrap_or_default();
    let site = Arc::new(Site {
        ctx,
        ports: Mutex::new(ports),
        started: Instant::now(),
        sessions: Mutex::default(),
        failures: Mutex::default(),
        countdown: Mutex::default(),
    });
    let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                warn!(error = %e, "admin console accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            debug!(%peer, "admin console connection limit reached; refusing");
            continue;
        };
        let site = site.clone();
        tokio::spawn(async move {
            let _permit = permit;
            if let Err(e) = handle(stream, peer, &site).await {
                debug!(%peer, error = %e, "admin console connection ended");
            }
        });
    }
}

async fn handle(mut stream: TcpStream, peer: SocketAddr, site: &Site) -> std::io::Result<()> {
    let read =
        tokio::time::timeout(REQUEST_TIMEOUT, http::read_request(&mut stream, MAX_BODY)).await;
    let Ok(read) = read else { return Ok(()) };
    let response = match read? {
        Err(status) => json_response(status, &json!({ "error": http::reason(status) }), ""),
        Ok(req) if req.method == "GET" && req.path == "/api/log" && site.authed(&req) => {
            return stream_log(stream).await;
        }
        Ok(req) => route(req, peer.ip(), site).await,
    };
    stream.write_all(&response).await?;
    stream.shutdown().await
}

fn json_response(status: u16, body: &serde_json::Value, extra: &str) -> Vec<u8> {
    http::response(
        status,
        "application/json",
        extra,
        body.to_string().as_bytes(),
    )
}

fn error(status: u16, message: &str) -> Vec<u8> {
    json_response(status, &json!({ "error": message }), "")
}

impl Site {
    fn authed(&self, req: &Request) -> bool {
        let Some(token) = cookie(req) else {
            return false;
        };
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        sessions.retain(|_, expiry| *expiry > now);
        sessions.contains_key(token)
    }
}

/// The session token from the Cookie header.
fn cookie(req: &Request) -> Option<&str> {
    req.header("cookie")?
        .split(';')
        .find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

/// A POST is only taken from this site: JSON (a cross-site form cannot send it without the browser asking first)
/// and, when the browser says where it comes from, from this host.
fn same_origin_json(req: &Request) -> bool {
    let json = req
        .header("content-type")
        .is_some_and(|t| t.starts_with("application/json"));
    let origin_ok = match (req.header("origin"), req.header("host")) {
        (None, _) => true,
        (Some(origin), Some(host)) => {
            origin == format!("http://{host}") || origin == format!("https://{host}")
        }
        (Some(_), None) => false,
    };
    json && origin_ok
}

async fn route(req: Request, ip: IpAddr, site: &Site) -> Vec<u8> {
    let page_policy = "Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; \
                       connect-src 'self'; img-src 'self'; font-src 'self'; form-action 'none'; frame-ancestors 'none'; \
                       base-uri 'none'\r\n";
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") => {
            return http::response(
                200,
                "text/html; charset=utf-8",
                page_policy,
                PAGE.as_bytes(),
            );
        }
        ("GET", "/console.js") => {
            return http::response(200, "text/javascript; charset=utf-8", "", SCRIPT.as_bytes());
        }
        ("GET", "/console.css") => {
            return http::response(200, "text/css; charset=utf-8", "", STYLE.as_bytes());
        }
        ("GET", "/icon.png") => return http::response(200, "image/png", "", ICON),
        ("GET", path) if path.starts_with("/fonts/") => {
            return http::font(path).unwrap_or_else(|| error(404, "not found"));
        }
        _ => {}
    }
    if req.method == "POST" && !same_origin_json(&req) {
        return error(403, "requests must be JSON from this page");
    }
    if (req.method.as_str(), req.path.as_str()) == ("POST", "/api/login") {
        return login(&req, ip, site).await;
    }
    if !req.path.starts_with("/api/") {
        return error(404, "not found");
    }
    if !site.authed(&req) {
        return error(401, "log in first");
    }
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/session") => {
            let name = site
                .ctx
                .ship
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .admin_snapshot()
                .server;
            json_response(200, &json!({ "server": name }), "")
        }
        ("POST", "/api/logout") => {
            if let Some(token) = cookie(&req) {
                site.sessions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(token);
            }
            json_response(
                200,
                &json!({}),
                &format!("Set-Cookie: {COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0\r\n"),
            )
        }
        ("GET", "/api/commands") => {
            let commands: Vec<_> = console::COMMANDS
                .iter()
                .map(|&(group, usage, about)| json!({ "group": group, "usage": usage, "about": about }))
                .collect();
            json_response(
                200,
                &json!({
                    "commands": commands,
                    "events": rappy_protocol::gc_lobby::EVENT_NAMES,
                }),
                "",
            )
        }
        // A POST so that names searched for stay out of the address.
        ("POST", "/api/accounts") => {
            #[derive(Deserialize)]
            struct Search {
                query: String,
            }
            let Ok(search) = serde_json::from_slice::<Search>(&req.body) else {
                return error(400, "expected {\"query\": \"...\"}");
            };
            let found = blocking(site, move |conn| {
                crate::identity::search_accounts(conn, &search.query).map_err(|e| e.to_string())
            });
            match found.await {
                Ok(accounts) => json_response(
                    200,
                    &json!({ "accounts": accounts, "max": crate::identity::SEARCH_MAX }),
                    "",
                ),
                Err(e) => error(500, &e),
            }
        }
        ("GET", "/api/dashboard") => dashboard(site).await,
        ("POST", "/api/ports/check") => {
            let ports = site.ports.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let checked = tokio::task::spawn_blocking(move || ports.check()).await;
            match checked.unwrap_or_else(|e| Err(e.to_string())) {
                Ok(ports) => {
                    *site.ports.lock().unwrap_or_else(|e| e.into_inner()) = ports;
                    json_response(200, &json!({}), "")
                }
                Err(e) => error(502, &e),
            }
        }
        ("GET", "/api/moderation") => {
            let read = blocking(site, |conn| {
                let e = |e: rusqlite::Error| e.to_string();
                let ip_bans: Vec<_> = moderation::active_ip_bans(conn)
                    .map_err(e)?
                    .iter()
                    .map(|b| json!({ "network": b.network.to_string(), "until": b.until, "reason": b.reason }))
                    .collect();
                Ok(json!({
                    "accounts": moderation::restricted(conn).map_err(e)?,
                    "ip_bans": ip_bans,
                    "audit": moderation::audit_log(conn, AUDIT_SHOWN).map_err(e)?,
                }))
            });
            read.await
                .map_or_else(|e| error(500, &e), |v| json_response(200, &v, ""))
        }
        ("POST", "/api/news") => {
            #[derive(Deserialize)]
            struct News {
                text: String,
            }
            let Ok(news) = serde_json::from_slice::<News>(&req.body) else {
                return error(400, "expected {\"text\": \"...\"}");
            };
            match blocking(site, move |conn| news::add(conn, &news.text)).await {
                Ok(()) => json_response(200, &json!({}), ""),
                Err(e) => error(400, &e),
            }
        }
        ("POST", "/api/news/delete") => {
            #[derive(Deserialize)]
            struct Delete {
                id: i64,
            }
            let Ok(delete) = serde_json::from_slice::<Delete>(&req.body) else {
                return error(400, "expected {\"id\": 1}");
            };
            let done = blocking(site, move |conn| {
                news::delete(conn, delete.id).map_err(|e| e.to_string())
            });
            match done.await {
                Ok(true) => json_response(200, &json!({}), ""),
                Ok(false) => error(404, "no such news post"),
                Err(e) => error(500, &e),
            }
        }
        (_, path) if path.starts_with("/api/motd") => motd_api(&req, site).await,
        ("GET", "/api/items") => {
            let (catalog, sets) = {
                let ship = site.ctx.ship.lock().unwrap_or_else(|e| e.into_inner());
                (ship.catalog.clone(), ship.item_sets.clone())
            };
            let answer = json!({
                "items": catalog.entries,
                "sets": *sets,
                "specials": &crate::catalog::SPECIALS[..],
                "colors": &crate::growth::MAG_COLORS[..],
            });
            json_response(200, &answer, "")
        }
        ("POST", "/api/items") => preview_item(&req, site),
        ("GET", path) if path.starts_with("/api/inventory/") => {
            let gc = path.trim_start_matches("/api/inventory/").parse::<u32>();
            let Ok(gc) = gc else {
                return error(400, "expected /api/inventory/<guild card>");
            };
            let ship = site.ctx.ship.lock().unwrap_or_else(|e| e.into_inner());
            match ship.player_inventory(gc) {
                Ok(items) => {
                    let character = ship.player_character(gc);
                    json_response(200, &json!({ "items": items, "character": character }), "")
                }
                Err(e) => json_response(200, &json!({ "items": [], "note": e }), ""),
            }
        }
        ("POST", "/api/item-moves") => {
            #[derive(Deserialize)]
            struct Which {
                /// None: everyone.
                guild_card: Option<u32>,
                limit: u32,
            }
            let which = match body::<Which>(&req) {
                Ok(w) => w,
                Err(e) => return e,
            };
            let limit = which.limit.min(ITEM_MOVES_MAX);
            let read = blocking(site, move |conn| {
                let e = |e: rusqlite::Error| e.to_string();
                // One more than asked for tells whether there are older ones.
                let rows = item_moves::latest(conn, which.guild_card, limit + 1).map_err(e)?;
                Ok((rows, item_moves::players(conn).map_err(e)?))
            });
            let (rows, players) = match read.await {
                Ok(r) => r,
                Err(e) => return error(500, &e),
            };
            let names = {
                let ship = site.ctx.ship.lock().unwrap_or_else(|e| e.into_inner());
                ship.item_names.clone()
            };
            let more = rows.len() > limit as usize && limit < ITEM_MOVES_MAX;
            let moves: Vec<_> = rows
                .iter()
                .take(limit as usize)
                .map(|r| {
                    json!({
                        "at": r.at,
                        "guild_card": r.guild_card,
                        "player": r.player,
                        "team": r.team,
                        "place": r.place,
                        "what": r.what,
                        "item": r.item.as_ref().map(|i| crate::ship::admin_view::ItemView::new(i, &names)),
                        "note": r.note,
                    })
                })
                .collect();
            let answer = json!({ "moves": moves, "players": players, "more": more, "days": item_moves::KEEP_DAYS });
            json_response(200, &answer, "")
        }
        ("GET", "/api/state") => {
            let snapshot = site
                .ctx
                .ship
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .admin_snapshot();
            json_response(200, &serde_json::to_value(snapshot).unwrap_or_default(), "")
        }
        ("POST", "/api/command") => {
            #[derive(Deserialize)]
            struct Command {
                line: String,
            }
            match serde_json::from_slice::<Command>(&req.body) {
                Ok(c) => json_response(
                    200,
                    &json!({ "output": console::run(&site.ctx, &c.line).await }),
                    "",
                ),
                Err(_) => error(400, "expected {\"line\": \"...\"}"),
            }
        }
        ("GET", "/api/config") => match std::fs::read_to_string(&site.ctx.config_path) {
            Ok(text) => json_response(
                200,
                &json!({ "path": site.ctx.config_path.display().to_string(), "text": text }),
                "",
            ),
            Err(e) => error(500, &format!("cannot read the config: {e}")),
        },
        ("POST", "/api/config") => save_config(&req, site),
        _ => error(404, "not found"),
    }
}

/// Moderation actions listed on the Moderation tab.
const AUDIT_SHOWN: u32 = 100;
/// Most rows of the item history in one answer.
const ITEM_MOVES_MAX: u32 = 2000;
/// News posts and log problems on the dashboard.
const NEWS_SHOWN: u32 = 20;
const LOG_PROBLEMS_SHOWN: usize = 10;
/// Messages in the MOTD history.
const MOTD_SHOWN: u32 = 100;

/// Use the database off the async runtime.
async fn blocking<T: Send + 'static>(
    site: &Site,
    f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let db = site.ctx.db.clone();
    tokio::task::spawn_blocking(move || f(&db.lock().unwrap_or_else(|e| e.into_inner())))
        .await
        .unwrap_or_else(|e| Err(format!("failed: {e}")))
}

/// The body as JSON, or the answer to give.
fn body<T: serde::de::DeserializeOwned>(req: &Request) -> Result<T, Vec<u8>> {
    serde_json::from_slice(&req.body).map_err(|e| error(400, &format!("bad request: {e}")))
}

/// The picker's choices as an item: how it looks, its data for the `give` command, and why the player cannot use it.
fn preview_item(req: &Request, site: &Site) -> Vec<u8> {
    #[derive(Deserialize)]
    struct Choice {
        guild_card: u32,
        item: crate::catalog::Spec,
    }
    let choice = match body::<Choice>(req) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let ship = site.ctx.ship.lock().unwrap_or_else(|e| e.into_inner());
    let item = match ship.catalog.make(&choice.item) {
        Ok(i) => i,
        Err(why) => return error(400, &why),
    };
    let warnings = ship.tracked_character(choice.guild_card).map(|c| {
        let class = crate::characters::CLASS_NAMES
            .get(usize::from(c.class))
            .copied()
            .unwrap_or("this class");
        ship.catalog.warnings(&item, c, class)
    });
    let view = crate::ship::admin_view::ItemView::new(&item, &ship.item_names);
    let answer = json!({ "item": view, "warnings": warnings.unwrap_or_default() });
    json_response(200, &answer, "")
}

/// The MOTD tab: messages, tips and the restart countdown.
async fn motd_api(req: &Request, site: &Site) -> Vec<u8> {
    motd_answer(req, site).await.unwrap_or_else(|e| e)
}

async fn motd_answer(req: &Request, site: &Site) -> Result<Vec<u8>, Vec<u8>> {
    #[derive(Deserialize)]
    struct Which {
        id: i64,
    }
    #[derive(Deserialize)]
    struct Tips {
        enabled: bool,
        text: String,
    }
    #[derive(Deserialize)]
    struct Start {
        what: countdown::What,
        minutes: u32,
    }
    let done = || Ok(json_response(200, &json!({}), ""));
    let live = motd::live(&site.ctx.ship.lock().unwrap_or_else(|e| e.into_inner()));
    let widest = motd::widest(&live);
    let now = crate::clock::now();
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/motd") => {
            let read = blocking(site, move |conn| {
                let messages = motd::history(conn, MOTD_SHOWN, now);
                messages
                    .and_then(|m| Ok((m, motd::tips(conn)?)))
                    .map_err(|e| e.to_string())
            });
            let (messages, (tips_on, tips)) = read.await.map_err(|e| error(500, &e))?;
            let templates: Vec<_> = motd::TEMPLATES
                .iter()
                .map(|(kind, text)| json!({ "kind": kind, "text": text }))
                .collect();
            let colours: Vec<_> = motd::COLOURS
                .iter()
                .map(|(name, _, css)| json!({ "name": name, "css": css }))
                .collect();
            let details: Vec<_> = live
                .iter()
                .zip(&widest)
                .map(|((name, now), (_, most))| json!({ "name": name, "now": now, "widest": most }))
                .collect();
            let countdown = site.countdown.lock().unwrap_or_else(|e| e.into_inner());
            let countdown = countdown
                .as_ref()
                .filter(|c| c.at > now)
                .map(|c| json!({ "what": c.what, "at": c.at }));
            Ok(json_response(
                200,
                &json!({
                    "messages": messages,
                    "templates": templates,
                    "colours": colours,
                    "details": details,
                    "tips": { "enabled": tips_on, "text": tips },
                    "countdown": countdown,
                    "reminders": countdown::REMINDERS,
                    "max": motd::TEXT_MAX,
                    "lines": motd::LINES,
                    "line_width": motd::LINE_WIDTH,
                    "widths": motd::WIDTHS.as_slice(),
                }),
                "",
            ))
        }
        ("POST", "/api/motd") => {
            let new: motd::New = body(req)?;
            let add = move |conn: &rusqlite::Connection| motd::add(conn, &new, &widest, now);
            blocking(site, add).await.map_err(|e| error(400, &e))?;
            done()
        }
        ("POST", path @ ("/api/motd/show" | "/api/motd/hide" | "/api/motd/delete")) => {
            let which: Which = body(req)?;
            let act = match path {
                "/api/motd/show" => motd::show,
                "/api/motd/hide" => motd::hide,
                _ => motd::delete,
            };
            let found = blocking(site, move |conn| {
                act(conn, which.id).map_err(|e| e.to_string())
            });
            match found.await.map_err(|e| error(500, &e))? {
                true => done(),
                false => Err(error(404, "no such message")),
            }
        }
        ("POST", "/api/motd/tips") => {
            let tips: Tips = body(req)?;
            let set = move |conn: &rusqlite::Connection| {
                motd::set_tips(conn, tips.enabled, &tips.text, &widest)
            };
            blocking(site, set).await.map_err(|e| error(400, &e))?;
            done()
        }
        ("POST", "/api/motd/countdown") => {
            let start: Start = body(req)?;
            if !(1..=countdown::MINUTES_MAX).contains(&start.minutes) {
                let e = format!("choose 1 to {} minutes", countdown::MINUTES_MAX);
                return Err(error(400, &e));
            }
            let new = Countdown::start(site.ctx.ship.clone(), start.what, start.minutes);
            *site.countdown.lock().unwrap_or_else(|e| e.into_inner()) = Some(new);
            done()
        }
        ("POST", "/api/motd/countdown/cancel") => {
            let old = site
                .countdown
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some(old) = old.filter(|c| c.at > now) {
                old.cancel(&site.ctx.ship);
            }
            done()
        }
        _ => Err(error(404, "not found")),
    }
}

/// The server at a glance: uptime, counts, problems, backups and news.
async fn dashboard(site: &Site) -> Vec<u8> {
    let (quests, mut problems) = {
        let ship = site.ctx.ship.lock().unwrap_or_else(|e| e.into_inner());
        let reload = ship.reload_problem.iter();
        let mut problems: Vec<String> = reload
            .map(|e| format!("The last change to the config or quests was not loaded: {e}"))
            .collect();
        problems.extend(ship.content_problems.iter().cloned());
        (ship.quests.len(), problems)
    };
    // The file, not the running settings: automatic backups read it again at every check.
    let settings = Config::load(&site.ctx.config_path)
        .map(|c| c.backups)
        .unwrap_or_default();
    let log = hub().recent();
    let log: Vec<&String> = log
        .iter()
        .rev()
        .filter(|l| l.contains(" WARN ") || l.contains("ERROR "))
        .take(LOG_PROBLEMS_SHOWN)
        .collect();
    let data_dir = site.ctx.data_dir.clone();
    let read = blocking(site, move |conn| {
        let e = |e: rusqlite::Error| e.to_string();
        let count = |table: &str| {
            conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(e)
        };
        let news = news::latest(conn, NEWS_SHOWN).map_err(e)?;
        Ok((count("accounts")?, count("gc_characters")?, news))
    });
    let (accounts, characters, news) = match read.await {
        Ok(x) => x,
        Err(e) => return error(500, &e),
    };
    let backups =
        tokio::task::spawn_blocking(move || backup::list(&data_dir).map_err(|e| e.to_string()))
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
            .unwrap_or_else(|e| {
                problems.push(format!("Backups cannot be listed: {e}"));
                Vec::new()
            });
    let backups: Vec<_> = backups
        .iter()
        .rev()
        .map(|b| json!({ "name": b.name(), "bytes": b.bytes, "at": b.at }))
        .collect();
    json_response(
        200,
        &json!({
            "version": env!("CARGO_PKG_VERSION"),
            "uptime": site.started.elapsed().as_secs(),
            "quests": quests,
            "accounts": accounts,
            "characters": characters,
            "problems": problems,
            "log": log,
            "backups": backups,
            "backup_hours": settings.every_hours,
            "backup_keep": settings.keep,
            "news": news,
            "news_max": news::TEXT_MAX,
            "ports": *site.ports.lock().unwrap_or_else(|e| e.into_inner()),
        }),
        "",
    )
}

async fn login(req: &Request, ip: IpAddr, site: &Site) -> Vec<u8> {
    #[derive(Deserialize)]
    struct Login {
        password: String,
    }
    let Ok(login) = serde_json::from_slice::<Login>(&req.body) else {
        return error(400, "expected {\"password\": \"...\"}");
    };
    {
        let failures = site.failures.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&(count, last)) = failures.get(&ip)
            && count >= LOGIN_BURST
            && last.elapsed() < LOGIN_WAIT
        {
            return error(429, "too many wrong passwords; wait 30 seconds");
        }
    }
    let db = site.ctx.db.clone();
    let checked =
        tokio::task::spawn_blocking(move || crate::admin_auth::verify(&db, &login.password)).await;
    match checked {
        Ok(Ok(Some(true))) => {
            site.failures
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&ip);
            let mut bytes = [0u8; 32];
            if getrandom::fill(&mut bytes).is_err() {
                return error(500, "no randomness for a session");
            }
            let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            site.sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(token.clone(), Instant::now() + SESSION_LIFETIME);
            info!(%ip, "admin console login");
            json_response(
                200,
                &json!({}),
                &format!(
                    "Set-Cookie: {COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}\r\n",
                    SESSION_LIFETIME.as_secs()
                ),
            )
        }
        Ok(Ok(Some(false))) => {
            let mut failures = site.failures.lock().unwrap_or_else(|e| e.into_inner());
            let entry = failures.entry(ip).or_insert((0, Instant::now()));
            *entry = (entry.0 + 1, Instant::now());
            warn!(%ip, "admin console: wrong password");
            error(401, "wrong password")
        }
        Ok(Ok(None)) => error(
            503,
            "no admin password is set: run `rappy-server admin set-password` (or `rs admin set-password` in the tray's admin prompt)",
        ),
        Ok(Err(e)) => error(500, &format!("database error: {e}")),
        Err(e) => error(500, &format!("failed: {e}")),
    }
}

/// Check a new config and, if asked, save it (the old one kept as `.bak`). The running server picks it up through
/// `reload` within seconds.
fn save_config(req: &Request, site: &Site) -> Vec<u8> {
    #[derive(Deserialize)]
    struct Edit {
        text: String,
        save: bool,
    }
    let Ok(edit) = serde_json::from_slice::<Edit>(&req.body) else {
        return error(400, "expected {\"text\": \"...\", \"save\": true|false}");
    };
    if let Err(e) = Config::parse(&edit.text) {
        return json_response(200, &json!({ "ok": false, "error": e.to_string() }), "");
    }
    if !edit.save {
        return json_response(200, &json!({ "ok": true, "saved": false }), "");
    }
    let path = &site.ctx.config_path;
    let staged = path.with_extension("toml.new");
    let saved = std::fs::write(&staged, &edit.text)
        .and_then(
            |()| match std::fs::copy(path, path.with_extension("toml.bak")) {
                Ok(_) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            },
        )
        .and_then(|()| std::fs::rename(&staged, path));
    match saved {
        Ok(()) => {
            info!(path = %path.display(), "config saved from the admin console");
            json_response(200, &json!({ "ok": true, "saved": true }), "")
        }
        Err(e) => json_response(
            200,
            &json!({ "ok": false, "error": format!("not saved: {e}") }),
            "",
        ),
    }
}

/// The live log as Server-Sent Events: recent lines first, then new ones as they are written.
async fn stream_log(mut stream: TcpStream) -> std::io::Result<()> {
    stream
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\n\
              X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        )
        .await?;
    let mut rx = hub().subscribe();
    for line in hub().recent() {
        stream
            .write_all(format!("data: {line}\n\n").as_bytes())
            .await?;
    }
    let mut ping = tokio::time::interval(LOG_PING);
    loop {
        tokio::select! {
            r = rx.recv() => match r {
                Ok(line) => stream.write_all(format!("data: {line}\n\n").as_bytes()).await?,
                Err(RecvError::Lagged(n)) => stream.write_all(format!("data: [{n} lines skipped]\n\n").as_bytes()).await?,
                Err(RecvError::Closed) => return Ok(()),
            },
            _ = ping.tick() => stream.write_all(b": ping\n\n").await?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    async fn request(addr: SocketAddr, raw: String) -> (u16, String, String) {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(raw.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        let status = out[9..12].parse().unwrap();
        let (head, body) = out.split_once("\r\n\r\n").unwrap();
        (status, head.to_string(), body.to_string())
    }

    fn post(path: &str, body: &str, cookie: &str, origin: &str) -> String {
        format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: {origin}\r\nContent-Type: application/json\r\n\
             Cookie: {cookie}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    fn get(path: &str, cookie: &str) -> String {
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nCookie: {cookie}\r\n\r\n")
    }

    #[tokio::test]
    async fn login_sessions_and_the_api() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("rappy.sqlite3")).unwrap();
        let config_path = dir.path().join("rappy.toml");
        std::fs::write(&config_path, "[server]\nname = \"Rappy\"\n").unwrap();
        let ctx = Context {
            db: Arc::new(Mutex::new(conn)),
            ship: Arc::new(Mutex::new(crate::ship::Ship::default())),
            config_path: config_path.clone(),
            data_dir: dir.path().to_path_buf(),
        };
        let db = ctx.db.clone();
        {
            let (catalog, names) = crate::catalog::tests::catalog();
            let mut ship = ctx.ship.lock().unwrap();
            (ship.catalog, ship.item_names) = (Arc::new(catalog), Arc::new(names));
        }
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(serve(l, ctx));
        let origin = "http://127.0.0.1";

        let (status, head, page) = request(addr, get("/", "")).await;
        assert!(status == 200 && head.contains("script-src 'self'") && page.contains("console.js"));
        assert_eq!(
            request(addr, get("/api/state", "")).await.0,
            401,
            "no session"
        );
        let (status, _, body) =
            request(addr, post("/api/login", r#"{"password":"x"}"#, "", origin)).await;
        assert!(
            status == 503 && body.contains("set-password"),
            "no password set yet"
        );

        crate::admin_auth::set_password(&db.lock().unwrap(), "correct horse battery").unwrap();
        assert_eq!(
            request(
                addr,
                post("/api/login", r#"{"password":"wrong one!!"}"#, "", origin)
            )
            .await
            .0,
            401
        );
        let evil = request(
            addr,
            post(
                "/api/login",
                r#"{"password":"correct horse battery"}"#,
                "",
                "http://evil.test",
            ),
        )
        .await;
        assert_eq!(evil.0, 403, "another site's request");
        let (status, head, _) = request(
            addr,
            post(
                "/api/login",
                r#"{"password":"correct horse battery"}"#,
                "",
                origin,
            ),
        )
        .await;
        assert_eq!(status, 200);
        let cookie = head
            .lines()
            .find_map(|l| l.strip_prefix("Set-Cookie: "))
            .and_then(|c| c.split(';').next())
            .unwrap()
            .to_string();
        assert!(head.contains("HttpOnly; SameSite=Strict"));

        let (_, _, commands) = request(addr, get("/api/commands", &cookie)).await;
        assert!(
            commands.contains("warp <who> [floor]") && commands.contains("xmas"),
            "{commands}"
        );
        let (status, _, items) = request(addr, get("/api/items", &cookie)).await;
        assert!(status == 200 && items.contains("Berserk"), "{items}");
        let saber = r#"{"guild_card":7,"item":{"code":"000100","technique":null,"count":1,"grind":9,"special":5,
            "attributes":[20,0,0,0,35]}}"#;
        let (status, _, made) = request(addr, post("/api/items", saber, &cookie, origin)).await;
        assert!(status == 200 && made.contains("+9 · Heart"), "{made}");
        assert!(
            made.contains(r#""hex":"000100090500011405230000"#),
            "{made}"
        );
        let nothing = r#"{"guild_card":7,"item":{"code":"FFFFFF","count":1}}"#;
        let made = request(addr, post("/api/items", nothing, &cookie, origin)).await;
        assert!(
            made.0 == 400 && made.2.contains("choose an item"),
            "{made:?}"
        );
        let (_, _, inv) = request(addr, get("/api/inventory/7", &cookie)).await;
        assert!(
            inv.contains("not in one"),
            "a player who is not in a team: {inv}"
        );
        let (status, _, state) = request(addr, get("/api/state", &cookie)).await;
        assert!(status == 200 && state.contains("\"players\":[]"), "{state}");
        let (_, _, out) = request(
            addr,
            post(
                "/api/command",
                r#"{"line":"account add bob"}"#,
                &cookie,
                origin,
            ),
        )
        .await;
        assert!(out.contains("account bob created"), "{out}");
        let (_, _, made) = request(
            addr,
            post("/api/news", r#"{"text":"Hello\nthere"}"#, &cookie, origin),
        )
        .await;
        assert_eq!(made, "{}");
        let empty = post("/api/news", r#"{"text":" "}"#, &cookie, origin);
        assert_eq!(request(addr, empty).await.0, 400);
        let (_, _, dash) = request(addr, get("/api/dashboard", &cookie)).await;
        assert!(
            dash.contains(r#""accounts":1"#) && dash.contains(r"Hello\nthere"),
            "{dash}"
        );
        let motd = |path: &str, body: &str| request(addr, post(path, body, &cookie, origin));
        let new = r#"{"kind":"Event","text":"Boss night!"}"#;
        assert_eq!(motd("/api/motd", new).await.0, 200);
        let long = format!(r#"{{"kind":"Event","text":"{}"}}"#, "a".repeat(481));
        assert_eq!(motd("/api/motd", &long).await.0, 400);
        let (_, _, list) = request(addr, get("/api/motd", &cookie)).await;
        assert!(
            list.contains(r#""state":"showing""#)
                && list.contains("Boss night!")
                && list.contains(r#""max":480"#),
            "{list}"
        );
        assert_eq!(motd("/api/motd/hide", r#"{"id":1}"#).await.0, 200);
        let (_, _, list) = request(addr, get("/api/motd", &cookie)).await;
        assert!(list.contains(r#""state":"off""#), "{list}");
        for (path, status) in [("show", 200), ("delete", 200), ("show", 404)] {
            let path = format!("/api/motd/{path}");
            assert_eq!(motd(&path, r#"{"id":1}"#).await.0, status, "{path}");
        }
        let tips = r#"{"enabled":true,"text":"One\nTwo"}"#;
        assert_eq!(motd("/api/motd/tips", tips).await.0, 200);
        let count = |m: u32| format!(r#"{{"what":"restart","minutes":{m}}}"#);
        assert_eq!(motd("/api/motd/countdown", &count(0)).await.0, 400);
        assert_eq!(motd("/api/motd/countdown", &count(20)).await.0, 200);
        let (_, _, list) = request(addr, get("/api/motd", &cookie)).await;
        assert!(
            list.contains(r#""what":"restart""#) && list.contains(r"One\nTwo"),
            "{list}"
        );
        assert_eq!(motd("/api/motd/countdown/cancel", "{}").await.0, 200);
        let (_, _, list) = request(addr, get("/api/motd", &cookie)).await;
        assert!(list.contains(r#""countdown":null"#), "{list}");
        {
            let db = db.lock().unwrap();
            let gc = crate::identity::create_account(&db, "mover").unwrap() as u32;
            let mut item = [0u8; 0x14];
            (item[0], item[16]) = (4, 50);
            let row = |item, note: &str| item_moves::Row {
                at: crate::clock::now(),
                guild_card: gc,
                player: "Ash".into(),
                team: "Hunters".into(),
                place: String::new(),
                what: "Dropped".into(),
                item,
                note: note.into(),
            };
            item_moves::save(&db, &[row(None, "older"), row(Some(item), "")]).unwrap();
        }
        let moves =
            |body: &'static str| request(addr, post("/api/item-moves", body, &cookie, origin));
        let (_, _, one) = moves(r#"{"guild_card":null,"limit":1}"#).await;
        assert!(
            one.contains("\"more\":true")
                && one.contains("\"detail\":\"50\"")
                && !one.contains("older"),
            "{one}"
        );
        let (_, _, none) = moves(r#"{"guild_card":99999,"limit":9}"#).await;
        assert!(
            none.contains("\"moves\":[]") && none.contains("Ash"),
            "{none}"
        );
        for path in ["/api/dashboard", "/api/moderation", "/api/motd"] {
            assert_eq!(request(addr, get(path, "")).await.0, 401);
        }
        let drop = || post("/api/news/delete", r#"{"id":1}"#, &cookie, origin);
        assert_eq!(request(addr, drop()).await.0, 200);
        assert_eq!(request(addr, drop()).await.0, 404);
        for line in ["ban bob 5 spam", "ipban 203.0.113.0/24"] {
            let body = format!(r#"{{"line":"{line}"}}"#);
            request(addr, post("/api/command", &body, &cookie, origin)).await;
        }
        let (_, _, held) = request(addr, get("/api/moderation", &cookie)).await;
        assert!(
            held.contains(r#""ban_reason":"spam""#)
                && held.contains("203.0.113.0/24")
                && held.contains(r#""action":"ip-ban""#),
            "{held}"
        );
        let find = |q: &str, cookie: &str| {
            let body = format!(r#"{{"query":"{q}"}}"#);
            request(addr, post("/api/accounts", &body, cookie, origin))
        };
        assert_eq!(find("bob", "").await.0, 401);
        assert!(find("BO", &cookie).await.2.contains(r#""username":"bob""#));
        assert!(find("nobody", &cookie).await.2.contains(r#""accounts":[]"#));
        let (_, _, cfg) = request(addr, get("/api/config", &cookie)).await;
        assert!(cfg.contains("[server]"));
        let bad = r#"{"text":"[server]\nnome = 1\n","save":true}"#;
        let (_, _, out) = request(addr, post("/api/config", bad, &cookie, origin)).await;
        assert!(out.contains("\"ok\":false"), "{out}");
        assert!(
            std::fs::read_to_string(&config_path)
                .unwrap()
                .contains("name = \"Rappy\""),
            "bad config not saved"
        );
        let good = r#"{"text":"[server]\nname = \"Rappy 2\"\n","save":true}"#;
        let (_, _, out) = request(addr, post("/api/config", good, &cookie, origin)).await;
        assert!(out.contains("\"saved\":true"), "{out}");
        assert!(
            std::fs::read_to_string(&config_path)
                .unwrap()
                .contains("Rappy 2")
        );
        assert!(
            dir.path().join("rappy.toml.bak").is_file(),
            "old config kept"
        );

        request(addr, post("/api/logout", "{}", &cookie, origin)).await;
        assert_eq!(
            request(addr, get("/api/state", &cookie)).await.0,
            401,
            "logged out"
        );
        for _ in 0..LOGIN_BURST {
            request(
                addr,
                post("/api/login", r#"{"password":"wrong one!!"}"#, "", origin),
            )
            .await;
        }
        assert_eq!(
            request(
                addr,
                post(
                    "/api/login",
                    r#"{"password":"correct horse battery"}"#,
                    "",
                    origin
                )
            )
            .await
            .0,
            429,
            "locked out for a while after five wrong passwords"
        );
    }
}
