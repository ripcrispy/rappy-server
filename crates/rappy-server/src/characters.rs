//! Server-side record of GameCube characters (table `gc_characters`, migration 0003).
//!
//! Save-only: a GC Plus client cannot be sent a character back without client-side code execution (newserv README,
//! "Server-side saves"), so this is a record for operators, not a restore mechanism.

use rappy_protocol::gc_lobby::CharData;
use rusqlite::{Connection, params};

/// Bytes kept from a 0x61/0x98 payload: inventory + display data (0x41C) + challenge/battle records (0x11C).
pub const STORED_LEN: usize = 0x538;
const NAME_AT: usize = 0x370;
const LEVEL_AT: usize = 0x364;
const SECTION_ID_AT: usize = 0x3A0;
const CLASS_AT: usize = 0x3A1;

/// Identifies where a payload came from.
pub struct Source<'a> {
    pub serial: u32,
    pub profile: &'a str,
    pub sub_version: u32,
    /// Header flags of the 0x61/0x98 (the client's format version; 3 on GC).
    pub format: u8,
}

/// Insert or update the character named in `payload` for this licence. `payload` must be a full 0x61/0x98 payload
/// that already passed `decode_player_data` (so it is at least `STORED_LEN` bytes).
pub fn save_gc_character(
    conn: &Connection,
    src: &Source<'_>,
    payload: &[u8],
) -> rusqlite::Result<()> {
    let data = &payload[..STORED_LEN];
    conn.execute(
        "INSERT INTO gc_characters (serial, name, profile, sub_version, format, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (serial, name) DO UPDATE SET
             profile = excluded.profile, sub_version = excluded.sub_version, format = excluded.format,
             data = excluded.data, updated_at = unixepoch()",
        params![src.serial, name_bytes(data), src.profile, src.sub_version, src.format, data],
    )?;
    Ok(())
}

/// Level (1-200) from character data (stored as level - 1).
pub fn level(data: &[u8]) -> u32 {
    data.get(LEVEL_AT..LEVEL_AT + 4)
        .map_or(0, |b| u32::from_le_bytes(b.try_into().expect("4")))
        .saturating_add(1)
}

pub fn class(data: &[u8]) -> u8 {
    data.get(CLASS_AT).copied().unwrap_or(0)
}

/// Class flags (0x20 hunter, 0x40 ranger, 0x80 force, …), at visual config + 0x24.
pub fn class_flags(data: &[u8]) -> u32 {
    data.get(0x3A4..0x3A8)
        .map_or(0, |b| u32::from_le_bytes(b.try_into().expect("4")))
}

fn name_bytes(data: &[u8]) -> &[u8] {
    let field = &data[NAME_AT..NAME_AT + 16];
    &field[..field.iter().position(|&b| b == 0).unwrap_or(16)]
}

/// Player class names, index = class id (newserv `name_for_char_class`).
pub const CLASS_NAMES: [&str; 12] = [
    "HUmar",
    "HUnewearl",
    "HUcast",
    "RAmar",
    "RAcast",
    "RAcaseal",
    "FOmarl",
    "FOnewm",
    "FOnewearl",
    "HUcaseal",
    "FOmar",
    "RAmarl",
];
/// Section ID names, index = section id. newserv's table spells index 1 "Greennill"; we use "Greenill".
pub const SECTION_IDS: [&str; 10] = [
    "Viridia",
    "Greenill",
    "Skyly",
    "Bluefull",
    "Purplenum",
    "Pinkal",
    "Redria",
    "Oran",
    "Yellowboze",
    "Whitill",
];

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct Summary {
    /// Row id: names a character on the public site without giving away a guild card or serial.
    pub id: i64,
    /// Also the player's guild card number.
    pub account_id: i64,
    pub serial: u32,
    /// Name for display: the `\tE`/`\tJ` language marker removed, other bytes shown lossily.
    pub name: String,
    pub class: &'static str,
    pub section_id: &'static str,
    /// Level as shown in game (stored 0-based).
    pub level: u32,
    pub first_seen: i64,
    pub updated_at: i64,
    /// Time online on this server.
    pub play_seconds: u32,
    /// Best online Challenge times in the character's own record: (stage as in the quest index, seconds).
    pub challenge: Vec<(u8, u16)>,
}

impl std::fmt::Display for Summary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:08X}  {:<12}  Lv{:<3}  {:<9}  {:<10}  updated {}",
            self.serial,
            self.name,
            self.level,
            self.class,
            self.section_id,
            crate::clock::display(self.updated_at)
        )
    }
}

/// Read-only view of an account's characters, newest first.
pub fn list_for_account(conn: &Connection, username: &str) -> rusqlite::Result<Vec<Summary>> {
    select(
        conn,
        "WHERE a.username = ?1 ORDER BY c.updated_at DESC, c.id DESC",
        params![username],
    )
}

/// Accounts whose characters visitors may see.
const PUBLIC: &str = "WHERE a.status = 'active' AND coalesce(a.banned_until, 0) <= unixepoch()";

/// The highest-level characters, for the public site; those that are `online` come before the others.
///
/// shortcut: reads every character to sort by level (it is inside the stored data); give it a column when there are
/// many thousands.
pub fn top(
    conn: &Connection,
    limit: usize,
    online: impl Fn(&Summary) -> bool,
) -> rusqlite::Result<Vec<Summary>> {
    let mut all = select(conn, PUBLIC, [])?;
    all.sort_by_key(|c| {
        (
            !online(c),
            std::cmp::Reverse(c.level),
            std::cmp::Reverse(c.play_seconds),
        )
    });
    all.truncate(limit);
    Ok(all)
}

/// One character, for the public site, and its data (None if the stored data is too short).
pub fn public(
    conn: &Connection,
    id: i64,
) -> rusqlite::Result<Option<(Summary, Option<Box<CharData>>)>> {
    let Some(c) = select(conn, &format!("{PUBLIC} AND c.id = ?1"), [id])?.pop() else {
        return Ok(None);
    };
    let sql = "SELECT data FROM gc_characters WHERE id = ?1";
    let data: Vec<u8> = conn.query_row(sql, [id], |r| r.get(0))?;
    let data = data.first_chunk().copied().map(Box::new);
    Ok(Some((c, data)))
}

/// Count time online for a character (name as sent, see `save_gc_character`).
pub fn add_play_time(
    conn: &Connection,
    serial: u32,
    name: &[u8],
    seconds: u64,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE gc_characters SET play_seconds = play_seconds + ?3 WHERE serial = ?1 AND name = ?2",
        params![serial, name, seconds as i64],
    )?;
    Ok(())
}

fn select(
    conn: &Connection,
    tail: &str,
    params: impl rusqlite::Params,
) -> rusqlite::Result<Vec<Summary>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT c.id, c.serial, c.data, c.first_seen, c.updated_at, c.play_seconds, a.id FROM gc_characters c
         JOIN gc_licenses l ON l.serial = c.serial JOIN accounts a ON a.id = l.account_id {tail}"
    ))?;
    let rows = stmt.query_map(params, |r| {
        // Stored rows always have STORED_LEN bytes; guard anyway so a hand-edited database cannot panic the server.
        let data: Vec<u8> = r.get(2)?;
        let named = |names: &[&'static str], at: usize| {
            let i = data.get(at).copied().map_or(usize::MAX, usize::from);
            names.get(i).copied().unwrap_or("?")
        };
        Ok(Summary {
            id: r.get(0)?,
            account_id: r.get(6)?,
            serial: r.get(1)?,
            name: display_name(data.get(NAME_AT..NAME_AT + 16).unwrap_or_default()),
            class: named(&CLASS_NAMES, CLASS_AT),
            section_id: named(&SECTION_IDS, SECTION_ID_AT),
            level: level(&data),
            first_seen: r.get(3)?,
            updated_at: r.get(4)?,
            play_seconds: r.get(5)?,
            challenge: challenge_times(&data),
        })
    })?;
    rows.collect()
}

/// A name field without its padding and language marker.
pub fn display_name(field: &[u8]) -> String {
    let name = &field[..field.iter().position(|&b| b == 0).unwrap_or(field.len())];
    let name = match name {
        [b'\t', _, rest @ ..] => rest,
        n => n,
    };
    String::from_utf8_lossy(name).into_owned()
}

/// Best online times: the records follow the 0x41C display data (client id, then newserv
/// `PlayerRecordsChallengeV3`: 9 Episode I times at +4, 5 Episode II times at +0x28).
fn challenge_times(data: &[u8]) -> Vec<(u8, u16)> {
    let ep1 = (51..=59).zip((0x424..).step_by(4));
    let ep2 = (61..=65).zip((0x448..).step_by(4));
    ep1.chain(ep2)
        .filter_map(|(stage, at)| {
            let raw = u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?);
            Some((stage, rappy_protocol::gc_char::challenge_time(raw)?))
        })
        .collect()
}

/// Remember the account's latest character name and auto-reply (None = off) from a 0x61/0x98.
pub fn set_auto_reply(
    conn: &Connection,
    account_id: u32,
    name: &[u8],
    auto_reply: Option<&[u8]>,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE accounts SET last_character_name = ?2, auto_reply = ?3 WHERE id = ?1",
        rusqlite::params![account_id, name, auto_reply],
    )?;
    Ok(())
}

/// (last character name, auto-reply) of an account that has an auto-reply on.
pub fn auto_reply(
    conn: &Connection,
    account_id: u32,
) -> rusqlite::Result<Option<(Vec<u8>, Vec<u8>)>> {
    use rusqlite::OptionalExtension;
    conn.query_row(
        "SELECT coalesce(last_character_name, x''), auto_reply FROM accounts WHERE id = ?1 AND auto_reply IS NOT NULL",
        [account_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(name: &[u8], level0: u32) -> Vec<u8> {
        let mut p = vec![0u8; 0x678 + 0x40];
        p[NAME_AT..NAME_AT + name.len()].copy_from_slice(name);
        p[LEVEL_AT..LEVEL_AT + 4].copy_from_slice(&level0.to_le_bytes());
        p[CLASS_AT] = 8;
        p[SECTION_ID_AT] = 4;
        p[0x428..0x42C].copy_from_slice(&(0x00FF_00FFu32 ^ 754).to_le_bytes());
        p[0x600] = 0x77; // info board area: must not be stored
        p
    }

    #[test]
    fn auto_reply_is_kept_per_account_and_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.sqlite3")).unwrap();
        let id = crate::identity::create_account(&conn, "bob").unwrap() as u32;
        assert_eq!(auto_reply(&conn, id).unwrap(), None);
        set_auto_reply(&conn, id, b"BOB", Some(b"\tEAway")).unwrap();
        assert_eq!(
            auto_reply(&conn, id).unwrap(),
            Some((b"BOB".to_vec(), b"\tEAway".to_vec()))
        );
        set_auto_reply(&conn, id, b"BOB", None).unwrap();
        assert_eq!(auto_reply(&conn, id).unwrap(), None);
        assert_eq!(auto_reply(&conn, 999).unwrap(), None);
    }

    #[test]
    fn save_update_and_list() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.sqlite3")).unwrap();
        crate::identity::create_account(&conn, "alice").unwrap();
        crate::identity::add_gc_license(&conn, "alice", 0x0A1B_2C3D, "key").unwrap();
        let src = Source {
            serial: 0x0A1B_2C3D,
            profile: "gc_ep12_plus",
            sub_version: 0x36,
            format: 3,
        };

        save_gc_character(&conn, &src, &payload(b"\tEALICE", 9)).unwrap();
        save_gc_character(&conn, &src, &payload(b"\tEZOE", 0)).unwrap();
        save_gc_character(&conn, &src, &payload(b"\tEALICE", 19)).unwrap(); // update, not a new row

        let list = list_for_account(&conn, "alice").unwrap();
        assert_eq!(list.len(), 2);
        let alice = list.iter().find(|s| s.name == "ALICE").unwrap();
        assert_eq!(
            (alice.level, alice.class, alice.section_id),
            (20, "FOnewearl", "Purplenum")
        );
        assert_eq!(alice.challenge, [(52, 754)]);
        add_play_time(&conn, 0x0A1B_2C3D, b"\tEALICE", 90).unwrap();
        let zoe = top(&conn, 1, |c| c.name == "ZOE").unwrap();
        assert_eq!(zoe[0].name, "ZOE", "online first");
        let top = top(&conn, 1, |_| false).unwrap();
        assert_eq!((top[0].name.as_str(), top[0].play_seconds), ("ALICE", 90));
        assert!(public(&conn, top[0].id).unwrap().is_some());
        crate::identity::set_account_status(&conn, "alice", "suspended").unwrap();
        assert!(public(&conn, top[0].id).unwrap().is_none());
        let line = alice.to_string();
        assert!(
            line.starts_with("0A1B2C3D")
                && line.contains("Lv20")
                && line.contains("FOnewearl")
                && line.contains("Purplenum"),
            "{line}"
        );
        assert!(list_for_account(&conn, "nobody").unwrap().is_empty());

        let stored: Vec<u8> = conn
            .query_row(
                "SELECT data FROM gc_characters WHERE name = ?1",
                params![&b"\tEALICE"[..]],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            stored.len(),
            STORED_LEN,
            "info board, blocked senders and auto-reply are not stored"
        );
        assert_eq!(
            &stored[..],
            &payload(b"\tEALICE", 19)[..STORED_LEN],
            "byte-exact"
        );
    }
}
