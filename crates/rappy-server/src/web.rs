//! The public site: an Online page (news, players, teams and lobbies now, without addresses or guild cards), the
//! server's quests and items with links to the fan wikis' articles (`wiki`), characters and their profiles, Challenge
//! rankings, and a Register page where a visitor picks a name and gets a new account with a GameCube licence (serial
//! and access key), shown once. A small HTTP/1.1 subset, one request per connection, no cookies; one small script (Copy
//! buttons and search). It is plain HTTP: when it is reachable from outside, put an HTTPS reverse proxy in front (the
//! per-IP quota then needs the proxy to be the only client sharing an address, see TD-31).

use crate::challenge::{self, Ranked};
use crate::characters::{self, Summary};
use crate::game_data::ItemNames;
use crate::gc::Db;
use crate::growth::Character;
use crate::http::{self, Request, escape};
use crate::identity::{self, IdentityError};
use crate::news::{self, Post};
use crate::quests::{Mode, QuestIndex};
use crate::ship::{CharacterView, ItemView, PlayerView, QuestView, ShipHandle, Snapshot};
use crate::wiki;
use rappy_protocol::{gc_char, gc_lobby::CharData};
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
/// The item pictures (an SVG sprite), shared with the console.
const ICONS: &str = include_str!("../assets/icons.html");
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
        message(
            403,
            site,
            "",
            "No access",
            "This address may not use this site.",
        )
    } else {
        match http::read_request(&mut stream, MAX_BODY).await? {
            Ok(req) => route(req, ip, site).await,
            Err(status) => message(status, site, "", "Bad request", "Go back and try again."),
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
            let posts = read(site, |c| news::latest(c, NEWS_SHOWN)).await;
            let html = online(&snapshot, &posts.unwrap_or_default());
            shell(200, site, host, Tab::Online, &html)
        }
        ("GET", "/quests") => {
            let index = site
                .ship
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .quests
                .clone();
            shell(200, site, host, Tab::Quests, &quests(&index))
        }
        ("GET", "/items") => {
            let names = site
                .ship
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .item_names
                .clone();
            shell(200, site, host, Tab::Items, &items(&names))
        }
        ("GET", "/players") => {
            let playing = playing(site);
            let by_level = move |c: &rusqlite::Connection| {
                let list = characters::top(c, PLAYERS_MAX, |c| playing.contains_key(&key(c)))?;
                Ok((list, playing))
            };
            match read(site, by_level).await {
                Some((list, playing)) => {
                    shell(200, site, host, Tab::Players, &players(&list, &playing))
                }
                None => unavailable(site, host),
            }
        }
        ("GET", "/challenge") => match read(site, |c| challenge::rankings(c, RUNS_PER_STAGE)).await
        {
            Some(runs) => shell(200, site, host, Tab::Challenge, &rankings(&runs)),
            None => unavailable(site, host),
        },
        ("GET", path) if path.starts_with("/player/") => {
            let id = path["/player/".len()..].parse::<i64>().unwrap_or(0);
            match read(site, move |c| characters::public(c, id)).await {
                Some(Some((c, data))) => {
                    let names = site
                        .ship
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .item_names
                        .clone();
                    let equipment = data.map(|d| equipment(&d, &names)).unwrap_or_default();
                    let playing = playing(site);
                    let html = profile(&c, playing.get(&key(&c)), &equipment);
                    shell(200, site, host, Tab::Players, &html)
                }
                Some(None) => message(
                    404,
                    site,
                    host,
                    "No such character",
                    "It may have been deleted. See <a href=\"/players\">all characters</a>.",
                ),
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
        ("GET", path) if let Some(font) = http::font(path) => font,
        ("GET", "/site.js") => {
            http::response(200, "text/javascript; charset=utf-8", "", SCRIPT.as_bytes())
        }
        (_, "/" | "/register") => message(
            405,
            site,
            host,
            "Method not allowed",
            "Go back and try again.",
        ),
        _ => message(
            404,
            site,
            host,
            "Page not found",
            "See <a href=\"/\">who is online</a> or <a href=\"/register\">register</a>.",
        ),
    }
}

/// Who is online now: (account, character name) and the team's quest, if it plays one.
type Playing = HashMap<(i64, String), Option<QuestView>>;

fn playing(site: &Site) -> Playing {
    let s = site
        .ship
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .admin_snapshot();
    playing_in(&s)
}

fn playing_in(s: &Snapshot) -> Playing {
    let quest = |p: &PlayerView| {
        let team = s.teams.iter().find(|t| Some(t.id) == p.team)?;
        team.quest.clone()
    };
    s.players
        .iter()
        .map(|p| ((i64::from(p.guild_card), p.name.clone()), quest(p)))
        .collect()
}

fn key(c: &Summary) -> (i64, String) {
    (c.account_id, c.name.clone())
}

/// Characters on the Players page.
const PLAYERS_MAX: usize = 100;
const RUNS_PER_STAGE: u32 = 5;
/// News posts on the Online page.
const NEWS_SHOWN: u32 = 3;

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
    message(
        500,
        site,
        host,
        "Something went wrong",
        "Try again in a few minutes.",
    )
}

/// A page with nothing but a heading and one line. `text` is HTML.
fn message(status: u16, site: &Site, host: &str, title: &str, text: &str) -> Vec<u8> {
    let html = format!("<h1>{title}</h1><p>{text}</p>");
    shell(status, site, host, Tab::None, &html)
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

/// A name, linked to its wiki article if there is one. In a new tab: the Online page reloads itself.
fn guide(name: &str, url: Option<&str>) -> String {
    let name = escape(name);
    match url {
        Some(url) => format!(
            "<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{name}</a>",
            escape(url)
        ),
        None => name,
    }
}

/// A search box that `site.js` shows and wires to the page's lists.
fn search(what: &str) -> String {
    format!(
        "<div class=\"toolbar\" id=\"search\" hidden><input type=\"search\" placeholder=\"Search {what}\" \
         aria-label=\"Search {what}\"></div><p class=\"muted\" id=\"no-match\" role=\"status\" hidden>No {what} match. \
         Try a shorter name.</p>"
    )
}

/// The name of the Quests and Items pages together.
const GUIDE: &str = "Hunter's Guide";

/// The top of a Hunter's Guide page: its title and the links between its pages.
fn guide_head(active: Tab) -> String {
    let tab = |t: Tab, href: &str, label: &str| {
        let current = if t == active {
            " aria-current=\"page\""
        } else {
            ""
        };
        format!("<a href=\"{href}\"{current}>{label}</a>")
    };
    format!(
        "<h1>{GUIDE}</h1><nav class=\"tabs\" aria-label=\"{GUIDE}\">{}{}</nav>",
        tab(Tab::Quests, "/quests", "Quests"),
        tab(Tab::Items, "/items", "Items")
    )
}

/// The Quests page: what this server offers, by episode and category. Names only, not the quests' own texts.
fn quests(index: &QuestIndex) -> String {
    let head = guide_head(Tab::Quests);
    if index.is_empty() {
        return format!("{head}<p class=\"muted\">This server has no quests yet.</p>");
    }
    let mut html = format!(
        "{head}<p class=\"muted\">Choose a quest to read its guide on a fan wiki. You can join a team in the \
         middle of a quest marked <span class=\"badge running\">join anytime</span></p>{}",
        search("quests")
    );
    for (episode, mode, title) in [
        (1, Mode::Normal, "Episode I"),
        (2, Mode::Normal, "Episode II"),
        (1, Mode::Battle, "Battle, Episode I"),
        (2, Mode::Battle, "Battle, Episode II"),
        (1, Mode::Challenge, "Challenge, Episode I"),
        (2, Mode::Challenge, "Challenge, Episode II"),
        (1, Mode::Download, "Download to your memory card, Episode I"),
        (
            2,
            Mode::Download,
            "Download to your memory card, Episode II",
        ),
    ] {
        let categories = index.categories(mode, episode);
        if categories.is_empty() {
            continue;
        }
        html.push_str(&format!(
            "<section class=\"panel\" data-group><h2>{title}</h2><div class=\"quests\">"
        ));
        for category in categories {
            let list: String = index
                .in_category(mode, episode, category)
                .iter()
                .map(|q| {
                    let badge = if q.joinable {
                        " <span class=\"badge running\">join anytime</span>"
                    } else {
                        ""
                    };
                    format!(
                        "<li data-find>{}{badge}</li>",
                        guide(&q.name, wiki::quest(&q.name, q.mode))
                    )
                })
                .collect();
            html.push_str(&format!(
                "<section data-group><h3>{}</h3><ul>{list}</ul></section>",
                escape(category)
            ));
        }
        html.push_str("</div></section>");
    }
    html
}

/// The Items page: every item by type.
fn items(names: &ItemNames) -> String {
    let head = guide_head(Tab::Items);
    if names.is_empty() {
        return format!("{head}<p class=\"muted\">This server has no item list yet.</p>");
    }
    let kinds = names.by_kind();
    let jump: String = kinds
        .iter()
        .enumerate()
        .map(|(i, (_, kind, _))| format!("<a href=\"#type-{i}\">{kind}</a>"))
        .collect();
    let mut html = format!(
        "{ICONS}{head}<p class=\"muted\">Choose an item to read about it on a fan wiki.</p>{}\
         <nav class=\"jump\" aria-label=\"Item types\">{jump}</nav>",
        search("items")
    );
    for (i, (icon, kind, names)) in kinds.iter().enumerate() {
        let list: String = names
            .iter()
            .map(|n| {
                format!(
                    "<li data-find><svg class=\"icon small {icon}\" aria-hidden=\"true\"><use href=\"#icon-{icon}\"/></svg>\
                     <span class=\"text\">{}</span></li>",
                    guide(n, wiki::item(n))
                )
            })
            .collect();
        html.push_str(&format!(
            "<section class=\"panel\" data-group id=\"type-{i}\"><h2>{kind}</h2><ul class=\"inventory names\">{list}</ul></section>"
        ));
    }
    html
}

/// The Players page: who is online, then the others, by level, and the quests they are on. No account names, serials or guild cards.
fn players(list: &[Summary], playing: &Playing) -> String {
    if list.is_empty() {
        return "<h1>Players</h1><p class=\"muted\">Nobody has played here yet. <a href=\"/connect\">Be the \
                first</a>.</p>".into();
    }
    let rows: String = list
        .iter()
        .map(|c| {
            let now = playing.get(&key(c));
            let online = now.map_or("", |_| " <span class=\"badge running\">online</span>");
            let quest = now.and_then(|q| q.as_ref()).map_or_else(
                || "<td class=\"quest none\">–</td>".into(),
                |q| format!("<td class=\"quest\">{}</td>", guide(&q.name, q.wiki)),
            );
            format!(
                "<tr><td><a href=\"/player/{}\">{}</a>{online}</td>{quest}<td>{}</td><td>{}</td>\
                 <td class=\"optional\">{}</td><td class=\"optional\">{}</td><td class=\"optional\">{}</td></tr>",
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
        "<h1>Players</h1><p class=\"muted\">Characters that have played here: those online first, then by level \
         ({PLAYERS_MAX} at most). Choose one to see its stats and equipment, or a quest to read its guide.</p><div class=\"panel table-wrap\"><table class=\"players\"><thead><tr><th>Name</th><th class=\"quest\">Quest</th><th>Level</th><th>Class</th>\
         <th class=\"optional\">Section ID</th><th class=\"optional\">Time played here</th><th class=\"optional\">Last seen</th></tr></thead>\
         <tbody>{rows}</tbody></table></div>"
    )
}

/// One line of a `facts` list. `value` is HTML.
fn fact(label: &str, value: &str) -> String {
    format!("<div><dt>{label}</dt><dd>{value}</dd></div>")
}

/// What a character's or mag's stat does in the game; no two share a label.
/// The numbers are from pso-decomp's `TObjAction.cpp`, `TItemMag.cpp` and `PhotonBlastResults.cpp`.
fn stat_help(label: &str) -> &'static str {
    match label {
        "HP" => "Hit points. How much damage you can take before you fall.",
        "TP" => "Technique points. Casting a technique uses them up. Androids have none.",
        "ATP" => "Attack power. Raises the damage of your weapons.",
        "DFP" => "Defense power. Every 5 points take about 1 off the damage of each hit.",
        "MST" => {
            "Mental strength. Raises technique damage, healing and TP. You also need it to learn stronger techniques."
        }
        "ATA" => "Attack accuracy. Raises the chance that your attacks hit.",
        "EVP" => "Evasion. Every 5 points make enemy attacks 1% less likely to hit you.",
        "LCK" => {
            "Luck. Your chance of a critical hit, which does 1.5 times the damage. Every 5 points add 1%, up to 20%."
        }
        "DEF" => {
            "Mag defense. Each full level adds 1 DFP to its owner. The decimals show progress to the next level."
        }
        "POW" => {
            "Mag power. Each full level adds 2 ATP to its owner. The decimals show progress to the next level."
        }
        "DEX" => {
            "Mag dexterity. Each full level adds 0.5 ATA to its owner. The decimals show progress to the next level."
        }
        "MIND" => {
            "Mag mind. Each full level adds 2 MST to its owner. The decimals show progress to the next level."
        }
        "Synchro" => {
            "How well the mag and its owner work together, up to 120%. Makes most photon blasts stronger and the mag more likely to help in a fight. Feeding changes it, and falling in battle costs 5%."
        }
        "IQ" => {
            "How clever the mag is, up to 200. Makes photon blasts and the mag's own support techniques stronger. Feeding changes it."
        }
        "Photon blasts" => {
            "Special attacks and support the mag can release when its gauge is full. It can learn up to three as it evolves."
        }
        _ => "",
    }
}

/// A `fact` that explains itself on hover, keyboard focus or tap.
fn stat(label: &str, value: &str) -> String {
    format!(
        "<div tabindex=\"0\"><dt>{label}</dt><dd>{value}</dd><dd class=\"tip\">{}</dd></div>",
        stat_help(label)
    )
}

/// An item with its picture. `about` is plain text.
fn item_row(icon: &str, name: &str, url: Option<&str>, about: &str) -> String {
    format!(
        "<li><svg class=\"icon {icon}\" aria-hidden=\"true\"><use href=\"#icon-{icon}\"/></svg><div class=\"text\">\
         <div class=\"name\">{}</div><div class=\"gc\">{}</div></div></li>",
        guide(name, url),
        escape(about)
    )
}

/// What a character wears, its stats and its mag, as last saved. Nothing else it carries is shown.
fn equipment(data: &CharData, names: &ItemNames) -> String {
    let inventory = gc_char::inventory_items(data);
    let mut worn: Vec<_> = gc_char::equipped(data)
        .into_iter()
        .map(|at| inventory[at])
        .collect();
    worn.sort_by_key(|i| (i[0], i[1])); // weapon, armor, shield, units, mag
    let mag = worn.iter().find(|i| i[0] == 2);
    let c = CharacterView::new(&Character::new(data), mag, names, false);
    let stats: String = c
        .stats
        .iter()
        .map(|(name, value)| stat(name, &value.to_string()))
        .collect();
    let mut items: String = worn
        .iter()
        .filter(|i| i[0] != 2)
        .map(|i| {
            let v = ItemView::new(i, names);
            let about = match v.detail.as_str() {
                "" => v.kind.to_string(),
                detail => format!("{} · {detail}", v.kind),
            };
            item_row(v.icon, &v.name, v.wiki, &about)
        })
        .collect();
    items = match items.as_str() {
        "" => "<p class=\"muted\">Nothing equipped.</p>".into(),
        items => format!("<ul class=\"inventory\">{items}</ul>"),
    };
    let mag = c.mag.map_or_else(
        || "<p class=\"muted\">No mag equipped.</p>".into(),
        |m| {
            let mut about = format!("Level {} · {}", m.level, m.color);
            if !m.adds.is_empty() {
                about.push_str(&format!(" · adds {}", m.adds.join(", ")));
            }
            let blasts = match m.blasts.as_slice() {
                [] => "None yet".into(),
                blasts => escape(&blasts.join(", ")),
            };
            let stats: String = m
                .stats
                .iter()
                .map(|&(name, v)| stat(name, &format!("{}.{:02}", v / 100, v % 100)))
                .collect();
            format!(
                "<ul class=\"inventory\">{}</ul><dl class=\"facts stats\">{stats}{}{}{}</dl>",
                item_row("mag", &m.name, m.wiki, &about),
                stat("Synchro", &format!("{}%", m.synchro)),
                stat("IQ", &m.iq.to_string()),
                stat("Photon blasts", &blasts)
            )
        },
    );
    format!(
        "<section class=\"panel\"><h2>Stats</h2><dl class=\"facts stats\">{stats}</dl>\
         <p class=\"muted\">Without equipment. This page updates when the player enters a lobby or leaves a team.</p></section>\
         <section class=\"panel\"><h2>Equipped mag</h2>{mag}</section>\
         <section class=\"panel\"><h2>Equipped items</h2>{items}</section>"
    )
}

/// One character's page. `now` = online, and its quest; `equipment` is HTML.
fn profile(c: &Summary, now: Option<&Option<QuestView>>, equipment: &str) -> String {
    let online = now.map_or("", |_| " <span class=\"badge running\">online</span>");
    let quest = now.and_then(|q| q.as_ref()).map_or(String::new(), |q| {
        let name = guide(&q.name, q.wiki);
        format!("<div class=\"quest\"><dt>Quest</dt><dd>{name}</dd></div>")
    });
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
        "{ICONS}<h1>{}{online}</h1><dl class=\"panel facts\">{quest}{}{}{}{}{}{}</dl><div class=\"panels\">{equipment}\
         <section class=\"panel\"><h2>Best online Challenge times</h2>{times}</section></div>\
         <p class=\"calls\"><a href=\"/players\">All players</a></p>",
        escape(&c.name),
        fact("Level", &c.level.to_string()),
        fact("Class", c.class),
        fact("Section ID", c.section_id),
        fact("Time played here", &hours(c.play_seconds)),
        fact("First seen", &day(c.first_seen)),
        fact("Last seen", &day(c.updated_at)),
    )
}

/// The Challenge page: the fastest runs of each stage.
fn rankings(runs: &[Ranked]) -> String {
    if runs.is_empty() {
        return "<h1>Challenge mode</h1><p class=\"muted\">No stage has been finished here yet.</p>"
            .into();
    }
    let mut html = String::from(
        "<h1>Challenge mode</h1><p class=\"muted\">The fastest teams for each stage.</p><div class=\"cards\">",
    );
    for stage in runs.chunk_by(|a, b| a.stage == b.stage) {
        let list: String = stage
            .iter()
            .map(|r| {
                format!(
                    "<li><b>{}</b> {}<div class=\"gc\">{}</div></li>",
                    r.time,
                    escape(&r.players.join(", ")),
                    day(r.at)
                )
            })
            .collect();
        html.push_str(&format!(
            "<div class=\"card\"><h2>{}</h2><ol>{list}</ol></div>",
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
        return message(
            429,
            site,
            host,
            "Too many accounts",
            "This address has made as many accounts as it can today. Try again tomorrow.",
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
                    unavailable(site, host)
                }
            };
        }
        Err(e) => {
            refund(&site.quota, ip);
            warn!(error = %e, "web registration task failed");
            return unavailable(site, host);
        }
    };
    let shown = identity::serial_text(serial);
    info!(%ip, account = %name, serial = %shown, "account registered on the web page");
    page(
        200,
        site,
        host,
        &format!(
            "<h1>Your account is ready</h1>\
             <p class=\"note\"><b>Write these down now, {}.</b> The access key is stored only as a hash, so it cannot be \
             shown again.</p>\
             <dl class=\"keys\"><div class=\"card\"><dt>Serial number</dt><dd><span id=\"serial\">{shown}</span>{}</dd></div>\
             <div class=\"card\"><dt>Access key</dt><dd><span id=\"key\">{key}</span>{}</dd></div></dl>\
             <p>Enter both in Phantasy Star Online. If the game asks for a password, any will do.</p>\
             <p class=\"calls\"><a class=\"button\" href=\"/connect\">How to connect</a></p>",
            escape(&name),
            copy_button("serial"),
            copy_button("key")
        ),
    )
}

/// A button that `site.js` shows; it copies the text of the element with this id.
fn copy_button(id: &str) -> String {
    format!("<button type=\"button\" class=\"ghost small\" data-copy=\"{id}\" hidden>Copy</button>")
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
    let (invalid, error) = if error.is_empty() {
        ("", String::new())
    } else {
        (
            " aria-invalid=\"true\" autofocus",
            format!(
                "<p id=\"name-error\" class=\"error\" role=\"alert\">{}</p>",
                escape(error)
            ),
        )
    };
    format!(
        "<h1>Create an account</h1>\
         <p class=\"muted\">You get a serial number and access key for Phantasy Star Online Episode I &amp; II Plus \
         (GameCube).</p>\
         <form class=\"panel\" method=\"post\" action=\"/register\"><div class=\"field\">\
         <label for=\"username\">Account name</label>\
         <input id=\"username\" name=\"username\" value=\"{}\" maxlength=\"32\" required autocomplete=\"username\" \
         aria-describedby=\"name-hint name-error\"{invalid}>\
         <p id=\"name-hint\" class=\"hint\">1 to 32 letters, digits or symbols, no spaces.</p>{error}</div>\
         <button type=\"submit\">Create account</button></form>",
        escape(name)
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Online,
    Quests,
    Items,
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
        &format!("<div class=\"narrow\">{content}</div>"),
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

/// Credit for the articles that quests, items and maps link to.
const CREDITS: &str = "<footer><p>Guides are written by the communities of the \
    <a href=\"https://wiki.pioneer2.net/\" target=\"_blank\" rel=\"noopener noreferrer\">Ephinea PSO Wiki</a> and the \
    <a href=\"https://phantasystar.fandom.com/\" target=\"_blank\" rel=\"noopener noreferrer\">Phantasy Star Wiki</a>. \
    Thank you! They describe other versions of the game, so drops and rewards can differ here. This server is not \
    connected to either site.</p></footer>";

fn shell(status: u16, site: &Site, host: &str, active: Tab, content: &str) -> Vec<u8> {
    let name = escape(&site.name);
    let tab = |t: Tab, href: &str, label: &str| {
        // The Hunter's Guide is one link here; its pages have their own (`guide_head`).
        let here = t == active || (t == Tab::Quests && active == Tab::Items);
        let current = if here { " aria-current=\"page\"" } else { "" };
        format!("<a href=\"{href}\"{current}>{label}</a>")
    };
    let admin = site.admin.map_or(String::new(), |bind| {
        format!(
            "<a class=\"admin-link\" href=\"{}\">Admin console</a>",
            escape(&admin_url(bind, host))
        )
    });
    let title = match active {
        Tab::Quests => "Quests · ",
        Tab::Items => "Items · ",
        Tab::Players => "Players · ",
        Tab::Challenge => "Challenge · ",
        Tab::Connect => "How to connect · ",
        Tab::Register => "Register · ",
        Tab::Online | Tab::None => "",
    };
    // The Online page follows the server by reloading itself (no scripts).
    let refresh = if active == Tab::Online {
        "<meta http-equiv=\"refresh\" content=\"30\">"
    } else {
        ""
    };
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">{refresh}<title>{title}{name}</title>\
         <link rel=\"icon\" href=\"/icon.png\"><link rel=\"stylesheet\" href=\"/style.css\">\
         <script src=\"/site.js\" defer></script></head><body>\
         <a class=\"button skip\" href=\"#main\">Skip to content</a>\
         <header class=\"site\"><a class=\"brand\" href=\"/\"><img src=\"/icon.png\" alt=\"\" width=\"32\" height=\"32\">{name}</a>\
         <nav class=\"links\" aria-label=\"Pages\">{}{}{}{}{}{}</nav>{admin}</header>\
         <main id=\"main\" class=\"page\">{content}</main>{CREDITS}</body></html>",
        tab(Tab::Online, "/", "Online"),
        tab(Tab::Players, "/players", "Players"),
        tab(Tab::Quests, "/quests", GUIDE),
        tab(Tab::Challenge, "/challenge", "Challenge"),
        tab(Tab::Connect, "/connect", "How to connect"),
        tab(Tab::Register, "/register", "Register"),
    );
    http::response(
        status,
        "text/html; charset=utf-8",
        "Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
         font-src 'self'; form-action 'self'; \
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
                 {}</div>\
                 <p class=\"muted\">It points the game at {} instead of the original \
                 servers.</p>{port}{local}",
                ar_code(*a.ip()).join("\n"),
                copy_button("ar-code"),
                a.ip()
            )
        }
        None => {
            "<p class=\"note\">This server has not published its address yet; ask its operator.</p>"
                .into()
        }
    };
    format!(
        "<h1>How to connect</h1><section class=\"panel\"><h2>Phantasy Star Online Episode I &amp; II Plus in Dolphin</h2>\
         <p class=\"muted\">For the US disc (game ID <code>GPOE8P</code>). Other versions are not supported yet.</p>\
         <ol class=\"steps\">\
         <li><a href=\"/register\">Register</a> to get a serial number and access key.</li>\
         <li>In Dolphin: Config → GameCube → SP1 = <b>Broadband Adapter (HLE)</b>, and Config → General → \
         <b>Enable Cheats</b>.</li>\
         <li>Right-click the game → Properties → AR Codes → Add New, paste this code and tick it:{code}</li>\
         <li>In the game's network settings choose automatic IP, automatic DNS and no proxy, then go online.</li>\
         <li>Enter your serial number and access key. If the game asks for a password, any will do.</li>\
         <li><b>Before you close Dolphin</b>, choose <b>Quit Game</b> and wait for the character select screen. Otherwise \
         you can lose every item you don't have equipped.</li>\
         </ol></section>\
         <section class=\"panel\"><h2>Rappy</h2>\
         <p class=\"muted\">Rappy, our own client, is in development. Its download and setup will be here.</p></section>"
    )
}

/// "12-27" as "27 December".
fn date_words(month_day: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let words = month_day.split_once('-').and_then(|(m, d)| {
        let month = MONTHS.get(m.parse::<usize>().ok()?.checked_sub(1)?)?;
        Some(format!("{} {month}", d.parse::<u8>().ok()?))
    });
    words.unwrap_or_else(|| month_day.into())
}

/// Lobby event names as shown to visitors.
pub(crate) fn event_title(event: &str) -> &str {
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
fn online(s: &Snapshot, posts: &[Post]) -> String {
    let event = s.lobbies.first().map_or("none", |l| l.event);
    let running = s.teams.iter().filter(|t| t.quest.is_some()).count();
    let count =
        |n: usize, what: &str| -> String { format!("{n} {what}{}", if n == 1 { "" } else { "s" }) };
    let (headline, lead) = match s.players.len() {
        0 => (
            "Nobody is online right now".into(),
            "Make an account, connect and start a team.".into(),
        ),
        n => (
            format!("{} online", count(n, "player")),
            format!(
                "{}, {} running.",
                count(s.teams.len(), "team"),
                count(running, "quest")
            ),
        ),
    };
    let mut html = format!(
        "<h1>{headline}</h1><p class=\"lead\">{lead}</p>\
         <p class=\"calls\"><a class=\"button\" href=\"/register\">Create an account</a>\
         <a class=\"button ghost\" href=\"/connect\">How to connect</a></p>\
         <div class=\"online\"><div>"
    );

    if !s.players.is_empty() {
        html.push_str("<section class=\"boxes\"><h2>Teams</h2>");
        if s.teams.is_empty() {
            html.push_str("<p class=\"muted\">No teams right now. Teams appear here as soon as someone makes one.</p>");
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
                        guide(&q.name, q.wiki)
                    )
                });
                html.push_str(&format!(
                "<div class=\"card\"><h3>{}{badges}</h3><div class=\"gc\">Episode {} · {} · {:?} · {}/4</div>\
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

        html.push_str("</section><section class=\"panel\"><h2>Players</h2>");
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
                guide(p.floor.as_deref().unwrap_or(""), p.floor_wiki)
            ));
        }
        html.push_str("</tbody></table></div>");

        html.push_str("</section><section class=\"panel\"><h2>Lobbies</h2>");
        let busy: String = s
            .lobbies
            .iter()
            .filter(|l| l.players > 0)
            .map(|l| {
                format!(
                    "<span class=\"chip\">Lobby {} · {}</span>",
                    l.number, l.players
                )
            })
            .collect();
        if busy.is_empty() {
            html.push_str("<p class=\"muted\">Every lobby is empty.</p>");
        } else {
            html.push_str(&format!("<div class=\"chips\">{busy}</div>"));
        }
        html.push_str("</section>");
    }
    if !posts.is_empty() {
        html.push_str("<section class=\"panel\"><h2>News</h2><div class=\"rows\">");
        for p in posts {
            html.push_str(&format!(
                "<article><div class=\"text\"><div class=\"gc\">{}</div><p class=\"post\">{}</p></div></article>",
                day(p.at),
                escape(&p.text)
            ));
        }
        html.push_str("</div></section>");
    }
    if s.players.is_empty() && posts.is_empty() {
        html.push_str(
            "<p class=\"panel muted\">Teams and players appear here as soon as someone logs in.</p>",
        );
    }
    html.push_str("</div><aside class=\"panel\">");
    html.push_str("<h2>This server</h2><dl class=\"facts stacked\">");
    html.push_str(&match s.drop_rates {
        Some((drops, rares)) => fact("Drop rates", &format!("×{drops} drops, ×{rares} rares")),
        None => fact("Drop rates", "Original, from the team leader's game"),
    });
    if s.quests > 0 {
        html.push_str(&fact(
            "Quests",
            &format!("<a href=\"/quests\">{} to play</a>", s.quests),
        ));
    }
    html.push_str(&fact("Lobby event", event_title(event)));
    if let Some((event, from)) = &s.next_event {
        let next = format!("{} from {}", event_title(event), date_words(from));
        html.push_str(&fact("Next event", &next));
    }
    html.push_str("</dl><p class=\"gc\">This page updates every 30 seconds.</p></aside></div>");
    html
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[test]
    fn every_stat_is_explained_and_every_font_is_served() {
        let mut mag = [0; 20];
        mag[0] = 2;
        let c = Character::new(&[0; rappy_protocol::gc_lobby::CHAR_DATA_LEN]);
        let c = CharacterView::new(&c, Some(&mag), &ItemNames::default(), false);
        let labels = c.stats.iter().map(|s| s.0);
        let mag = c.mag.unwrap();
        for label in labels.chain(mag.stats.iter().map(|s| s.0)) {
            assert_ne!(stat_help(label), "", "{label}");
        }
        for url in STYLE.split("url(\"").skip(1) {
            let path = url.split('"').next().unwrap();
            assert!(http::font(path).is_some(), "{path}");
        }
    }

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

    /// The value shown after `label`.
    fn shown<'a>(page: &'a str, label: &str) -> &'a str {
        let rest = &page[page.find(label).unwrap()..];
        let rest = &rest[rest.find("<span id=").unwrap()..];
        let rest = &rest[rest.find('>').unwrap() + 1..];
        &rest[..rest.find("</span>").unwrap()]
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
        use crate::ship::{LobbyView, TeamView};
        let player = |gc, name: &str, place: &str| PlayerView {
            guild_card: gc,
            name: name.into(),
            ip: "203.0.113.9".into(),
            place: place.into(),
            team: Some(1),
            floor: Some("Forest 1".into()),
            floor_wiki: wiki::area("Forest 1"),
            level: Some(20),
            class: Some("HUmar".into()),
            section_id: None,
            muted: true,
            meseta: Some(5),
            item_warnings: 3,
        };
        let s = Snapshot {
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
                closes_in: None,
                quest: Some(QuestView {
                    number: 1,
                    name: "Magnitude of Metal".into(),
                    category: "x".into(),
                    wiki: Some("https://example.org/?a&b"),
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
            quests: 3,
            drop_rates: Some((1.5, 2.0)),
            next_event: Some(("newyear", "12-27".into())),
        };
        let post = Post {
            id: 1,
            at: 0,
            text: "<b>Hi".into(),
        };
        let html = online(&s, &[post]);
        let now = playing_in(&s);
        assert_eq!(
            now[&(42_000_002, "Bea".into())].as_ref().unwrap().name,
            "Magnitude of Metal"
        );
        let c = |id, name: &str| Summary {
            id,
            account_id: 42_000_000 + id,
            serial: 9,
            name: name.into(),
            class: "HUmar",
            section_id: "Viridia",
            level: 20,
            first_seen: 0,
            updated_at: 0,
            play_seconds: 0,
            challenge: vec![],
        };
        let link = "href=\"https://example.org/?a&amp;b\"";
        let list = players(&[c(2, "Bea"), c(3, "Bea"), c(2, "Other")], &now);
        assert_eq!(
            list.matches(link).count(),
            1,
            "only the character that plays: {list}"
        );
        assert_eq!(list.matches(">online<").count(), 1);
        let page = profile(&c(2, "Bea"), now.get(&key(&c(2, "Bea"))), "");
        assert!(page.contains(link) && page.contains(">online<"), "{page}");
        assert!(
            html.contains("×1.5 drops, ×2 rares") && html.contains("New Year from 27 December")
        );
        assert!(
            html.contains("&lt;b&gt;Hi") && html.contains("href=\"https://example.org/?a&amp;b\"")
        );
        assert!(html.contains("/w/Forest_1\""), "{html}");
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
        assert!(home.contains("Nobody is online") && home.contains("How to connect"));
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
        for (path, text) in [("/quests", "no quests yet"), ("/items", "no item list yet")] {
            let page = request(addr, &format!("GET {path} HTTP/1.1\r\n\r\n")).await;
            assert!(
                page.starts_with("HTTP/1.1 200 ") && page.contains(text),
                "{page}"
            );
            assert!(page.contains("Ephinea PSO Wiki"), "credited on every page");
        }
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
            // Wears a Saber +9 and a level 5 mag; carries a shield.
            data[0] = 3;
            for (slot, (flags, item)) in [
                (0x4C, [0, 1, 0, 9, 0, 0]),
                (0x44, [1, 2, 0, 0, 0, 0]),
                (0x4C, [2, 0, 5, 0, 0xF4, 1]),
            ]
            .into_iter()
            .enumerate()
            {
                let at = 4 + slot * 0x1C;
                data[at + 4] = flags;
                data[at + 8..at + 14].copy_from_slice(&item);
            }
            data[0x34C] = 35; // ATP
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
        let page = request(addr, &get("/player/1")).await;
        for part in [
            "HUmar",
            "<dt>ATP</dt><dd>35</dd>",
            "Saber · +9",
            "Level 5 · Red · adds +5 DFP",
            "<dt>DEF</dt><dd>5.00</dd>",
        ] {
            assert!(page.contains(part), "{part}: {page}");
        }
        assert!(!page.contains("Shield"), "carried, not worn: {page}");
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
