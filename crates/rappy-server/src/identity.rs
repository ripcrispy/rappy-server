//! Rappy accounts and linked legacy client identities (GameCube licences).

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::Mutex;

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("{0}")]
    Invalid(String),
}

/// Outcome of a GameCube licence check, mapped 1:1 onto 0x9A result codes by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GcCheck {
    Ok { account_id: i64 },
    UnknownSerial,
    BadAccessKey,
    Suspended,
}

/// A GC serial as the game shows it (10 decimal digits, dashes optional, e.g. 12-3456-7890) or as the client sends
/// it (up to 8 hex digits); None if it is neither or zero.
pub fn parse_serial(s: &str) -> Option<u32> {
    let digits: String = s.chars().filter(|&c| c != '-').collect();
    if digits.len() == 10 && digits.bytes().all(|b| b.is_ascii_digit()) {
        return digits.parse::<u32>().ok().filter(|&n| n != 0); // over 4294967295 does not fit: None
    }
    rappy_protocol::gc::parse_gc_serial(s)
}

pub fn create_account(conn: &Connection, username: &str) -> Result<i64, IdentityError> {
    if username.is_empty() || username.len() > 32 || !username.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(IdentityError::Invalid(
            "username must be 1-32 printable ASCII characters".into(),
        ));
    }
    conn.execute(
        "INSERT INTO accounts (username) VALUES (?1)",
        params![username],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn set_account_status(
    conn: &Connection,
    username: &str,
    status: &str,
) -> Result<(), IdentityError> {
    match conn.execute(
        "UPDATE accounts SET status = ?2 WHERE username = ?1",
        params![username, status],
    )? {
        0 => Err(IdentityError::Invalid(format!(
            "no account named {username:?}"
        ))),
        _ => Ok(()),
    }
}

/// Link a GC licence to an account. The access key is stored only as an Argon2id verifier.
pub fn add_gc_license(
    conn: &Connection,
    username: &str,
    serial: u32,
    access_key: &str,
) -> Result<(), IdentityError> {
    // The 0xDB access-key field is 16 bytes and NUL-terminated on the wire.
    if access_key.is_empty()
        || access_key.len() > 16
        || !access_key.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(IdentityError::Invalid(
            "access key must be 1-16 printable ASCII characters".into(),
        ));
    }
    let account_id: i64 = conn
        .query_row(
            "SELECT id FROM accounts WHERE username = ?1",
            params![username],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| IdentityError::Invalid(format!("no account named {username:?}")))?;
    let hash = hash_access_key(access_key)?;
    conn.execute(
        "INSERT INTO gc_licenses (serial, account_id, access_key_hash) VALUES (?1, ?2, ?3)",
        params![serial, account_id, hash],
    )?;
    Ok(())
}

/// New account with a new GC licence, in one transaction: a random serial the game shows as 10 digits
/// (`XX-XXXX-XXXX`, so never below 1 000 000 000) and a random 12-digit access key. Returns both; the key is not
/// stored, only its verifier.
pub fn register_with_gc_license(
    conn: &mut Connection,
    username: &str,
) -> Result<(u32, String), IdentityError> {
    let random = |buf: &mut [u8]| {
        getrandom::fill(buf).map_err(|e| IdentityError::Invalid(format!("no randomness: {e}")))
    };
    let tx = conn.transaction()?;
    create_account(&tx, username)?;
    let mut serial = None;
    for _ in 0..16 {
        let mut b = [0u8; 4];
        random(&mut b)?;
        let s = u32::from_le_bytes(b);
        let used = tx
            .query_row(
                "SELECT 1 FROM gc_licenses WHERE serial = ?1",
                params![s],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if s >= 1_000_000_000 && !used {
            serial = Some(s);
            break;
        }
    }
    let serial = serial.ok_or_else(|| IdentityError::Invalid("no free serial found".into()))?;
    let key = random_access_key()?;
    add_gc_license(&tx, username, serial, &key)?;
    tx.commit()?;
    Ok((serial, key))
}

fn hash_access_key(access_key: &str) -> Result<String, IdentityError> {
    Ok(Argon2::default()
        .hash_password(access_key.as_bytes())
        .map_err(|e| IdentityError::Invalid(format!("hashing failed: {e}")))?
        .to_string())
}

/// 12 random digits.
fn random_access_key() -> Result<String, IdentityError> {
    let mut key = String::with_capacity(12);
    while key.len() < 12 {
        let mut b = [0u8; 16];
        getrandom::fill(&mut b)
            .map_err(|e| IdentityError::Invalid(format!("no randomness: {e}")))?;
        // Below 250 keeps the digits uniform.
        key.extend(
            b.iter()
                .filter(|&&x| x < 250)
                .map(|&x| char::from(b'0' + x % 10))
                .take(12 - key.len()),
        );
    }
    Ok(key)
}

/// Give a licence a new random access key, for a player who lost theirs; the old one stops working. Returns the
/// key, which is not stored. Callers audit it (never with the key).
pub fn replace_access_key(conn: &Connection, serial: u32) -> Result<String, IdentityError> {
    let key = random_access_key()?;
    let hash = hash_access_key(&key)?;
    match conn.execute(
        "UPDATE gc_licenses SET access_key_hash = ?2 WHERE serial = ?1",
        params![serial, hash],
    )? {
        0 => Err(IdentityError::Invalid("no licence with that serial".into())),
        _ => Ok(key),
    }
}

/// A serial as the game shows it: `12-3456-7890`.
pub fn serial_text(serial: u32) -> String {
    format!(
        "{:02}-{:04}-{:04}",
        serial / 100_000_000,
        serial / 10_000 % 10_000,
        serial % 10_000
    )
}

/// An account as the web console lists it.
#[derive(Debug, serde::Serialize)]
pub struct AccountView {
    /// Also the guild card number.
    pub id: u32,
    pub username: String,
    pub status: String,
    pub role: String,
    pub created_at: i64,
    /// None unless a ban or mute is in force.
    pub banned_until: Option<i64>,
    pub ban_reason: Option<String>,
    pub muted_until: Option<i64>,
    pub serials: Vec<String>,
    pub characters: Vec<crate::characters::Summary>,
}

/// Most accounts one search returns.
pub const SEARCH_MAX: u32 = 50;

/// Accounts whose name or a character's name contains `query`, or whose guild card or serial it is; newest first.
/// An empty query lists the newest accounts.
pub fn search_accounts(conn: &Connection, query: &str) -> rusqlite::Result<Vec<AccountView>> {
    let query = query.trim();
    let like = format!(
        "%{}%",
        query
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let mut serials =
        conn.prepare("SELECT serial FROM gc_licenses WHERE account_id = ?1 ORDER BY created_at")?;
    let mut stmt = conn.prepare(
        "SELECT id, username, status, role, created_at,
                CASE WHEN banned_until > unixepoch() THEN banned_until END, ban_reason,
                CASE WHEN muted_until > unixepoch() THEN muted_until END
         FROM accounts a
         WHERE username LIKE ?1 ESCAPE '\\' OR id = ?2
            OR EXISTS (SELECT 1 FROM gc_licenses l WHERE l.account_id = a.id AND l.serial = ?3)
            OR EXISTS (SELECT 1 FROM gc_licenses l JOIN gc_characters c ON c.serial = l.serial
                       WHERE l.account_id = a.id AND CAST(c.name AS TEXT) LIKE ?1 ESCAPE '\\')
         ORDER BY id DESC LIMIT ?4",
    )?;
    let rows = stmt.query_map(
        params![
            like,
            query.parse::<u32>().ok(),
            parse_serial(query),
            SEARCH_MAX
        ],
        |r| {
            let (id, username): (u32, String) = (r.get(0)?, r.get(1)?);
            let banned_until: Option<i64> = r.get(5)?;
            Ok(AccountView {
                id,
                status: r.get(2)?,
                role: r.get(3)?,
                created_at: r.get(4)?,
                banned_until,
                ban_reason: banned_until.and(r.get(6)?),
                muted_until: r.get(7)?,
                serials: serials
                    .query_map([id], |s| s.get(0).map(serial_text))?
                    .collect::<Result<_, _>>()?,
                characters: crate::characters::list_for_account(conn, &username)?,
                username,
            })
        },
    )?;
    rows.collect()
}

/// Blocking: call from `spawn_blocking`. The DB lock is held only for the lookup,
/// not for the (deliberately slow) hash verification.
pub fn verify_gc_license(
    db: &Mutex<Connection>,
    serial: u32,
    access_key: &str,
) -> Result<GcCheck, IdentityError> {
    let row: Option<(i64, String, String)> = {
        let conn = db.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            // An unexpired ban (migration 0004) reads as a non-active status, so it gets the "suspended" answer.
            "SELECT a.id, CASE WHEN a.banned_until > unixepoch() THEN 'banned' ELSE a.status END, l.access_key_hash
             FROM gc_licenses l JOIN accounts a ON a.id = l.account_id
             WHERE l.serial = ?1",
            params![serial],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
    };
    let Some((account_id, status, hash)) = row else {
        return Ok(GcCheck::UnknownSerial);
    };
    let parsed = PasswordHash::new(&hash)
        .map_err(|e| IdentityError::Invalid(format!("stored hash for serial is corrupt: {e}")))?;
    if Argon2::default()
        .verify_password(access_key.as_bytes(), &parsed)
        .is_err()
    {
        return Ok(GcCheck::BadAccessKey);
    }
    Ok(if status == "active" {
        GcCheck::Ok { account_id }
    } else {
        GcCheck::Suspended
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn licence_lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.sqlite3")).unwrap();
        let id = create_account(&conn, "alice").unwrap();
        assert!(
            create_account(&conn, "ALICE").is_err(),
            "usernames are case-insensitive unique"
        );
        assert!(
            add_gc_license(&conn, "bob", 1, "key").is_err(),
            "unknown account"
        );
        add_gc_license(&conn, "alice", 0x0A1B_2C3D, "123456789012").unwrap();
        assert!(
            add_gc_license(&conn, "alice", 0x0A1B_2C3D, "x").is_err(),
            "serial is unique"
        );

        let stored: String = conn
            .query_row("SELECT access_key_hash FROM gc_licenses", [], |r| r.get(0))
            .unwrap();
        assert!(stored.starts_with("$argon2id$") && !stored.contains("123456789012"));

        let db = Mutex::new(conn);
        assert_eq!(
            verify_gc_license(&db, 0x0A1B_2C3D, "123456789012").unwrap(),
            GcCheck::Ok { account_id: id }
        );
        assert_eq!(
            verify_gc_license(&db, 0x0A1B_2C3D, "123456789013").unwrap(),
            GcCheck::BadAccessKey
        );
        assert_eq!(
            verify_gc_license(&db, 0x1234, "123456789012").unwrap(),
            GcCheck::UnknownSerial
        );
        let (serial, key) = register_with_gc_license(&mut db.lock().unwrap(), "carol").unwrap();
        assert!(
            serial >= 1_000_000_000 && key.len() == 12 && key.bytes().all(|b| b.is_ascii_digit())
        );
        assert!(matches!(
            verify_gc_license(&db, serial, &key).unwrap(),
            GcCheck::Ok { .. }
        ));
        assert!(
            register_with_gc_license(&mut db.lock().unwrap(), "Carol").is_err(),
            "name taken"
        );
        {
            let conn = db.lock().unwrap();
            let new = replace_access_key(&conn, serial).unwrap();
            assert!(replace_access_key(&conn, 7).is_err(), "unknown serial");
            drop(conn);
            let check = |k: &str| verify_gc_license(&db, serial, k).unwrap();
            assert_eq!(check(&key), GcCheck::BadAccessKey, "the old key is dead");
            assert!(matches!(check(&new), GcCheck::Ok { .. }));
        }
        let found = |q: &str| -> Vec<String> {
            let list = search_accounts(&db.lock().unwrap(), q).unwrap();
            list.into_iter().map(|a| a.username).collect()
        };
        assert_eq!(found(""), ["carol", "alice"]);
        assert_eq!(found("LIC"), ["alice"]);
        assert_eq!(found(&serial_text(serial)), ["carol"]);
        assert_eq!(found(&id.to_string()), ["alice"]);
        assert!(found("%").is_empty(), "no wildcards");
        set_account_status(&db.lock().unwrap(), "alice", "suspended").unwrap();
        assert_eq!(
            verify_gc_license(&db, 0x0A1B_2C3D, "123456789012").unwrap(),
            GcCheck::Suspended
        );
    }
}
