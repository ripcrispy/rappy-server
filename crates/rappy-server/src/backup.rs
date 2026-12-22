//! Backup and restore of the server database, and the data-directory lock that keeps restore away from a running
//! server.
//!
//! Backups are single self-contained SQLite files made with `VACUUM INTO` (a consistent snapshot even while the server
//! runs, including data still in the WAL), switched to rollback-journal mode so the file can be copied anywhere.
//! They contain account data and access-key *verifiers* (Argon2id hashes), never plain keys; treat them as sensitive.

use crate::{clock, db};
use rusqlite::Connection;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

pub const BACKUP_DIR: &str = "backups";
const LOCK_FILE: &str = "rappy.lock";

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Db(#[from] db::DbError),
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("the data directory is in use (is rappy-server running?); stop the server first")]
    InUse,
    #[error("{} already exists", .0.display())]
    Exists(PathBuf),
    #[error("backup schema v{found} is newer than this binary supports (v{supported})")]
    TooNew { found: usize, supported: usize },
}

/// Exclusive OS lock on `<data_dir>/rappy.lock`, held by `run` for the server's lifetime and by restore.
/// Released when dropped (or when the process exits, even on a crash).
pub struct DataDirLock {
    _file: File,
}

impl DataDirLock {
    pub fn acquire(data_dir: &Path) -> Result<Self, BackupError> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(data_dir.join(LOCK_FILE))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(BackupError::InUse),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }
}

/// A new backup path: `<data_dir>/backups/<prefix>-YYYYMMDD-HHMMSS.sqlite3`, with `-2`, `-3`, … added if a backup
/// with that name already exists (two backups within one second).
pub fn default_path(data_dir: &Path, prefix: &str) -> PathBuf {
    let base = format!("{prefix}-{}", clock::stamp(clock::now()));
    let dir = data_dir.join(BACKUP_DIR);
    (1..)
        .map(|n| {
            dir.join(if n == 1 {
                format!("{base}.sqlite3")
            } else {
                format!("{base}-{n}.sqlite3")
            })
        })
        .find(|p| !p.exists())
        .expect("some suffix is free")
}

/// Write a verified backup of `db_path` to `out` (which must not exist). Returns its size in bytes.
pub fn create(db_path: &Path, out: &Path) -> Result<u64, BackupError> {
    if out.exists() {
        return Err(BackupError::Exists(out.to_owned()));
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let conn = db::open(db_path)?;
    conn.execute("VACUUM INTO ?1", [out.to_string_lossy()])?;
    db::close(conn)?;
    // Make the copy self-contained (no -wal/-shm companions) and check it.
    let copy = Connection::open(out)?;
    copy.pragma_update(None, "journal_mode", "DELETE")?;
    copy.close().map_err(|(_, e)| e)?;
    db::inspect(out)?;
    Ok(std::fs::metadata(out)?.len())
}

pub struct BackupFile {
    pub path: PathBuf,
    pub bytes: u64,
}

/// Files in `<data_dir>/backups`, oldest first (names sort by time).
pub fn list(data_dir: &Path) -> Result<Vec<BackupFile>, BackupError> {
    let dir = data_dir.join(BACKUP_DIR);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.path().extension().is_some_and(|e| e == "sqlite3") {
            out.push(BackupFile {
                path: entry.path(),
                bytes: entry.metadata()?.len(),
            });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// Replace the server database with `from`. Refuses while the server runs. The current database is backed up first
/// (returned path), so a restore can itself be undone.
pub fn restore(
    data_dir: &Path,
    db_path: &Path,
    from: &Path,
) -> Result<Option<PathBuf>, BackupError> {
    let _lock = DataDirLock::acquire(data_dir)?;
    let found = db::inspect(from)?;
    if found > db::supported_version() {
        return Err(BackupError::TooNew {
            found,
            supported: db::supported_version(),
        });
    }

    let previous = if db_path.exists() {
        let p = default_path(data_dir, "pre-restore");
        create(db_path, &p)?;
        Some(p)
    } else {
        None
    };

    // Copy next to the target, flush, then swap in with a rename (atomic on one file system).
    let staging = db_path.with_extension("sqlite3.restoring");
    std::fs::copy(from, &staging)?;
    OpenOptions::new().write(true).open(&staging)?.sync_all()?; // Windows needs write access to flush
    for companion in ["sqlite3-wal", "sqlite3-shm"] {
        let p = db_path.with_extension(companion);
        if p.exists() {
            std::fs::remove_file(p)?; // already captured by the pre-restore backup
        }
    }
    std::fs::rename(&staging, db_path)?;

    // Bring an older backup up to the current schema and confirm the result.
    db::close(db::open(db_path)?)?;
    db::check_ready(db_path)?;
    Ok(previous)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accounts(db_path: &Path) -> Vec<String> {
        let conn = db::open(db_path).unwrap();
        let mut s = conn
            .prepare("SELECT username FROM accounts ORDER BY id")
            .unwrap();
        let v = s
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        drop(s);
        db::close(conn).unwrap();
        v
    }

    fn add(db_path: &Path, name: &str) {
        let conn = db::open(db_path).unwrap();
        crate::identity::create_account(&conn, name).unwrap();
        db::close(conn).unwrap();
    }

    #[test]
    fn backup_then_restore_round_trip_with_undo() {
        let dir = tempfile::tempdir().unwrap();
        let (data, db_path) = (dir.path(), dir.path().join("rappy.sqlite3"));
        add(&db_path, "alice");
        let b = data.join("b1.sqlite3");
        assert!(create(&db_path, &b).unwrap() > 0);
        assert!(
            matches!(create(&db_path, &b), Err(BackupError::Exists(_))),
            "never overwrites"
        );
        assert_eq!(db::inspect(&b).unwrap(), db::supported_version());
        assert!(
            !b.with_extension("sqlite3-wal").exists(),
            "self-contained file"
        );

        add(&db_path, "bob");
        let undo = restore(data, &db_path, &b)
            .unwrap()
            .expect("previous database saved");
        assert_eq!(accounts(&db_path), ["alice"]);

        restore(data, &db_path, &undo).unwrap();
        assert_eq!(
            accounts(&db_path),
            ["alice", "bob"],
            "the pre-restore backup undoes the restore"
        );
        assert_eq!(
            list(data).unwrap().len(),
            2,
            "two pre-restore backups in backups/"
        );
    }

    #[test]
    fn restore_refuses_running_server_newer_schema_and_junk() {
        let dir = tempfile::tempdir().unwrap();
        let (data, db_path) = (dir.path(), dir.path().join("rappy.sqlite3"));
        add(&db_path, "alice");
        let b = data.join("b.sqlite3");
        create(&db_path, &b).unwrap();

        let running = DataDirLock::acquire(data).unwrap();
        assert!(matches!(
            restore(data, &db_path, &b),
            Err(BackupError::InUse)
        ));
        drop(running);

        let newer = data.join("newer.sqlite3");
        create(&db_path, &newer).unwrap();
        let c = Connection::open(&newer).unwrap();
        c.pragma_update(None, "user_version", 999i64).unwrap();
        drop(c);
        assert!(matches!(
            restore(data, &db_path, &newer),
            Err(BackupError::TooNew { found: 999, .. })
        ));

        let junk = data.join("junk.sqlite3");
        std::fs::write(&junk, b"definitely not sqlite, just bytes ".repeat(200)).unwrap();
        assert!(restore(data, &db_path, &junk).is_err());

        assert_eq!(
            accounts(&db_path),
            ["alice"],
            "failed restores leave the database untouched"
        );
    }
}
