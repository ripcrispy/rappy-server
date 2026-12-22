//! Server-side record of GameCube characters (table `gc_characters`, migration 0003).
//!
//! Save-only: a GC Plus client cannot be sent a character back without client-side code execution (newserv README,
//! "Server-side saves"), so this is a record for operators, not a restore mechanism.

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

#[derive(Debug, PartialEq, Eq)]
pub struct Summary {
    pub serial: u32,
    /// Name for display: the `\tE`/`\tJ` language marker removed, other bytes shown lossily.
    pub name: String,
    pub class: u8,
    pub section_id: u8,
    /// Level as shown in game (stored 0-based).
    pub level: u32,
    pub updated_at: i64,
}

impl std::fmt::Display for Summary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let class = CLASS_NAMES
            .get(usize::from(self.class))
            .copied()
            .unwrap_or("?");
        let section = SECTION_IDS
            .get(usize::from(self.section_id))
            .copied()
            .unwrap_or("?");
        write!(
            f,
            "{:08X}  {:<12}  Lv{:<3}  {:<9}  {:<10}  updated {}",
            self.serial,
            self.name,
            self.level,
            class,
            section,
            crate::clock::display(self.updated_at)
        )
    }
}

/// Read-only view of an account's characters, newest first.
pub fn list_for_account(conn: &Connection, username: &str) -> rusqlite::Result<Vec<Summary>> {
    let mut stmt = conn.prepare(
        "SELECT c.serial, c.data, c.updated_at FROM gc_characters c
         JOIN gc_licenses l ON l.serial = c.serial JOIN accounts a ON a.id = l.account_id
         WHERE a.username = ?1 ORDER BY c.updated_at DESC, c.id DESC",
    )?;
    let rows = stmt.query_map(params![username], |r| {
        let data: Vec<u8> = r.get(1)?;
        Ok((r.get::<_, u32>(0)?, data, r.get::<_, i64>(2)?))
    })?;
    rows.map(|row| {
        let (serial, data, updated_at) = row?;
        // Stored rows always have STORED_LEN bytes; guard anyway so a hand-edited database cannot panic the CLI.
        let get = |at: usize| data.get(at).copied().unwrap_or(0);
        let mut name = data
            .get(NAME_AT..NAME_AT + 16)
            .map(name_bytes_of)
            .unwrap_or_default();
        if name.starts_with(b"\t") && name.len() >= 2 {
            name.drain(..2);
        }
        let level0 = data
            .get(LEVEL_AT..LEVEL_AT + 4)
            .map_or(0, |b| u32::from_le_bytes(b.try_into().expect("4")));
        Ok(Summary {
            serial,
            name: String::from_utf8_lossy(&name).into_owned(),
            class: get(CLASS_AT),
            section_id: get(SECTION_ID_AT),
            level: level0.saturating_add(1),
            updated_at,
        })
    })
    .collect()
}

fn name_bytes_of(field: &[u8]) -> Vec<u8> {
    field[..field.iter().position(|&b| b == 0).unwrap_or(field.len())].to_vec()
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
        assert_eq!((alice.level, alice.class, alice.section_id), (20, 8, 4));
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
