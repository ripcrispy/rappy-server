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
use std::time::{Duration, UNIX_EPOCH};

pub const BACKUP_DIR: &str = "backups";
/// File name prefix of automatic backups, the only ones that are deleted when they get old.
const AUTO: &str = "auto";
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
    /// When it was written (unix seconds).
    pub at: i64,
}

impl BackupFile {
    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    fn automatic(&self) -> bool {
        self.name().starts_with(&format!("{AUTO}-"))
    }
}

/// Make a backup if the newest automatic one is at least `every` old (or there is none), then delete automatic ones
/// beyond the newest `keep`. Returns the new backup.
fn automatic_once(
    data_dir: &Path,
    every: Duration,
    keep: usize,
    now: i64,
) -> Result<Option<PathBuf>, BackupError> {
    let last = list(data_dir)?
        .into_iter()
        .filter(BackupFile::automatic)
        .map(|b| b.at)
        .max();
    if last.is_some_and(|at| now - at < every.as_secs() as i64) {
        return Ok(None);
    }
    let out = default_path(data_dir, AUTO);
    create(&data_dir.join("rappy.sqlite3"), &out)?;
    let mut old: Vec<BackupFile> = list(data_dir)?;
    old.retain(BackupFile::automatic);
    old.truncate(old.len().saturating_sub(keep));
    for b in old {
        std::fs::remove_file(&b.path)?;
    }
    Ok(Some(out))
}

/// Make automatic backups while the server runs, by the config's `[backups]` (read again at every check, so changes
/// apply without a restart).
pub async fn automatic(config_path: PathBuf, data_dir: PathBuf, period: Duration) {
    let mut ticks = tokio::time::interval(period);
    loop {
        ticks.tick().await;
        // A config that does not load is reported by `reload`.
        let Ok(cfg) = crate::config::Config::load(&config_path) else {
            continue;
        };
        let (every, keep) = (cfg.backups.every_hours, cfg.backups.keep);
        if every == 0 {
            continue;
        }
        let dir = data_dir.clone();
        let every = Duration::from_secs(u64::from(every) * 3600);
        let done =
            tokio::task::spawn_blocking(move || automatic_once(&dir, every, keep, clock::now()))
                .await;
        match done {
            Ok(Ok(Some(path))) => {
                tracing::info!(path = %path.display(), "automatic backup written")
            }
            Ok(Ok(None)) => {}
            Ok(Err(e)) => tracing::error!(error = %e, "automatic backup failed"),
            Err(e) => tracing::error!(error = %e, "automatic backup failed"),
        }
    }
}

/// Files in `<data_dir>/backups`, oldest first.
pub fn list(data_dir: &Path) -> Result<Vec<BackupFile>, BackupError> {
    let dir = data_dir.join(BACKUP_DIR);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.path().extension().is_some_and(|e| e == "sqlite3") {
            let meta = entry.metadata()?;
            let written = meta.modified()?.duration_since(UNIX_EPOCH);
            let written = written.unwrap_or_default();
            let file = BackupFile {
                path: entry.path(),
                bytes: meta.len(),
                at: written.as_secs() as i64,
            };
            out.push((written, file));
        }
    }
    out.sort_by_key(|(written, _)| *written);
    Ok(out.into_iter().map(|(_, file)| file).collect())
}

/// Replace the server database with `from`. Refuses while the server runs. The current database is backed up first
/// (returned path), so a restore can itself be undone.
pub fn restore(
    data_dir: &Path,
    db_path: &Path,
    from: &Path,
) -> Result<Option<PathBuf>, BackupError> {
    let _lock = DataDirLock::acquire(data_dir)?;
    // A name alone, as the console lists them, is a file in the backups folder.
    let listed = data_dir.join(BACKUP_DIR).join(from);
    let name_only = from.file_name() == Some(from.as_os_str());
    let from = if name_only && !from.exists() && listed.exists() {
        &listed
    } else {
        from
    };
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

        let name = Path::new(undo.file_name().unwrap());
        restore(data, &db_path, name).unwrap(); // the name alone, from the backups folder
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
    fn automatic_backups_are_spaced_and_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        add(&data.join("rappy.sqlite3"), "alice");
        let by_hand = default_path(data, "rappy");
        create(&data.join("rappy.sqlite3"), &by_hand).unwrap();
        let hour = Duration::from_secs(3600);
        let now = clock::now();
        let run = |now| automatic_once(data, hour, 2, now).unwrap();
        let first = run(now).expect("none yet");
        assert_eq!(run(now + 60), None, "too soon");
        // The files are all written now; only the clock moves on.
        run(now + 4000).expect("an hour later");
        assert!(first.exists());
        run(now + 8000).expect("two hours later");
        assert!(!first.exists(), "only the newest two are kept");
        assert!(by_hand.exists(), "backups made by hand stay");
        assert_eq!(list(data).unwrap().len(), 3);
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
