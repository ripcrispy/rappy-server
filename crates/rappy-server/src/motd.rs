//! Message of the day: written in the admin console, shown in the game's large message box (0xD5) after login, before
//! the main menu (tables of migrations 0012 and 0013). Every message is kept, to put up again.
//!
//! One message without times can be up. Messages with times come up over it by themselves and go again. With nothing
//! up, players can get a tip.
//!
//! In a text, `{yellow}`...`{/}` colours words and `{players}` and the like (`live`) stand for what is true at login.
//!
//! What fits is from pso-decomp (@5a79d15c, MIT, see `LICENSES/pso-decomp-MIT.txt`): `TAdScrollWinGC` opens a
//! 552 x 220 window, `TWindowItemString::measure_text` breaks lines at the width left inside it (anywhere, even in a
//! word), and `menu_font_char_advance_table` has the letters' widths. More than `LINES` lines need the C-stick.

use crate::gc::Db;
use crate::ship::Ship;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

/// About ten full lines of ordinary text.
pub const TEXT_MAX: usize = 480;
/// Lines of 20 in the 200 inside the window.
pub const LINES: usize = 10;
/// Frame 552, less 8 for the borders and 5 for the scroll bar.
pub const LINE_WIDTH: u32 = 539;

/// Widths of the characters from space to `~`.
pub const WIDTHS: [u8; 95] = [
    9, 7, 9, 13, 11, 15, 14, 7, 8, 8, 11, 11, 7, 11, 7, 11, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12,
    7, 7, 9, 11, 9, 10, 15, 13, 12, 13, 12, 11, 11, 13, 12, 8, 11, 12, 11, 15, 12, 13, 11, 13, 12,
    11, 13, 12, 13, 15, 12, 13, 11, 8, 11, 8, 8, 9, 8, 12, 11, 12, 11, 12, 10, 12, 11, 6, 9, 11, 6,
    14, 11, 12, 11, 11, 9, 11, 10, 11, 12, 15, 11, 11, 11, 9, 8, 9, 9,
];

/// Name in a text, digit of the game's colour code (`\tC6`), and the colour (pso-decomp `text_control_color_palette`; the
/// orange one pulses). Black and blue are left out: they cannot be read on the window.
pub const COLOURS: [(&str, char, &str); 7] = [
    ("yellow", '6', "#ffff00"),
    ("green", '2', "#00ff00"),
    ("cyan", '3', "#00ffff"),
    ("red", '4', "#ff0000"),
    ("pink", '8', "#ff8080"),
    ("violet", '9', "#8080ff"),
    ("orange", 'G', "#ffa500"),
];
/// Back to white.
const WHITE: char = '7';
/// While a text is laid out, a colour change is one character of no width: this plus the code's place in ASCII.
const COLOUR_MARK: u32 = 0xE000;

/// (kind, text to start from). `[...]` is for the operator to fill in.
pub const TEMPLATES: &[(&str, &str)] = &[
    ("Custom", ""),
    (
        "Welcome",
        "Welcome to {server}!\n\nHave fun, be kind to other players, and ask in the lobby if you need help.",
    ),
    (
        "Event",
        "{yellow}[Event name]{/} is on until [day]!\n\n[What is special about it]",
    ),
    (
        "Maintenance restart",
        "The server will restart for maintenance on {yellow}[day] at [time]{/}.\n\nIt should be back within [number] \
         minutes. Please finish your quest before then.",
    ),
    (
        "Shutdown",
        "The server will shut down on {yellow}[day] at [time]{/}.\n\nExpected back: [day and time].\n\nPlease finish your \
         quest before then. Thank you for playing!",
    ),
    (
        "New features",
        "New on this server:\n\n- [Feature]\n- [Feature]\n\nHave fun!",
    ),
    (
        "New quests",
        "New quests are waiting at the quest counter:\n\n- [Quest]\n- [Quest]",
    ),
    (
        "Drop rates",
        "Drop rates are up until {yellow}[day]{/}!\n\nItems: x{drops}\nRare items: x{rares}\n\nGood hunting!",
    ),
    (
        "Rules",
        "Please remember:\n\n- Be kind to other players.\n- No cheating or item duplication.\n\nThank you!",
    ),
];

/// Tips to start from, one per line. The numbers are the ones `web.rs` `stat_help` gives.
pub const TIPS: &str = "\
Always choose Quit Game before you close the game, or you can lose the items you don't have equipped.
Each POW level of your mag adds 2 ATP, so your weapons hit harder.
Each DEF level of your mag adds 1 DFP.
Each DEX level of your mag adds 0.5 ATA, so your attacks hit more often.
Each MIND level of your mag adds 2 MST, which makes techniques stronger.
Luck decides critical hits: every 5 points add 1%, up to 20%.
A critical hit does 1.5 times the damage.
Every 5 points of EVP make enemy attacks 1% less likely to hit you.
Every 5 points of DFP take about 1 off the damage of each hit.
Type $help in chat to see this server's chat commands.";
const TIPS_MAX: usize = 100;

/// Values for the `{names}` in a text.
pub type Values = Vec<(&'static str, String)>;

/// What is true now.
pub fn live(ship: &Ship) -> Values {
    let s = ship.admin_snapshot();
    let event = s.lobbies.first().map_or("none", |l| l.event);
    let (drops, rares) = s.drop_rates.unwrap_or((1.0, 1.0));
    vec![
        ("server", s.server),
        ("players", s.players.len().to_string()),
        ("event", crate::web::event_title(event).into()),
        ("drops", drops.to_string()),
        ("rares", rares.to_string()),
    ]
}

/// The most room each value can take: a text must fit with these.
pub fn widest(live: &Values) -> Values {
    live.iter()
        .map(|(name, now)| {
            let most = match *name {
                "players" => "999",
                "event" => "Sonic's birthday",
                "drops" | "rares" => "99.9",
                _ => now,
            };
            (*name, most.to_string())
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Players see it now.
    Showing,
    /// It starts later.
    Scheduled,
    /// Up, but behind a message with times.
    Behind,
    /// Only in the history.
    Off,
}

#[derive(Debug, Serialize)]
pub struct Message {
    pub id: i64,
    pub kind: String,
    pub text: String,
    /// When it was last put up.
    pub at: i64,
    /// Shows by itself between these times.
    pub starts: Option<i64>,
    pub ends: Option<i64>,
    pub state: State,
}

fn width(c: char) -> u32 {
    if c as u32 >= COLOUR_MARK {
        return 0;
    }
    let i = (c as usize).wrapping_sub(0x20);
    WIDTHS.get(i).copied().unwrap_or(18).into()
}

/// The lines of an `expand`ed text as players see them: broken between words where that is possible. `motdLines` in console.js does the same.
pub fn lines(text: &str) -> Vec<String> {
    let measure = |s: &str| s.chars().map(width).sum::<u32>();
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for c in paragraph.chars() {
            // As in the game, a space never starts a new line.
            while c != ' ' && !line.is_empty() && measure(&line) + width(c) > LINE_WIDTH {
                let rest = match line.rfind(' ') {
                    Some(i) => {
                        let rest = line.split_off(i + 1);
                        line.pop();
                        rest
                    }
                    None => String::new(),
                };
                out.push(std::mem::replace(&mut line, rest));
            }
            line.push(c);
        }
        out.push(line);
    }
    out
}

/// The text with its colours and values put in; colours as `COLOUR_MARK` characters. Fails on an unknown `{name}`.
pub fn expand(text: &str, values: &Values) -> Result<String, String> {
    let mark = |code: char| char::from_u32(COLOUR_MARK + code as u32).unwrap_or_default();
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open + 1..];
        let name = rest.split_once('}').map(|(name, _)| name);
        let Some(name) =
            name.filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_lowercase() || c == '/'))
        else {
            out.push('{');
            continue;
        };
        if name == "/" {
            out.push(mark(WHITE));
        } else if let Some(&(_, code, _)) = COLOURS.iter().find(|(n, ..)| *n == name) {
            out.push(mark(code));
        } else if let Some((_, value)) = values.iter().find(|(n, _)| *n == name) {
            out.push_str(value);
        } else {
            return Err(format!("{{{name}}} is not a colour or a live detail"));
        }
        rest = &rest[name.len() + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The bytes the game gets.
fn encode(expanded: &str) -> Vec<u8> {
    let mut out = b"\tE".to_vec();
    for c in lines(expanded).join("\n").chars() {
        match (c as u32).checked_sub(COLOUR_MARK) {
            Some(code) => out.extend([b'\t', b'C', code as u8]),
            None => out.push(u8::try_from(c).unwrap_or(b'?')),
        }
    }
    out
}

/// The text with typographic characters made plain, or why the game cannot show it.
fn check(text: &str, widest: &Values) -> Result<String, String> {
    let text = text
        .replace("\r\n", "\n")
        .replace(['‘', '’'], "'")
        .replace(['“', '”'], "\"")
        .replace(['–', '—'], "-")
        .replace('…', "...")
        .replace('\u{A0}', " ");
    let text = text.trim();
    if let Some(c) = text.chars().find(|c| !matches!(c, '\n' | ' '..='~')) {
        return Err(format!(
            "the game cannot show {c:?}; use plain letters, digits and punctuation"
        ));
    }
    let expanded = expand(text, widest)?;
    let count = expanded
        .chars()
        .filter(|&c| (c as u32) < COLOUR_MARK)
        .count();
    if count == 0 || count > TEXT_MAX {
        return Err(format!("the message needs 1 to {TEXT_MAX} characters"));
    }
    let n = lines(&expanded).len();
    if n > LINES {
        return Err(format!(
            "the message takes {n} lines in the game; {LINES} fit"
        ));
    }
    Ok(text.into())
}

/// A message to put up.
#[derive(Debug, Default, serde::Deserialize)]
pub struct New {
    pub kind: String,
    pub text: String,
    pub starts: Option<i64>,
    pub ends: Option<i64>,
}

/// Save a message and put it up. The same text again is the same entry in the history.
pub fn add(conn: &Connection, new: &New, widest: &Values, now: i64) -> Result<(), String> {
    if !TEMPLATES.iter().any(|&(k, _)| k == new.kind) {
        return Err("unknown kind of message".into());
    }
    if let Some(ends) = new.ends
        && ends <= new.starts.unwrap_or(now).max(now)
    {
        return Err("the end must be after the start, and not in the past".into());
    }
    let text = check(&new.text, widest)?;
    let sql = "INSERT INTO motd (kind, text) VALUES (?1, ?2)
               ON CONFLICT (text) DO UPDATE SET kind = excluded.kind RETURNING id";
    conn.query_row(sql, [&new.kind, &text], |r| r.get(0))
        .and_then(|id| put_up(conn, id, new.starts, new.ends, now))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Without times it takes the place of the other message without times. Whether there was such a message.
fn put_up(
    conn: &Connection,
    id: i64,
    starts: Option<i64>,
    ends: Option<i64>,
    now: i64,
) -> rusqlite::Result<bool> {
    let sql = "UPDATE motd SET
                 active = CASE WHEN id = ?1 THEN 1
                               WHEN coalesce(?2, ?3, starts, ends) IS NULL THEN 0
                               ELSE active END,
                 at = iif(id = ?1, ?4, at),
                 starts = iif(id = ?1, ?2, starts),
                 ends = iif(id = ?1, ?3, ends)
               WHERE EXISTS (SELECT 1 FROM motd WHERE id = ?1)";
    Ok(conn.execute(sql, rusqlite::params![id, starts, ends, now])? > 0)
}

/// Put an earlier message up again, from now and without an end. Whether there was such a message.
pub fn show(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    put_up(conn, id, None, None, crate::clock::now())
}

/// Take a message down; the history keeps it. Whether there was such a message.
pub fn hide(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    Ok(conn.execute("UPDATE motd SET active = 0 WHERE id = ?1", [id])? > 0)
}

/// Whether there was such a message.
pub fn delete(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM motd WHERE id = ?1", [id])? > 0)
}

/// The message players see at `now`: one with times (the latest to start), else the one without.
fn showing(conn: &Connection, now: i64) -> rusqlite::Result<Option<(i64, String)>> {
    let sql = "SELECT id, text FROM motd
               WHERE active = 1 AND coalesce(starts, ?1) <= ?1 AND coalesce(ends, ?1 + 1) > ?1
               ORDER BY coalesce(starts, ends) IS NOT NULL DESC, coalesce(starts, at) DESC, id DESC LIMIT 1";
    conn.query_row(sql, [now], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
}

/// The most recently put up first.
pub fn history(conn: &Connection, limit: u32, now: i64) -> rusqlite::Result<Vec<Message>> {
    let shown = showing(conn, now)?.map(|(id, _)| id);
    let sql = "SELECT id, kind, text, at, starts, ends, active FROM motd ORDER BY active DESC, at DESC, id DESC LIMIT ?1";
    conn.prepare(sql)?
        .query_map([limit], |r| {
            let id = r.get(0)?;
            let (starts, ends): (Option<i64>, Option<i64>) = (r.get(4)?, r.get(5)?);
            let state = if shown == Some(id) {
                State::Showing
            } else if !r.get::<_, bool>(6)? || ends.is_some_and(|t| t <= now) {
                State::Off
            } else if starts.is_some_and(|t| t > now) {
                State::Scheduled
            } else {
                State::Behind
            };
            Ok(Message {
                id,
                kind: r.get(1)?,
                text: r.get(2)?,
                at: r.get(3)?,
                starts,
                ends,
                state,
            })
        })?
        .collect()
}

/// Whether tips show, and the tips (one per line).
pub fn tips(conn: &Connection) -> rusqlite::Result<(bool, String)> {
    let sql = "SELECT enabled, text FROM motd_tips WHERE id = 1";
    let set = conn.query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?)));
    Ok(set.optional()?.unwrap_or((false, TIPS.into())))
}

fn tip_text(tip: &str) -> String {
    format!("{{yellow}}Tip{{/}}\n\n{tip}")
}

pub fn set_tips(
    conn: &Connection,
    enabled: bool,
    text: &str,
    widest: &Values,
) -> Result<(), String> {
    let tips: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if tips.len() > TIPS_MAX || (enabled && tips.is_empty()) {
        return Err(format!("write 1 to {TIPS_MAX} tips, one on each line"));
    }
    let head = tip_text("").len();
    let mut kept = Vec::new();
    for (i, tip) in tips.iter().enumerate() {
        let whole = check(&tip_text(tip), widest).map_err(|e| format!("tip {}: {e}", i + 1))?;
        kept.push(whole[head..].to_string());
    }
    let sql = "INSERT INTO motd_tips (id, enabled, text) VALUES (1, ?1, ?2)
               ON CONFLICT (id) DO UPDATE SET enabled = excluded.enabled, text = excluded.text";
    conn.execute(sql, rusqlite::params![enabled, kept.join("\n")])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// What a player logging in at `now` sees: the message, else a tip (picked with `dice`), else nothing.
fn pick(conn: &Connection, now: i64, dice: u32) -> rusqlite::Result<Option<String>> {
    if let Some((_, text)) = showing(conn, now)? {
        return Ok(Some(text));
    }
    let (enabled, text) = tips(conn)?;
    let tips: Vec<&str> = text.lines().collect();
    if !enabled || tips.is_empty() {
        return Ok(None);
    }
    Ok(Some(tip_text(tips[dice as usize % tips.len()])))
}

/// The message for a login as sent to the game, read off the async runtime. None without one, or (logged) if reading
/// fails: a login never waits on it.
pub async fn current(db: &Db, live: &Values) -> Option<Vec<u8>> {
    let db = db.clone();
    let read = tokio::task::spawn_blocking(move || {
        let conn = db.lock().unwrap_or_else(|e| e.into_inner());
        let dice = getrandom::u32().unwrap_or_default();
        pick(&conn, crate::clock::now(), dice).map_err(|e| e.to_string())
    });
    let text = read.await.map_err(|e| e.to_string()).and_then(|r| r);
    match text.and_then(|text| text.map(|t| expand(&t, live)).transpose()) {
        Ok(text) => Some(encode(&text?)),
        Err(e) => {
            tracing::warn!(error = %e, "message of the day not shown");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values() -> Values {
        vec![
            ("server", "sixteen-letters!".into()),
            ("players", "3".into()),
            ("event", "Christmas".into()),
            ("drops", "1.5".into()),
            ("rares", "2".into()),
        ]
    }

    fn new(kind: &str, text: &str, starts: Option<i64>, ends: Option<i64>) -> New {
        New {
            kind: kind.into(),
            text: text.into(),
            starts,
            ends,
        }
    }

    #[test]
    fn lines_break_between_words_as_wide_as_the_window() {
        // 'W' is 15 wide: 35 fit in 539.
        assert_eq!(lines(&"W".repeat(36)), ["W".repeat(35), "W".into()]);
        let words = format!("{} {}\n\nend", "W".repeat(30), "W".repeat(10));
        assert_eq!(
            lines(&words),
            ["W".repeat(30), "W".repeat(10), "".into(), "end".into()]
        );
        assert_eq!(
            (width('~'), width('i'), width('m'), width('A')),
            (9, 6, 14, 13)
        );
        let coloured = expand(&format!("{{red}}{}{{/}}", "W".repeat(35)), &values()).unwrap();
        assert_eq!(lines(&coloured).len(), 1, "colours take no room");
    }

    #[test]
    fn colours_and_live_details_are_put_in() {
        let sent = |t: &str| expand(t, &values()).map(|t| String::from_utf8(encode(&t)).unwrap());
        assert_eq!(
            sent("{yellow}{event}{/}: {players} on, x{drops}").unwrap(),
            "\tE\tC6Christmas\tC7: 3 on, x1.5"
        );
        assert_eq!(sent("{orange}a {B} {} {").unwrap(), "\tE\tCGa {B} {} {");
        assert!(sent("{purple}").unwrap_err().contains("{purple}"));
    }

    #[test]
    fn only_what_fits_is_taken() {
        let widest = widest(&values());
        let check = |t: &str| check(t, &widest);
        for (kind, text) in TEMPLATES.iter().skip(1) {
            check(text).expect(kind);
        }
        for tip in TIPS.lines() {
            check(&tip_text(tip)).expect(tip);
        }
        assert_eq!(
            check(" It’s “on” – now… \r\n").unwrap(),
            "It's \"on\" - now..."
        );
        assert!(check("caf\u{e9}").unwrap_err().contains("cannot show"));
        assert!(check("a\tC6b").is_err(), "no control codes");
        assert!(check(" \n").is_err() && check("{red}{/}").is_err());
        assert!(check(&"i".repeat(TEXT_MAX + 1)).is_err());
        assert!(check(&format!("{{red}}{}", "i".repeat(TEXT_MAX))).is_ok());
        assert!(
            check(&"a\n".repeat(LINES)).is_ok(),
            "the last break is trimmed"
        );
        let tall = format!("{}b", "a\n".repeat(LINES));
        assert!(check(&tall).unwrap_err().contains("11 lines"));
    }

    #[test]
    fn messages_come_and_go_by_themselves() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.sqlite3")).unwrap();
        let v = values();
        let shown = |now| pick(&conn, now, 0).unwrap().unwrap_or_default();
        let states = |now| -> Vec<_> {
            let mut all = history(&conn, 10, now).unwrap();
            all.sort_by_key(|m| m.id);
            all.iter().map(|m| m.state).collect()
        };
        use State::*;
        add(&conn, &new("Custom", "one", None, None), &v, 10).unwrap();
        add(&conn, &new("Welcome", "two", None, None), &v, 11).unwrap();
        assert_eq!(
            (shown(12).as_str(), states(12)),
            ("two", vec![Off, Showing])
        );
        add(&conn, &new("Event", "three", Some(100), Some(200)), &v, 12).unwrap();
        assert_eq!(
            (shown(99).as_str(), states(99)),
            ("two", vec![Off, Showing, Scheduled])
        );
        assert_eq!(
            (shown(100).as_str(), states(100)),
            ("three", vec![Off, Behind, Showing])
        );
        assert_eq!(
            (shown(200).as_str(), states(200)),
            ("two", vec![Off, Showing, Off])
        );

        add(&conn, &new("Rules", "one", None, None), &v, 13).unwrap();
        assert_eq!(
            states(100),
            [Behind, Off, Showing],
            "the same text is not kept twice"
        );
        assert!(show(&conn, 3).unwrap());
        assert_eq!(
            states(i64::MAX - 1),
            [Off, Off, Showing],
            "again, without times"
        );
        assert!(!show(&conn, 9).unwrap() && states(300)[2] == Showing);
        assert!(hide(&conn, 3).unwrap() && shown(300).is_empty());
        assert!(delete(&conn, 1).unwrap() && !delete(&conn, 1).unwrap());
        for (starts, ends) in [(None, Some(50)), (Some(90), Some(90)), (Some(1), Some(2))] {
            assert!(add(&conn, &new("Event", "x", starts, ends), &v, 60).is_err());
        }
        assert!(add(&conn, &new("Nonsense", "x", None, None), &v, 1).is_err());
    }

    #[test]
    fn tips_fill_in_when_nothing_is_up() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.sqlite3")).unwrap();
        let v = values();
        assert_eq!(pick(&conn, 1, 0).unwrap(), None, "off until switched on");
        assert!(set_tips(&conn, true, " \n", &v).is_err());
        assert!(
            set_tips(&conn, true, "ok\n{nope}", &v)
                .unwrap_err()
                .contains("tip 2")
        );
        set_tips(&conn, true, "It’s one\n\n two \n", &v).unwrap();
        assert_eq!(tips(&conn).unwrap(), (true, "It's one\ntwo".into()));
        assert_eq!(pick(&conn, 1, 3).unwrap().unwrap(), "{yellow}Tip{/}\n\ntwo");
        add(&conn, &new("Custom", "message", None, None), &v, 1).unwrap();
        assert_eq!(pick(&conn, 1, 0).unwrap().unwrap(), "message");
    }
}
