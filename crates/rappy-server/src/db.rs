//! SQLite persistence: open, migrate, readiness check, clean close.
//!
//! Synchronous by design; async callers must use `spawn_blocking` or a
//! dedicated DB thread, never a runtime worker.

use rusqlite::{Connection, OpenFlags};
use std::path::Path;
use std::time::Duration;

/// Ordered schema migrations; `PRAGMA user_version` = number applied.
const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_accounts.sql"),
    include_str!("../migrations/0002_gc_licenses.sql"),
    include_str!("../migrations/0003_gc_characters.sql"),
    include_str!("../migrations/0004_moderation.sql"),
    include_str!("../migrations/0005_ip_bans.sql"),
    include_str!("../migrations/0006_roles.sql"),
    include_str!("../migrations/0007_auto_reply.sql"),
    include_str!("../migrations/0008_mailbox.sql"),
    include_str!("../migrations/0009_admin_password.sql"),
    include_str!("../migrations/0010_challenge_and_playtime.sql"),
    include_str!("../migrations/0011_news.sql"),
    include_str!("../migrations/0012_motd.sql"),
    include_str!("../migrations/0013_motd_times_and_tips.sql"),
    include_str!("../migrations/0014_item_moves.sql"),
];

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("database schema v{found} is newer than this binary supports (v{supported})")]
    TooNew { found: usize, supported: usize },
    #[error("database schema v{found} needs migration to v{supported}")]
    NeedsMigration { found: usize, supported: usize },
    #[error("integrity check failed: {0}")]
    Corrupt(String),
}

/// Open (creating if needed) and migrate to the latest schema.
pub fn open(path: &Path) -> Result<Connection, DbError> {
    let mut conn = connect(path, true)?;
    migrate(&mut conn)?;
    Ok(conn)
}

fn connect(path: &Path, create: bool) -> Result<Connection, DbError> {
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let conn = Connection::open_with_flags(path, flags)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    Ok(conn)
}

fn schema_version(conn: &Connection) -> Result<usize, DbError> {
    Ok(conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? as usize)
}

pub fn migrate(conn: &mut Connection) -> Result<(), DbError> {
    let found = schema_version(conn)?;
    if found > MIGRATIONS.len() {
        return Err(DbError::TooNew {
            found,
            supported: MIGRATIONS.len(),
        });
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(found) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
        tracing::info!(version = i + 1, "applied database migration");
    }
    Ok(())
}

/// Schema version this binary migrates to.
pub fn supported_version() -> usize {
    MIGRATIONS.len()
}

/// Open a database file read-only (e.g. a backup), run `quick_check`, return its schema version. Never writes.
pub fn inspect(path: &Path) -> Result<usize, DbError> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let version = schema_version(&conn)?;
    let result: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if result != "ok" {
        return Err(DbError::Corrupt(result));
    }
    Ok(version)
}

/// Readiness: the database exists, is on the current schema and passes `quick_check`.
/// Never creates or migrates anything.
pub fn check_ready(path: &Path) -> Result<(), DbError> {
    let conn = connect(path, false)?;
    let found = schema_version(&conn)?;
    if found != MIGRATIONS.len() {
        return Err(if found > MIGRATIONS.len() {
            DbError::TooNew {
                found,
                supported: MIGRATIONS.len(),
            }
        } else {
            DbError::NeedsMigration {
                found,
                supported: MIGRATIONS.len(),
            }
        });
    }
    let result: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if result != "ok" {
        return Err(DbError::Corrupt(result));
    }
    Ok(())
}

/// Flush the WAL into the main file and close, so the data dir can be copied safely.
pub fn close(conn: Connection) -> Result<(), DbError> {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    conn.close().map_err(|(_, e)| e)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_database_migrates_and_is_ready() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rappy.sqlite3");
        assert!(check_ready(&path).is_err(), "missing db must not be ready");

        let conn = open(&path).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len());
        close(conn).unwrap();
        check_ready(&path).unwrap();

        // Re-opening is idempotent.
        close(open(&path).unwrap()).unwrap();
    }

    #[test]
    fn refuses_newer_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rappy.sqlite3");
        let conn = open(&path).unwrap();
        conn.pragma_update(None, "user_version", 999i64).unwrap();
        close(conn).unwrap();
        assert!(matches!(
            open(&path),
            Err(DbError::TooNew { found: 999, .. })
        ));
        assert!(matches!(check_ready(&path), Err(DbError::TooNew { .. })));
    }
}
