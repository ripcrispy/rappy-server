//! Windows tray program: runs the server with an icon in the notification area and a menu (server console, admin
//! prompt, account sign-up page, config, data folder, restart, exit). It has no console window of its own: the log goes to
//! `<data_dir>/logs/rappy-server.log`, which "Open server console" shows live. Not built for other systems, where
//! `rappy-server run` is the way to run the server.
//!
//! Usage: `rappy-server-tray.exe [--config <file>]`; the default is `config\rappy.toml` next to the program.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("rappy-server-tray is for Windows; run the server with `rappy-server run`.");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    tray::main()
}

#[cfg(windows)]
mod tray {
    use rappy_server::app;
    use rappy_server::config::Config;
    use rappy_server::ship::ShipHandle;
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitCode};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::sync::watch;
    use tray_item::{IconSource, TrayItem};

    /// The icon's name in assets/rappy-server.rc.
    const ICON: &str = "rappy-server-icon";
    const STATUS_PERIOD: Duration = Duration::from_secs(3);

    #[derive(Clone, Copy)]
    enum Action {
        Restart,
        Exit,
    }

    enum Status {
        Starting,
        Running(ShipHandle),
        Stopped(String),
    }

    impl Status {
        /// (menu status line, tooltip of at most 127 characters).
        fn describe(&self) -> (String, String) {
            match self {
                Status::Starting => ("Starting...".into(), "rappy-server: starting".into()),
                Status::Running(ship) => {
                    let n = ship
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .players_online();
                    let players = if n == 1 {
                        "1 player".into()
                    } else {
                        format!("{n} players")
                    };
                    (
                        format!("Running: {players} online"),
                        format!("rappy-server: {players} online"),
                    )
                }
                Status::Stopped(why) => (
                    format!("Stopped: {why} (see the console)"),
                    "rappy-server: stopped".into(),
                ),
            }
        }
    }

    pub fn main() -> ExitCode {
        let config_path = config_path();
        let first = Config::load(&config_path);
        init_logging(&config_path, first.as_ref().ok());
        let log_file = log_path(&config_path, first.as_ref().ok());
        let data_dir = first.as_ref().ok().map(|c| c.data_dir(&config_path, None));
        tracing::info!(
            config = %config_path.display(),
            log = %log_file.display(),
            data = ?data_dir.as_deref().map(Path::display).map(|d| d.to_string()),
            "tray started"
        );
        let url = |mut a: std::net::SocketAddr| {
            if a.ip().is_unspecified() {
                a.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
            }
            format!("http://{a}/")
        };
        let web = first
            .as_ref()
            .ok()
            .and_then(|c| c.web.as_ref())
            .map(|w| url(w.bind));
        let console = first
            .as_ref()
            .ok()
            .and_then(|c| c.admin.as_ref())
            .map(|a| url(a.bind));

        let (actions, action_rx) = mpsc::channel::<Action>();
        let (stop, _) = watch::channel(false);
        let stop = Arc::new(stop);
        let status = Arc::new(Mutex::new(Status::Starting));
        let tray = match build_tray(
            &config_path,
            &log_file,
            data_dir,
            web,
            console,
            &actions,
            &stop,
        ) {
            Ok(t) => Arc::new(Mutex::new(t)),
            Err(e) => {
                tracing::error!(error = %e, "cannot create the tray icon");
                return ExitCode::FAILURE;
            }
        };
        let status_id = STATUS_ID;
        {
            let (tray, status) = (tray.clone(), status.clone());
            std::thread::spawn(move || {
                loop {
                    let (line, tip) = status.lock().unwrap_or_else(|e| e.into_inner()).describe();
                    let mut t = tray.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = t.inner_mut().set_label(&line, status_id);
                    let _ = t.inner_mut().set_tooltip(&tip);
                    drop(t);
                    std::thread::sleep(STATUS_PERIOD);
                }
            });
        }

        loop {
            stop.send_replace(false);
            *status.lock().unwrap_or_else(|e| e.into_inner()) = Status::Starting;
            let result = Config::load(&config_path)
                .map_err(|e| -> app::BoxError { e.into() })
                .and_then(|cfg| {
                    let data_dir = cfg.data_dir(&config_path, None);
                    let content_dir = cfg.content_dir(&config_path);
                    let running = status.clone();
                    app::run(
                        &cfg,
                        &config_path,
                        &data_dir,
                        &data_dir.join("rappy.sqlite3"),
                        &content_dir,
                        Some(stop.subscribe()),
                        move |ship| {
                            *running.lock().unwrap_or_else(|e| e.into_inner()) =
                                Status::Running(ship);
                        },
                    )
                });
            let why = match result {
                Ok(()) => "by request".to_string(),
                Err(e) => {
                    tracing::error!("{e}");
                    "an error".to_string()
                }
            };
            *status.lock().unwrap_or_else(|e| e.into_inner()) = Status::Stopped(why);
            // A Restart or Exit from the menu is already waiting; after a failure, wait for one.
            match action_rx.recv() {
                Ok(Action::Restart) => tracing::info!("restarting"),
                Ok(Action::Exit) | Err(_) => break,
            }
        }
        tracing::info!("tray program exiting");
        ExitCode::SUCCESS
    }

    /// Menu id of the status line (the first item tray-item adds is 0).
    const STATUS_ID: u32 = 0;

    fn build_tray(
        config_path: &Path,
        log_file: &Path,
        data_dir: Option<PathBuf>,
        web: Option<String>,
        console: Option<String>,
        actions: &mpsc::Sender<Action>,
        stop: &Arc<watch::Sender<bool>>,
    ) -> Result<TrayItem, tray_item::TIError> {
        let mut tray = TrayItem::new("rappy-server", IconSource::Resource(ICON))?;
        let id = tray.inner_mut().add_label_with_id("Starting...")?;
        debug_assert_eq!(id, STATUS_ID);
        tray.inner_mut().add_separator()?;
        if let Some(url) = console {
            tray.add_menu_item("Open web console", move || {
                launch(Command::new("explorer.exe").arg(&url));
            })?;
        }
        let log = log_file.to_path_buf();
        tray.add_menu_item("Open server console", move || open_console(&log))?;
        let config = config_path.to_path_buf();
        tray.add_menu_item("Open admin prompt", move || open_admin_prompt(&config))?;
        if let Some(url) = web {
            tray.add_menu_item("Open the public site", move || {
                launch(Command::new("explorer.exe").arg(&url));
            })?;
        }
        let config = config_path.to_path_buf();
        tray.add_menu_item("Edit config file", move || {
            launch(Command::new("notepad.exe").arg(&config));
        })?;
        if let Some(dir) = data_dir {
            tray.add_menu_item("Open data folder", move || {
                launch(Command::new("explorer.exe").arg(&dir));
            })?;
        }
        tray.inner_mut().add_separator()?;
        for (label, action) in [("Restart server", Action::Restart), ("Exit", Action::Exit)] {
            let (actions, stop) = (actions.clone(), stop.clone());
            tray.add_menu_item(label, move || {
                let _ = actions.send(action);
                stop.send_replace(true);
            })?;
        }
        Ok(tray)
    }

    /// `--config <file>`, or `config\rappy.toml` next to this program (a double-click starts it in its own folder,
    /// but a shortcut may not). Made absolute: the menu hands derived paths to Explorer and PowerShell, which do not
    /// start in our folder (found live: a relative data folder opened Documents and the console found no log).
    fn config_path() -> PathBuf {
        let p = given_config_path();
        std::path::absolute(&p).unwrap_or(p)
    }

    fn given_config_path() -> PathBuf {
        let mut args = std::env::args_os().skip(1);
        while let Some(a) = args.next() {
            if a == "--config"
                && let Some(p) = args.next()
            {
                return PathBuf::from(p);
            }
        }
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        exe_dir.join("config").join("rappy.toml")
    }

    /// `<data_dir>/logs/rappy-server.log`; next to the config if the config does not load.
    fn log_path(config_path: &Path, cfg: Option<&Config>) -> PathBuf {
        match cfg {
            Some(c) => c
                .data_dir(config_path, None)
                .join("logs")
                .join("rappy-server.log"),
            None => config_path.with_file_name("rappy-server.log"),
        }
    }

    /// The log goes to a file (no console here). shortcut: the file grows without rotation; rotate it when servers
    /// run for months.
    fn init_logging(config_path: &Path, cfg: Option<&Config>) {
        let path = log_path(config_path, cfg);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let filter = cfg.map_or("info", |c| c.logging.filter.as_str());
        let filter = tracing_subscriber::EnvFilter::try_new(filter)
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
        match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            Ok(file) => tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_writer(rappy_server::log_hub::Tee(Mutex::new(file)))
                .init(),
            Err(_) => tracing_subscriber::fmt().with_env_filter(filter).init(),
        }
    }

    /// A PowerShell window following the log, as a console would show it.
    fn open_console(log: &Path) {
        let path = quote(&log.display().to_string());
        open_powershell(
            "rappy-server console",
            &format!("Get-Content -LiteralPath {path} -Wait -Tail 200"),
        );
    }

    /// A PowerShell prompt in this program's folder where `rs …` runs `rappy-server.exe --config <this config> …`,
    /// so admin commands reach the same data as the running server.
    fn open_admin_prompt(config: &Path) {
        let dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        open_powershell("rappy-server admin prompt", &admin_script(&dir, config));
    }

    /// The prompt's setup: `rs` and a short list of common commands.
    fn admin_script(dir: &Path, config: &Path) -> String {
        let exe = quote(&dir.join("rappy-server.exe").display().to_string());
        let (dir, config) = (
            quote(&dir.display().to_string()),
            quote(&config.display().to_string()),
        );
        let help = [
            "rappy-server admin prompt: rs runs rappy-server.exe with this server's config.",
            "  rs account add <name>",
            "  '<access key>' | rs gc-license add --account <name> --serial 12-3456-7890",
            "  rs moderation kick --account <name>    (also ban, mute, ip-ban, set-role, audit)",
            "  rs backup create",
            "  rs quest import <newserv system\\quests folder> --replace",
            "  rs --help    (every command; add --help after one for its options)",
        ]
        .map(|l| format!("Write-Host {}", quote(l)))
        .join("; ");
        format!(
            "Set-Location -LiteralPath {dir}; function rs {{ & {exe} --config {config} @args }}; {help}"
        )
    }

    /// A PowerShell single-quoted string.
    fn quote(s: &str) -> String {
        format!("'{}'", s.replace('\'', "''"))
    }

    /// Run `script` in a new PowerShell window. Started through `start` (cmd itself hidden) so the window gets a
    /// console and output handles of its own: a child started directly takes this program's handles, which a GUI
    /// program does not have (found live: the console window stayed empty).
    fn open_powershell(title: &str, script: &str) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Inside cmd's double quotes only `"` and `%` are special; the scripts use single quotes and Windows paths
        // cannot hold `"`. shortcut: a `%` in a path may be expanded by cmd; quote it if anyone installs under such a
        // folder.
        launch(
            Command::new("cmd.exe")
                .raw_arg(format!(
                    r#"/c start "{title}" powershell.exe -NoExit -NoProfile -Command "{script}""#
                ))
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()),
        );
    }

    fn launch(cmd: &mut Command) {
        if let Err(e) = cmd.spawn() {
            tracing::warn!(error = %e, "could not open it from the tray menu");
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The prompt's setup runs in PowerShell even with an apostrophe in the paths: it changes folder, defines
        /// `rs` for this program's folder and config, and prints the help.
        #[test]
        fn admin_prompt_script_runs() {
            let dir = tempfile::tempdir().unwrap();
            let server = dir.path().join("Rappy's server");
            std::fs::create_dir_all(&server).unwrap();
            let config = server.join("config").join("rappy.toml");
            let script = admin_script(&server, &config);
            let out = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-Command",
                    // Written directly: PowerShell wraps its normal output at the console width.
                    &format!(
                        "{script}; [Console]::Out.WriteLine((Get-Location).Path); \
                         [Console]::Out.WriteLine((Get-Command rs).Definition)"
                    ),
                ])
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success(),
                "{text}{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(text.contains("rappy-server admin prompt"), "{text}");
            // PowerShell expands a short temp path (C:\Users\RUNNER~1), so compare only the end of it.
            let folder = Path::new(dir.path().file_name().unwrap()).join("Rappy's server");
            assert!(
                text.lines()
                    .any(|l| l.trim_end().ends_with(&folder.display().to_string())),
                "changed folder: {text}"
            );
            assert!(
                text.contains("rappy-server.exe") && text.contains("rappy.toml"),
                "rs: {text}"
            );
        }
    }
}
