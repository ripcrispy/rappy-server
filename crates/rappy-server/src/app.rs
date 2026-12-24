//! Running the server: listeners, background tasks and shutdown. Shared by the `rappy-server` command line and the
//! Windows tray (`rappy-server-tray`), which stops it through `stop` to restart or exit.

use crate::config::Config;
use crate::ship::ShipHandle;
use crate::{admin_web, backup, db, dns, events, gc, item_moves, moderation, reload, ship, web};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

pub type BoxError = Box<dyn std::error::Error>;

const MODERATION_PERIOD: Duration = Duration::from_secs(5);
/// How often the config file and quest index are checked for changes (`reload`).
const RELOAD_CHECK_PERIOD: Duration = Duration::from_secs(10);
/// How often the event schedule checks the date (a change applies within this time of UTC midnight).
const EMPTY_TEAM_CHECK_PERIOD: Duration = Duration::from_secs(1);
const EVENT_CHECK_PERIOD: Duration = Duration::from_secs(600);

/// How often the server checks whether an automatic backup is due.
const BACKUP_CHECK_PERIOD: Duration = Duration::from_secs(600);

pub fn run(
    cfg: &Config,
    config_path: &Path,
    data_dir: &Path,
    db_path: &Path,
    content_dir: &Path,
    stop: Option<watch::Receiver<bool>>,
    on_start: impl FnOnce(ShipHandle),
) -> Result<(), BoxError> {
    let content = reload::Content::load(content_dir)?;
    std::fs::create_dir_all(data_dir)
        .map_err(|e| format!("cannot create data dir {}: {e}", data_dir.display()))?;
    // One server per data directory; also keeps `backup restore` away while we run.
    let _lock = backup::DataDirLock::acquire(data_dir)?;
    let db = Arc::new(Mutex::new(db::open(db_path)?));
    tracing::info!(name = %cfg.server.name, data_dir = %data_dir.display(), "rappy-server starting");

    let rt = tokio::runtime::Runtime::new()?;
    tracing::info!(
        quests = content.quests.len(),
        item_names = content.names.len(),
        "content loaded"
    );
    let result = rt.block_on(serve(
        cfg,
        config_path,
        data_dir,
        db.clone(),
        content,
        stop,
        on_start,
    ));
    rt.shutdown_timeout(Duration::from_secs(5));

    match Arc::try_unwrap(db) {
        Ok(m) => {
            db::close(m.into_inner().unwrap_or_else(|e| e.into_inner()))?;
            tracing::info!("database closed cleanly");
        }
        // WAL keeps the data safe; only the checkpoint is skipped.
        Err(_) => tracing::warn!("database still in use at shutdown; skipped WAL checkpoint"),
    }
    result
}

async fn serve(
    cfg: &Config,
    config_path: &Path,
    data_dir: &Path,
    db: gc::Db,
    content: reload::Content,
    stop: Option<watch::Receiver<bool>>,
    on_start: impl FnOnce(ShipHandle),
) -> Result<(), BoxError> {
    let gc = match &cfg.gc_login {
        Some(c) => {
            let l = tokio::net::TcpListener::bind(c.bind)
                .await
                .map_err(|e| format!("cannot bind gc_login listener {}: {e}", c.bind))?;
            tracing::info!(addr = %l.local_addr()?, "GameCube login listener ready");
            let ship_l = match c.ship_bind {
                Some(a) => {
                    let l = tokio::net::TcpListener::bind(a)
                        .await
                        .map_err(|e| format!("cannot bind gc_login ship listener {a}: {e}"))?;
                    tracing::info!(addr = %l.local_addr()?, "GameCube ship listener ready (0x02 greeting)");
                    Some(l)
                }
                None => {
                    tracing::warn!("{}", crate::config::MEET_NEEDS_SHIP);
                    None
                }
            };
            let limits = gc::IpLimits {
                connections: c.max_connections_per_ip,
                failed_logins: c.max_failed_logins_per_ip,
            };
            Some((l, ship_l, limits))
        }
        None => {
            if cfg.web.is_none() {
                tracing::warn!("no listeners configured; nothing will accept connections");
            }
            None
        }
    };
    let dns = match &cfg.dns {
        Some(d) => {
            let s = tokio::net::UdpSocket::bind(d.bind)
                .await
                .map_err(|e| format!("cannot bind dns listener {}: {e}", d.bind))?;
            tracing::info!(addr = %s.local_addr()?, answer = %d.address, "DNS responder ready");
            Some((s, d.address))
        }
        None => None,
    };
    let web = match &cfg.web {
        Some(w) => {
            let l = tokio::net::TcpListener::bind(w.bind)
                .await
                .map_err(|e| format!("cannot bind web listener {}: {e}", w.bind))?;
            tracing::info!(addr = %l.local_addr()?, "sign-up web page ready");
            Some((l, w.registrations_per_ip_per_day))
        }
        None => None,
    };
    let admin = match &cfg.admin {
        Some(a) => {
            let l = tokio::net::TcpListener::bind(a.bind)
                .await
                .map_err(|e| format!("cannot bind admin console {}: {e}", a.bind))?;
            tracing::info!(addr = %l.local_addr()?, "web admin console ready");
            Some(l)
        }
        None => None,
    };
    let mut ship = ship::Ship::new(cfg.server.name.as_bytes());
    reload::apply(&mut ship, cfg, content);
    let ship = std::sync::Arc::new(std::sync::Mutex::new(ship));
    tokio::spawn(reload::watch(
        config_path.to_path_buf(),
        ship.clone(),
        RELOAD_CHECK_PERIOD,
    ));
    tokio::spawn(events::run(ship.clone(), EVENT_CHECK_PERIOD));
    tokio::spawn(crate::ship::open_teams::run(
        ship.clone(),
        EMPTY_TEAM_CHECK_PERIOD,
    ));
    tokio::spawn(backup::automatic(
        config_path.to_path_buf(),
        data_dir.to_path_buf(),
        BACKUP_CHECK_PERIOD,
    ));
    on_start(ship.clone());
    // Bans, kicks and mutes made with `rappy-server moderation …` reach online players within this period.
    tokio::spawn(moderation::enforce(
        db.clone(),
        ship.clone(),
        MODERATION_PERIOD,
    ));
    let (item_db, item_ship) = (db.clone(), ship.clone());
    tokio::spawn(item_moves::run(
        db.clone(),
        ship.clone(),
        item_moves::SAVE_PERIOD,
    ));
    if let Some((s, address)) = dns {
        tokio::spawn(dns::serve(s, address, ship.clone()));
    }
    if let Some(l) = admin {
        tokio::spawn(admin_web::serve(
            l,
            crate::console::Context {
                db: db.clone(),
                ship: ship.clone(),
                config_path: config_path.to_path_buf(),
                data_dir: data_dir.to_path_buf(),
            },
        ));
    }
    if let Some((l, per_ip)) = web {
        tokio::spawn(web::serve(
            l,
            cfg.server.name.clone(),
            db.clone(),
            ship.clone(),
            per_ip,
            cfg.admin.as_ref().map(|a| a.bind),
            web::login_address(cfg),
        ));
    }
    let listeners = async {
        match gc {
            Some((l, ship_l, limits)) => gc::serve(l, ship_l, db, ship, limits).await,
            None => std::future::pending().await,
        }
    };
    let stopped = async {
        match stop {
            // An error means the sender is gone: nobody can ask for a stop any more.
            Some(mut rx) => {
                if rx.wait_for(|&s| s).await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
            None => std::future::pending().await,
        }
    };
    // Service managers (systemd, Docker) stop programs with SIGTERM rather than Ctrl+C.
    let terminated = async {
        #[cfg(unix)]
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
            return;
        }
        std::future::pending::<()>().await;
    };
    tokio::select! {
        () = listeners => {}
        r = tokio::signal::ctrl_c() => r?,
        () = terminated => {}
        () = stopped => {}
    }
    tracing::info!("shutting down");
    item_moves::flush(&item_db, &item_ship).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the tray's Restart and Exit rely on: the server reports that it started, then stops cleanly on request.
    #[test]
    fn runs_until_asked_to_stop() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("rappy.toml");
        std::fs::write(
            &config_path,
            "[server]\nname = \"Rappy\"\n[paths]\ndata_dir = \"data\"\ncontent_dir = \"content\"\n\
             [gc_login]\nbind = \"127.0.0.1:0\"\n",
        )
        .unwrap();
        let cfg = Config::load(&config_path).unwrap();
        let data_dir = cfg.data_dir(&config_path, None);
        let (stop, rx) = watch::channel(false);
        let (started, started_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            run(
                &cfg,
                &config_path,
                &data_dir,
                &data_dir.join("rappy.sqlite3"),
                &cfg.content_dir(&config_path),
                Some(rx),
                move |ship| started.send(ship.lock().unwrap().players_online()).unwrap(),
            )
            .map_err(|e| e.to_string())
        });
        assert_eq!(started_rx.recv_timeout(Duration::from_secs(10)), Ok(0));
        stop.send_replace(true);
        assert_eq!(server.join().unwrap(), Ok(()));
        assert!(dir.path().join("data/rappy.sqlite3").is_file());
    }
}
