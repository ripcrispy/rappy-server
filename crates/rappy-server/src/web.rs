//! The public site: an Online page (players, teams and lobbies now, without addresses or guild cards), characters and
//! their profiles, Challenge rankings, and a Register page where a visitor picks a name and gets a new account with a GameCube licence (serial and access key), shown
//! once. A small HTTP/1.1 subset, one request per connection, no cookies; one small script (Copy buttons). It is plain HTTP: when it is
//! reachable from outside, put an HTTPS reverse proxy in front (the per-IP quota then needs the proxy to be the only
//! client sharing an address, see TD-31).

use crate::challenge::{self, Ranked};
use crate::characters::{self, Summary};
use crate::gc::Db;
use crate::http::{self, Request, escape};
use crate::identity::{self, IdentityError};
use crate::ship::ShipHandle;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tracing::{debug, info, warn};

const MAX_BODY: usize = 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONNECTIONS: usize = 64;
const QUOTA_WINDOW: Duration = Duration::from_secs(24 * 60 * 60);
const QUOTA_PRUNE_AT: usize = 1024;

struct Site {
    name: String,
    db: Db,
    ship: ShipHandle,
    per_ip: u32,
    /// `[admin] bind`, for a link to the web admin console.
    admin: Option<SocketAddr>,
    /// The GameCube login address players reach, for the Connect page.
    login: Option<SocketAddrV4>,
    /// Accounts made from each address since the window started.
    quota: Mutex<HashMap<IpAddr, (u32, Instant)>>,
}

/// The admin console's stylesheet (Dracula), shared so both sites look alike.
const STYLE: &str = include_str!("../assets/console.css");
const ICON: &[u8] = include_bytes!("../assets/rappy-server.png");
const SCRIPT: &str = include_str!("../assets/site.js");

/// Serve the site forever. `per_ip` = accounts one address may create per day.
pub async fn serve(
    listener: TcpListener,
    name: String,
    db: Db,
    ship: ShipHandle,
    per_ip: u32,
    admin: Option<SocketAddr>,
    login: Option<SocketAddrV4>,
) {
    let site = Arc::new(Site {
        name,
        db,
        ship,
        per_ip,
        admin,
        login,
        quota: Mutex::default(),
    });
    let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                warn!(error = %e, "web accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            debug!(%peer, "web connection limit reached; refusing");
            continue;
        };
        let site = site.clone();
        tokio::spawn(async move {
            let _permit = permit;
            match tokio::time::timeout(REQUEST_TIMEOUT, handle(stream, peer, &site)).await {
                Ok(Err(e)) => debug!(%peer, error = %e, "web connection failed"),
                Err(_) => debug!(%peer, "web request timed out"),
                Ok(Ok(())) => {}
            }
        });
    }
}

async fn handle(mut stream: TcpStream, peer: SocketAddr, site: &Site) -> std::io::Result<()> {
    let ip = peer.ip().to_canonical();
    let banned = site
        .ship
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_ip_banned(ip);
    let response = if banned {
        page(
            403,
            site,
            "",
            "<p>This address may not create accounts.</p>",
        )
    } else {
        match http::read_request(&mut stream, MAX_BODY).await? {
            Ok(req) => route(req, ip, site).await,
            Err(status) => page(status, site, "", "<p>Bad request.</p>"),
        }
    };
    stream.write_all(&response).await?;
    stream.shutdown().await
}

async fn route(req: Request, ip: IpAddr, site: &Site) -> Vec<u8> {
    let host = req.header("host").unwrap_or("");
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") => {
            let snapshot = site
                .ship
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .admin_snapshot();
            shell(200, site, host, Tab::Online, &online(&snapshot))
        }
        ("GET", "/players") => match read(site, |c| characters::top(c, PLAYERS_MAX)).await {
            Some(list) => shell(200, site, host, Tab::Players, &players(&list)),
            None => unavailable(site, host),
        },
        ("GET", "/challenge") => match read(site, |c| challenge::rankings(c, RUNS_PER_STAGE)).await
        {
            Some(runs) => shell(200, site, host, Tab::Challenge, &rankings(&runs)),
            None => unavailable(site, host),
        },
        ("GET", path) if path.starts_with("/player/") => {
            let id = path["/player/".len()..].parse::<i64>().unwrap_or(0);
            match read(site, move |c| characters::public(c, id)).await {
                Some(Some(c)) => shell(200, site, host, Tab::Players, &profile(&c)),
                Some(None) => shell(404, site, host, Tab::Players, "<p>No such character.</p>"),
                None => unavailable(site, host),
            }
        }
        ("GET", "/register") => page(200, site, host, &form("", "")),
        ("GET", "/connect") => shell(200, site, host, Tab::Connect, &connect(site.login)),
        ("POST", "/register") => register(&req.body, ip, site, host).await,
        ("GET", "/style.css") => {
            http::response(200, "text/css; charset=utf-8", "", STYLE.as_bytes())
        }
        ("GET", "/icon.png") => http::response(200, "image/png", "", ICON),
        ("GET", "/site.js") => {
            http::response(200, "text/javascript; charset=utf-8", "", SCRIPT.as_bytes())
        }
        (_, "/" | "/register") => page(405, site, host, "<p>Method not allowed.</p>"),
        _ => shell(
            404,
            site,
            host,
            Tab::None,
            "<p>Not found. <a href=\"/\">Who is online</a> or <a href=\"/register\">register</a>.</p>",
        ),
    }
}

/// Characters on the Players page.
const PLAYERS_MAX: usize = 100;
const RUNS_PER_STAGE: u32 = 5;

/// Read from the database off the async runtime; None (logged) if that fails.
async fn read<T: Send + 'static>(
    site: &Site,
    f: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T> + Send + 'static,
) -> Option<T> {
    let db = site.db.clone();
    tokio::task::spawn_blocking(move || f(&db.lock().unwrap_or_else(|e| e.into_inner())))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r.map_err(|e| e.to_string()))
        .inspect_err(|e| warn!(error = %e, "web page: database read failed"))
        .ok()
}

fn unavailable(site: &Site, host: &str) -> Vec<u8> {
    let text = "<p>Something went wrong. Try again later.</p>";
    shell(500, site, host, Tab::None, text)
}

/// "3 h 20 min".
fn hours(seconds: u32) -> String {
    match (seconds / 3600, seconds / 60 % 60) {
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// `2026-12-20`.
fn day(at: i64) -> String {
    let (y, m, d, ..) = crate::clock::utc(at);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The Players page: characters by level. No account names, serials or guild cards.
fn players(list: &[Summary]) -> String {
    if list.is_empty() {
        return "<h2>Characters</h2><p class=\"muted\">Nobody has played here yet.</p>".into();
    }
    let rows: String = list
        .iter()
        .map(|c| {
            format!(
                "<tr><td><a href=\"/player/{}\">{}</a></td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                c.id,
                escape(&c.name),
                c.level,
                c.class,
                c.section_id,
                hours(c.play_seconds),
                day(c.updated_at)
            )
        })
        .collect();
    format!(
        "<h2>Characters</h2><div class=\"table-wrap\"><table><thead><tr><th>Name</th><th>Level</th><th>Class</th>\
         <th>Section ID</th><th>Time played here</th><th>Last seen</th></tr></thead><tbody>{rows}</tbody></table>\
         </div><p class=\"muted\">The {PLAYERS_MAX} highest levels.</p>"
    )
}

/// One character's page.
fn profile(c: &Summary) -> String {
    let tile = |label: &str, value: &str| {
        format!(
            "<div class=\"card stat\"><div class=\"value\">{value}</div><div class=\"muted\">{label}</div></div>"
        )
    };
    let times = if c.challenge.is_empty() {
        "<p class=\"muted\">No stage finished online yet.</p>".into()
    } else {
        let chips: String = c
            .challenge
            .iter()
            .map(|&(stage, t)| {
                let (stage, time) = (challenge::stage_name(stage), challenge::time_text(t.into()));
                format!("<span class=\"chip\">{stage} · {time}</span>")
            })
            .collect();
        format!("<div class=\"chips\">{chips}</div>")
    };
    format!(
        "<h2>{}</h2><div class=\"stats\">{}{}{}{}</div>\
         <h2>Best online Challenge times</h2>{times}\
         <p class=\"muted\">First seen {}, last seen {}. <a href=\"/players\">All characters</a></p>",
        escape(&c.name),
        tile("level", &c.level.to_string()),
        tile("class", c.class),
        tile("Section ID", c.section_id),
        tile("played here", &hours(c.play_seconds)),
        day(c.first_seen),
        day(c.updated_at),
    )
}

/// The Challenge page: the fastest runs of each stage.
fn rankings(runs: &[Ranked]) -> String {
    if runs.is_empty() {
        return "<h2>Challenge mode</h2><p class=\"muted\">No stage has been finished here yet.</p>"
            .into();
    }
    let mut html = String::from("<h2>Challenge mode: fastest teams</h2><div class=\"cards\">");
    for stage in runs.chunk_by(|a, b| a.stage == b.stage) {
        let list: String = stage
            .iter()
            .map(|r| {
                format!(
                    "<li><b>{}</b> {}<div class=\"muted\">{}</div></li>",
                    r.time,
                    escape(&r.players.join(", ")),
                    day(r.at)
                )
            })
            .collect();
        html.push_str(&format!(
            "<div class=\"card\"><h3>{}</h3><ol>{list}</ol></div>",
            stage[0].stage
        ));
    }
    html.push_str("</div>");
    html
}

async fn register(body: &[u8], ip: IpAddr, site: &Site, host: &str) -> Vec<u8> {
    let Some(name) = form_value(body, "username") else {
        return page(400, site, host, &form("", "Choose an account name."));
    };
    let name = name.trim().to_string();
    if !reserve(&site.quota, ip, site.per_ip, Instant::now()) {
        return page(
            429,
            site,
            host,
            "<p>Too many accounts from this address today. Try again tomorrow.</p>",
        );
    }
    let (db, wanted) = (site.db.clone(), name.clone());
    let result = tokio::task::spawn_blocking(move || {
        identity::register_with_gc_license(
            &mut db.lock().unwrap_or_else(|e| e.into_inner()),
            &wanted,
        )
    })
    .await;
    let (serial, key) = match result {
        Ok(Ok(x)) => x,
        Ok(Err(e)) => {
            refund(&site.quota, ip);
            return match e {
                IdentityError::Invalid(why) => page(400, site, host, &form(&name, &why)),
                // The serial was checked free in the same transaction, so a constraint can only be the name.
                IdentityError::Sqlite(rusqlite::Error::SqliteFailure(f, _))
                    if f.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    page(409, site, host, &form(&name, "That name is taken."))
                }
                e => {
                    warn!(error = %e, "web registration failed");
                    page(
                        500,
                        site,
                        host,
                        "<p>Something went wrong. Try again later.</p>",
                    )
                }
            };
        }
        Err(e) => {
            refund(&site.quota, ip);
            warn!(error = %e, "web registration task failed");
            return page(
                500,
                site,
                host,
                "<p>Something went wrong. Try again later.</p>",
            );
        }
    };
    let shown = identity::serial_text(serial);
    info!(%ip, account = %name, serial = %shown, "account registered on the web page");
    page(
        200,
        site,
        host,
        &format!(
            "<p>Account <b>{}</b> is ready. In Phantasy Star Online, enter:</p>\
             <dl><dt>Serial number</dt><dd>{shown}</dd><dt>Access key</dt><dd>{key}</dd></dl>\
             <p><b>Write these down now.</b> The access key is stored only as a hash, so it cannot be shown again. \
             If the game asks for a password, any will do.</p>",
            escape(&name)
        ),
    )
}

/// Count one more account for `ip`; false if it already made `per_ip` in the window.
fn reserve(
    quota: &Mutex<HashMap<IpAddr, (u32, Instant)>>,
    ip: IpAddr,
    per_ip: u32,
    now: Instant,
) -> bool {
    let mut q = quota.lock().unwrap_or_else(|e| e.into_inner());
    if q.len() > QUOTA_PRUNE_AT {
        q.retain(|_, (_, start)| now.duration_since(*start) < QUOTA_WINDOW);
    }
    let entry = q.entry(ip).or_insert((0, now));
    if now.duration_since(entry.1) >= QUOTA_WINDOW {
        *entry = (0, now);
    }
    if entry.0 >= per_ip {
        return false;
    }
    entry.0 += 1;
    true
}

fn refund(quota: &Mutex<HashMap<IpAddr, (u32, Instant)>>, ip: IpAddr) {
    if let Some(e) = quota.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&ip) {
        e.0 = e.0.saturating_sub(1);
    }
}

/// First value of `key` in an `application/x-www-form-urlencoded` body; None if absent or badly encoded.
fn form_value(body: &[u8], key: &str) -> Option<String> {
    let decode = |s: &str| -> Option<String> {
        let mut out = Vec::new();
        let mut b = s.bytes();
        while let Some(c) = b.next() {
            out.push(match c {
                b'+' => b' ',
                b'%' => {
                    let hex = [b.next()?, b.next()?];
                    u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?
                }
                c => c,
            });
        }
        String::from_utf8(out).ok()
    };
    std::str::from_utf8(body)
        .ok()?
        .split('&')
        .find_map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(k)? == key).then(|| decode(v))
        })
        .flatten()
}

fn form(name: &str, error: &str) -> String {
    let error = if error.is_empty() {
        String::new()
    } else {
        format!("<p class=\"error\">{}</p>", escape(error))
    };
    format!(
        "<p>Create an account to get a serial number and access key for Phantasy Star Online Episode I &amp; II \
         Plus (GameCube).</p>{error}\
         <form method=\"post\" action=\"/register\">\
         <label for=\"username\">Account name</label>\
         <input id=\"username\" name=\"username\" value=\"{}\" maxlength=\"32\" required autocomplete=\"username\">\
         <button type=\"submit\">Create account</button></form>\
         <p class=\"muted\">1 to 32 letters, digits or symbols, no spaces.</p>",
        escape(name)
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Online,
    Players,
    Challenge,
    Connect,
    Register,
    None,
}

/// A Register page.
fn page(status: u16, site: &Site, host: &str, content: &str) -> Vec<u8> {
    shell(
        status,
        site,
        host,
        Tab::Register,
        &format!("<div class=\"card narrow wide\">{content}</div>"),
    )
}

/// The admin console's address as a link: its own IP, or the host this page was asked for when it listens on all.
fn admin_url(bind: SocketAddr, host: &str) -> String {
    let ip = bind.ip();
    let name = if ip.is_unspecified() {
        // The Host header without its port; only plain host names and addresses.
        let name = match host.strip_prefix('[') {
            Some(v6) => v6.split(']').next().map(|h| format!("[{h}]")),
            None => host.split(':').next().map(str::to_string),
        };
        name.filter(|n| {
            !n.is_empty()
                && n.chars()
                    .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
        })
        .unwrap_or_else(|| "127.0.0.1".into())
    } else if ip.is_ipv6() {
        format!("[{ip}]")
    } else {
        ip.to_string()
    };
    format!("http://{name}:{}/", bind.port())
}

fn shell(status: u16, site: &Site, host: &str, active: Tab, content: &str) -> Vec<u8> {
    let name = escape(&site.name);
    let tab = |t: Tab, href: &str, label: &str| {
        let current = if t == active {
            " aria-current=\"page\""
        } else {
            ""
        };
        format!("<a href=\"{href}\"{current}>{label}</a>")
    };
    let admin = site.admin.map_or(String::new(), |bind| {
        format!(
            "<a class=\"admin-link\" href=\"{}\">Admin console</a>",
            escape(&admin_url(bind, host))
        )
    });
    // The Online page follows the server by reloading itself (no scripts).
    let refresh = if active == Tab::Online {
        "<meta http-equiv=\"refresh\" content=\"30\">"
    } else {
        ""
    };
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">{refresh}<title>{name}</title>\
         <link rel=\"icon\" href=\"/icon.png\"><link rel=\"stylesheet\" href=\"/style.css\">\
         <script src=\"/site.js\" defer></script></head><body>\
         <header><img src=\"/icon.png\" alt=\"\" width=\"36\" height=\"36\"><h1>{name}</h1>{admin}</header>\
         <main><nav class=\"links\">{}{}{}{}{}</nav>{content}</main></body></html>",
        tab(Tab::Online, "/", "Online"),
        tab(Tab::Players, "/players", "Players"),
        tab(Tab::Challenge, "/challenge", "Challenge"),
        tab(Tab::Connect, "/connect", "How to connect"),
        tab(Tab::Register, "/register", "Register"),
    );
    http::response(
        status,
        "text/html; charset=utf-8",
        "Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
         form-action 'self'; \
         frame-ancestors 'none'\r\n",
        html.as_bytes(),
    )
}

/// The login address players reach, from the config: `gc_login.public_address`, else the `gc_login` bind address,
/// else (bound to all addresses) `dns.address` with the bind port.
pub fn login_address(cfg: &crate::config::Config) -> Option<SocketAddrV4> {
    let g = cfg.gc_login.as_ref()?;
    if let Some(a) = g.public_address {
        return Some(a);
    }
    let ip = match g.bind.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() => ip,
        _ => cfg.dns.as_ref()?.address,
    };
    Some(SocketAddrV4::new(ip, g.bind.port()))
}

/// Where the US Ep I&II Plus disc (GPOE8P) keeps the host name it dials, 32 bytes (docs/guides/DOLPHIN.md).
const GPOE8P_HOST_NAME: u32 = 0x8043_EDA0;
/// The port that disc dials; the code changes only the host name.
const GPOE8P_PORT: u16 = 9103;

/// Action Replay lines writing `ip` and a terminating zero over the disc's host name (`04xxxxxx` = 32-bit write to
/// `0x80xxxxxx`).
fn ar_code(ip: std::net::Ipv4Addr) -> Vec<String> {
    let mut text = ip.to_string().into_bytes();
    text.push(0);
    text.chunks(4)
        .zip((GPOE8P_HOST_NAME..).step_by(4))
        .map(|(chunk, at)| {
            let mut word = [0u8; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            format!(
                "{:08X} {:08X}",
                (at & 0x01FF_FFFF) | 0x0400_0000,
                u32::from_be_bytes(word)
            )
        })
        .collect()
}

/// The Connect page: Dolphin steps with this server's Action Replay code; later the Rappy client.
fn connect(login: Option<SocketAddrV4>) -> String {
    let code = match login {
        Some(a) => {
            let port = if a.port() == GPOE8P_PORT {
                String::new()
            } else {
                format!(
                    "<p class=\"note\">This server listens on port {}, but the disc dials port {GPOE8P_PORT}: ask its \
                     operator how to connect.</p>",
                    a.port()
                )
            };
            let local = if a.ip().is_loopback() {
                "<p class=\"note\">This server is set up for play on its own PC. Start Dolphin with \
                 <code>-C Dolphin.Core.BBA_BUILTIN_IP=127.0.0.2</code> so the console and the server have different \
                 addresses.</p>"
            } else {
                ""
            };
            format!(
                "<div class=\"code-wrap\"><pre id=\"ar-code\" class=\"card code\">{}</pre>\
                 <button type=\"button\" class=\"ghost small copy\" data-copy=\"ar-code\" hidden>Copy</button></div>\
                 <p class=\"muted\">It points the game at {} instead of the original \
                 servers.</p>{port}{local}",
                ar_code(*a.ip()).join("\n"),
                a.ip()
            )
        }
        None => {
            "<p class=\"note\">This server has not published its address yet; ask its operator.</p>"
                .into()
        }
    };
    format!(
        "<div class=\"connect\"><h2>Phantasy Star Online Episode I &amp; II Plus in Dolphin</h2>\
         <p>For the US disc (game ID <code>GPOE8P</code>). Other versions are not supported yet.</p>\
         <ol>\
         <li><a href=\"/register\">Register</a> to get a serial number and access key.</li>\
         <li>In Dolphin: Config → GameCube → SP1 = <b>Broadband Adapter (HLE)</b>, and Config → General → \
         <b>Enable Cheats</b>.</li>\
         <li>Right-click the game → Properties → AR Codes → Add New, paste this code and tick it:{code}</li>\
         <li>In the game's network settings choose automatic IP, automatic DNS and no proxy, then go online.</li>\
         <li>Enter your serial number and access key. If the game asks for a password, any will do.</li>\
         </ol>\
         <h2>Rappy</h2>\
         <p class=\"muted\">Rappy, our own client, is in development. Its download and setup will be here.</p></div>"
    )
}

/// Lobby event names as shown to visitors.
fn event_title(event: &str) -> &str {
    match event {
        "xmas" => "Christmas",
        "newyear" => "New Year",
        "val" => "Valentine's Day",
        "white" => "White Day",
        "easter" => "Easter",
        "spring" | "s-spring" => "Spring",
        "summer" | "s-summer" => "Summer",
        "fall" => "Autumn",
        "hallo" => "Halloween",
        "sonic" => "Sonic's birthday",
        "wedding" => "Wedding",
        _ => "None",
    }
}

/// The Online page: counts, teams and players. No addresses, guild cards or moderation details.
fn online(s: &crate::ship::Snapshot) -> String {
    let event = s.lobbies.first().map_or("none", |l| l.event);
    let running = s.teams.iter().filter(|t| t.quest.is_some()).count();
    let tile = |label: &str, value: String| {
        format!(
            "<div class=\"card stat\"><div class=\"value\">{value}</div><div class=\"muted\">{label}</div></div>"
        )
    };
    let mut html = format!(
        "<div class=\"stats\">{}{}{}{}</div>",
        tile("players online", s.players.len().to_string()),
        tile("teams", s.teams.len().to_string()),
        tile("quests running", running.to_string()),
        tile("lobby event", escape(event_title(event))),
    );

    html.push_str("<h2>Teams</h2>");
    if s.teams.is_empty() {
        html.push_str("<p class=\"muted\">No teams right now.</p>");
    } else {
        html.push_str("<div class=\"cards\">");
        for t in &s.teams {
            let names: Vec<String> = t
                .players
                .iter()
                .filter_map(|gc| s.players.iter().find(|p| p.guild_card == *gc))
                .map(|p| format!("<li>{}</li>", escape(&p.name)))
                .collect();
            let mut badges = String::new();
            if t.locked {
                badges.push_str("<span class=\"badge locked\">password</span>");
            }
            if t.solo {
                badges.push_str("<span class=\"badge locked\">one-person</span>");
            }
            let quest = t.quest.as_ref().map_or(String::new(), |q| {
                let (class, state) = if q.loading {
                    ("loading", "loading")
                } else {
                    ("running", "running")
                };
                format!(
                    "<div>Quest: {} <span class=\"badge {class}\">{state}</span></div>",
                    escape(&q.name)
                )
            });
            html.push_str(&format!(
                "<div class=\"card\"><h3>{}{badges}</h3><div class=\"muted\">Episode {} · {} · {:?} · {}/4</div>\
                 {quest}<ul>{}</ul></div>",
                escape(&t.name),
                t.episode,
                t.difficulty,
                t.mode,
                t.players.len(),
                names.concat()
            ));
        }
        html.push_str("</div>");
    }

    html.push_str("<h2>Players</h2>");
    if s.players.is_empty() {
        html.push_str("<p class=\"muted\">Nobody is online.</p>");
    } else {
        html.push_str(
            "<div class=\"table-wrap\"><table><thead><tr><th>Player</th><th>Character</th><th>Where</th>\
             <th>Map</th></tr></thead><tbody>",
        );
        for p in &s.players {
            let character = match (&p.class, p.level) {
                (Some(c), Some(l)) => format!("{} Lv.{l}", escape(c)),
                _ => String::new(),
            };
            html.push_str(&format!(
                "<tr><td>{}</td><td>{character}</td><td>{}</td><td>{}</td></tr>",
                escape(&p.name),
                escape(&p.place),
                escape(p.floor.as_deref().unwrap_or(""))
            ));
        }
        html.push_str("</tbody></table></div>");
    }

    html.push_str("<h2>Lobbies</h2><div class=\"chips\">");
    for l in &s.lobbies {
        html.push_str(&format!(
            "<span class=\"chip\">Lobby {} · {}</span>",
            l.number, l.players
        ));
    }
    html.push_str(
        "</div><p class=\"muted\">This page updates every 30 seconds. New here? <a href=\"/register\">Register</a> \
         to get a serial number and access key.</p>",
    );
    html
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[test]
    fn form_values() {
        assert_eq!(
            form_value(b"a=1&username=Rag%2BRappy+2", "username").as_deref(),
            Some("Rag+Rappy 2")
        );
        assert_eq!(form_value(b"username=", "username").as_deref(), Some(""));
        assert_eq!(form_value(b"other=1", "username"), None);
        assert_eq!(form_value(b"username=%zz", "username"), None);
        assert_eq!(form_value(b"username=%4", "username"), None);
        assert_eq!(
            escape("<b a=\"'&'\">"),
            "&lt;b a=&quot;&#39;&amp;&#39;&quot;&gt;"
        );
    }

    #[test]
    fn quota_per_address_and_day() {
        let q = Mutex::default();
        let (a, b) = (IpAddr::from([10, 0, 0, 1]), IpAddr::from([10, 0, 0, 2]));
        let t = Instant::now();
        assert!(reserve(&q, a, 2, t) && reserve(&q, a, 2, t));
        assert!(!reserve(&q, a, 2, t), "third from the same address");
        assert!(reserve(&q, b, 2, t), "other addresses are separate");
        refund(&q, a);
        assert!(reserve(&q, a, 2, t), "a failed registration does not count");
        assert!(reserve(&q, a, 2, t + QUOTA_WINDOW), "a new day");
    }

    async fn request(addr: SocketAddr, raw: &str) -> String {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(raw.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    fn post(name: &str) -> String {
        let body = format!("username={name}");
        format!(
            "POST /register HTTP/1.1\r\nHost: t\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    /// The text of the `<dd>` after `label`.
    fn shown<'a>(page: &'a str, label: &str) -> &'a str {
        let rest = &page[page.find(label).unwrap()..];
        let rest = &rest[rest.find("<dd>").unwrap() + 4..];
        &rest[..rest.find("</dd>").unwrap()]
    }

    #[test]
    fn ar_codes_write_the_address_over_the_host_name() {
        // The code tested live with Dolphin (docs/guides/DOLPHIN.md).
        assert_eq!(
            ar_code("127.0.0.3".parse().unwrap()),
            [
                "0443EDA0 3132372E",
                "0443EDA4 302E302E",
                "0443EDA8 33000000"
            ]
        );
        // "203.113.255.255" is 15 characters: the zero ends the fourth word.
        assert_eq!(
            ar_code("203.113.255.255".parse().unwrap())[3],
            "0443EDAC 32353500"
        );
        let page = connect(Some("127.0.0.3:9103".parse().unwrap()));
        assert!(page.contains("0443EDA8 33000000") && page.contains("BBA_BUILTIN_IP"));
        // The copied block holds only the code lines.
        let block = &page[page.find("id=\"ar-code\"").unwrap()..];
        let block = &block[block.find('>').unwrap() + 1..block.find("</pre>").unwrap()];
        assert_eq!(
            block,
            "0443EDA0 3132372E\n0443EDA4 302E302E\n0443EDA8 33000000"
        );
        assert!(page.contains("data-copy=\"ar-code\""));
        assert!(connect(Some("203.0.113.5:9100".parse().unwrap())).contains("dials port 9103"));
        assert!(connect(None).contains("ask its operator"));
    }

    #[test]
    fn the_connect_address_comes_from_the_config() {
        let at = |extra: &str| {
            let cfg =
                crate::config::Config::parse(&format!("[server]\nname = \"R\"\n{extra}")).unwrap();
            login_address(&cfg).map(|a| a.to_string())
        };
        assert_eq!(at(""), None, "no GameCube login");
        assert_eq!(
            at("[gc_login]\nbind = \"127.0.0.3:9103\"\n").as_deref(),
            Some("127.0.0.3:9103")
        );
        assert_eq!(
            at("[gc_login]\nbind = \"0.0.0.0:9103\"\n"),
            None,
            "all addresses, nothing else to go on"
        );
        let dns = "[dns]\nbind = \"0.0.0.0:53\"\naddress = \"198.51.100.7\"\n";
        assert_eq!(
            at(&format!("[gc_login]\nbind = \"0.0.0.0:9103\"\n{dns}")).as_deref(),
            Some("198.51.100.7:9103")
        );
        assert_eq!(
            at(&format!(
                "[gc_login]\nbind = \"0.0.0.0:9103\"\npublic_address = \"203.0.113.5:9103\"\n{dns}"
            ))
            .as_deref(),
            Some("203.0.113.5:9103"),
            "public_address wins"
        );
    }

    #[test]
    fn admin_links() {
        let at = |bind: &str, host: &str| admin_url(bind.parse().unwrap(), host);
        assert_eq!(
            at("127.0.0.1:8090", "example.org"),
            "http://127.0.0.1:8090/"
        );
        assert_eq!(
            at("0.0.0.0:8090", "example.org:8080"),
            "http://example.org:8090/"
        );
        assert_eq!(at("[::]:8090", "[::1]:8080"), "http://[::1]:8090/");
        assert_eq!(
            at("0.0.0.0:8090", "a\"b"),
            "http://127.0.0.1:8090/",
            "odd hosts are not echoed"
        );
    }

    #[test]
    fn the_online_page_shows_names_not_addresses() {
        use crate::ship::{LobbyView, PlayerView, QuestView, TeamView};
        let player = |gc, name: &str, place: &str| PlayerView {
            guild_card: gc,
            name: name.into(),
            ip: "203.0.113.9".into(),
            place: place.into(),
            team: Some(1),
            floor: Some("Forest 1".into()),
            level: Some(20),
            class: Some("HUmar".into()),
            section_id: None,
            muted: true,
            meseta: Some(5),
            item_warnings: 3,
        };
        let s = crate::ship::Snapshot {
            server: "Rappy".into(),
            players: vec![
                player(42_000_001, "<Ash>", "Hunters"),
                player(42_000_002, "Bea", "Hunters"),
            ],
            teams: vec![TeamView {
                id: 1,
                name: "Hunters".into(),
                episode: 1,
                difficulty: "Hard",
                mode: crate::quests::Mode::Normal,
                section_id: "Viridia".into(),
                event: "xmas",
                locked: true,
                solo: false,
                floor_items: 0,
                enemies: None,
                server_drops: false,
                players: vec![42_000_001, 42_000_002],
                quest: Some(QuestView {
                    number: 1,
                    name: "Magnitude of Metal".into(),
                    category: "x".into(),
                    loading: false,
                }),
            }],
            lobbies: vec![LobbyView {
                number: 1,
                players: 0,
                event: "xmas",
            }],
            item_warnings: vec![],
            item_enforce: false,
        };
        let html = online(&s);
        assert!(
            html.contains("&lt;Ash&gt;") && !html.contains("<Ash>"),
            "names are escaped"
        );
        assert!(
            html.contains("Magnitude of Metal")
                && html.contains("Christmas")
                && html.contains("2/4")
        );
        assert!(
            html.contains("HUmar Lv.20") && html.contains("Forest 1") && html.contains("password")
        );
        assert!(
            !html.contains("203.0.113.9") && !html.contains("42000001"),
            "no addresses or guild cards"
        );
    }

    #[tokio::test]
    async fn sign_up_gives_a_working_licence() {
        let dir = tempfile::tempdir().unwrap();
        let db: Db = Arc::new(Mutex::new(
            crate::db::open(&dir.path().join("t.sqlite3")).unwrap(),
        ));
        let ship = Arc::new(Mutex::new(crate::ship::Ship::new(b"Rappy")));
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let admin = "0.0.0.0:8090".parse().unwrap();
        tokio::spawn(serve(
            l,
            "Rappy <test>".into(),
            db.clone(),
            ship,
            2,
            Some(admin),
            None,
        ));

        let home = request(addr, "GET / HTTP/1.1\r\nHost: rappy.test:8080\r\n\r\n").await;
        assert!(home.starts_with("HTTP/1.1 200 ") && home.contains("Rappy &lt;test&gt;"));
        assert!(home.contains("Content-Security-Policy: default-src 'none'"));
        assert!(home.contains("Nobody is online.") && home.contains("players online"));
        assert!(
            home.contains("href=\"http://rappy.test:8090/\">Admin console"),
            "{home}"
        );
        let register = request(addr, "GET /register HTTP/1.1\r\nHost: t\r\n\r\n").await;
        assert!(
            register.contains("action=\"/register\"")
                && register.contains("aria-current=\"page\">Register")
        );
        let style = request(addr, "GET /style.css HTTP/1.1\r\n\r\n").await;
        assert!(style.starts_with("HTTP/1.1 200 ") && style.contains("--purple"));
        let script = request(addr, "GET /site.js HTTP/1.1\r\n\r\n").await;
        assert!(script.starts_with("HTTP/1.1 200 ") && script.contains("data-copy"));

        let made = request(addr, &post("Ragol")).await;
        assert!(made.starts_with("HTTP/1.1 200 "), "{made}");
        let serial: u32 = shown(&made, "Serial number")
            .replace('-', "")
            .parse()
            .unwrap();
        let key = shown(&made, "Access key");
        assert!(matches!(
            identity::verify_gc_license(&db, serial, key).unwrap(),
            identity::GcCheck::Ok { .. }
        ));

        // A character of that account, and a stage it finished.
        {
            let mut conn = db.lock().unwrap();
            let src = characters::Source {
                serial,
                profile: "t",
                sub_version: 1,
                format: 3,
            };
            let mut data = vec![0u8; characters::STORED_LEN];
            data[0x370..0x377].copy_from_slice(b"\tE<Ash>");
            characters::save_gc_character(&conn, &src, &data).unwrap();
            let run = challenge::Run {
                stage: 51,
                seconds: 754,
                server_seconds: 800,
                players: vec![(1, "<Ash>".into())],
            };
            challenge::save(&mut conn, &run).unwrap();
        }
        let get = |path: &str| format!("GET {path} HTTP/1.1\r\nHost: t\r\n\r\n");
        let list = request(addr, &get("/players")).await;
        assert!(
            list.contains("<a href=\"/player/1\">&lt;Ash&gt;</a>"),
            "{list}"
        );
        assert!(!list.contains("Ragol") && !list.contains(&serial.to_string()));
        assert!(request(addr, &get("/player/1")).await.contains("HUmar"));
        assert!(
            request(addr, &get("/player/9"))
                .await
                .starts_with("HTTP/1.1 404 ")
        );
        let ranks = request(addr, &get("/challenge")).await;
        assert!(
            ranks.contains("1c1") && ranks.contains("0:12:34") && ranks.contains("&lt;Ash&gt;")
        );

        let taken = request(addr, &post("ragol")).await;
        assert!(taken.starts_with("HTTP/1.1 409 ") && taken.contains("value=\"ragol\""));
        let bad = request(addr, &post("%3Cb%3E+x")).await;
        assert!(
            bad.starts_with("HTTP/1.1 400 ") && bad.contains("value=\"&lt;b&gt; x\""),
            "{bad}"
        );
        assert!(
            request(addr, &post("Pioneer"))
                .await
                .starts_with("HTTP/1.1 200 ")
        );
        assert!(
            request(addr, &post("Third"))
                .await
                .starts_with("HTTP/1.1 429 "),
            "two per address; failed tries did not count"
        );

        let big = format!(
            "POST /register HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY + 1
        );
        assert!(request(addr, &big).await.starts_with("HTTP/1.1 413 "));
        assert!(
            request(addr, "GET /x HTTP/1.1\r\n\r\n")
                .await
                .starts_with("HTTP/1.1 404 ")
        );
        assert!(
            request(addr, "PUT / HTTP/1.1\r\n\r\n")
                .await
                .starts_with("HTTP/1.1 405 ")
        );
    }
}
