//! The web admin console's password (migration 0009): stored only as an Argon2id verifier, checked off the DB lock.

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use rusqlite::{Connection, OptionalExtension};
use std::sync::Mutex;

pub const MIN_LEN: usize = 10;

/// Set (or replace) the password.
pub fn set_password(conn: &Connection, password: &str) -> Result<(), String> {
    if password.chars().count() < MIN_LEN || password.len() > 256 {
        return Err(format!(
            "the password must be at least {MIN_LEN} characters"
        ));
    }
    let hash = Argon2::default()
        .hash_password(password.as_bytes())
        .map_err(|e| format!("hashing failed: {e}"))?
        .to_string();
    conn.execute(
        "INSERT INTO admin_password (id, hash) VALUES (1, ?1)
         ON CONFLICT (id) DO UPDATE SET hash = excluded.hash, set_at = unixepoch()",
        [hash],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Some(true/false) for a password check; None when no password is set (the console then refuses everyone).
/// Blocking: call from `spawn_blocking`.
pub fn verify(db: &Mutex<Connection>, password: &str) -> rusqlite::Result<Option<bool>> {
    let hash: Option<String> = {
        let conn = db.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row("SELECT hash FROM admin_password WHERE id = 1", [], |r| {
            r.get(0)
        })
        .optional()?
    };
    Ok(hash.map(|h| {
        PasswordHash::new(&h).is_ok_and(|p| {
            Argon2::default()
                .verify_password(password.as_bytes(), &p)
                .is_ok()
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_is_hashed_checked_and_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let db = Mutex::new(crate::db::open(&dir.path().join("t.sqlite3")).unwrap());
        assert_eq!(verify(&db, "anything at all").unwrap(), None, "not set");
        assert!(set_password(&db.lock().unwrap(), "short").is_err());
        set_password(&db.lock().unwrap(), "correct horse battery").unwrap();
        let stored: String = db
            .lock()
            .unwrap()
            .query_row("SELECT hash FROM admin_password", [], |r| r.get(0))
            .unwrap();
        assert!(stored.starts_with("$argon2id$") && !stored.contains("horse"));
        assert_eq!(verify(&db, "correct horse battery").unwrap(), Some(true));
        assert_eq!(verify(&db, "wrong horse battery").unwrap(), Some(false));
        set_password(&db.lock().unwrap(), "a different password").unwrap();
        assert_eq!(verify(&db, "correct horse battery").unwrap(), Some(false));
        assert_eq!(verify(&db, "a different password").unwrap(), Some(true));
    }
}
