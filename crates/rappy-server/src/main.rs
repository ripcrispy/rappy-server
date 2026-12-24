//! rappy-server: portable all-in-one PSO server binary.

use clap::{Parser, Subcommand};
use rappy_server::config::Config;
use rappy_server::{app, backup, characters, clock, db, identity, moderation, quests};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

type BoxError = Box<dyn std::error::Error>;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Path to the TOML configuration file.
    #[arg(long, global = true, default_value = "config/rappy.toml")]
    config: PathBuf,
    /// Override `paths.data_dir` from the config file.
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the server and run until Ctrl+C.
    Run,
    /// Validate the configuration file and exit.
    CheckConfig,
    /// Readiness check: config valid, database present, migrated and intact. Exit 0 if ready.
    Health,
    /// Manage Rappy accounts.
    #[command(subcommand)]
    Account(AccountCmd),
    /// Manage GameCube licences linked to accounts.
    #[command(subcommand)]
    GcLicense(GcLicenseCmd),
    /// Inspect saved characters (read-only).
    #[command(subcommand)]
    Character(CharacterCmd),
    /// Back up or restore the database.
    #[command(subcommand)]
    Backup(BackupCmd),
    /// Manage the operator's quest files in the content directory.
    #[command(subcommand)]
    Quest(QuestCmd),
    /// The web admin console.
    #[command(subcommand)]
    Admin(AdminCmd),
    /// GameCube map and item data for map and item tracking (operator-supplied, kept in the content directory).
    #[command(subcommand)]
    Data(DataCmd),
    /// Bans, mutes, kicks and the audit log. A running server applies them within a few seconds.
    Moderation {
        /// Who is acting (recorded in the audit log). Defaults to the OS user name.
        #[arg(long, global = true)]
        by: Option<String>,
        #[command(subcommand)]
        cmd: ModerationCmd,
    },
}

#[derive(Subcommand)]
enum BackupCmd {
    /// Write a consistent backup (safe while the server runs). Default: <data dir>/backups/rappy-<UTC time>.sqlite3
    Create {
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// List backups in <data dir>/backups.
    List,
    /// Replace the database with a backup. The server must be stopped; the current database is backed up first.
    Restore {
        /// The backup file; a name alone is looked for in <data dir>/backups too.
        #[arg(long)]
        from: PathBuf,
        /// Confirm replacing the current database.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum ModerationCmd {
    /// Ban an account (permanent unless --hours is given) and disconnect it if online.
    Ban {
        #[arg(long)]
        account: String,
        #[arg(long)]
        hours: Option<u32>,
        #[arg(long)]
        reason: String,
    },
    /// Lift a ban.
    Unban {
        #[arg(long)]
        account: String,
        #[arg(long, default_value = "")]
        reason: String,
    },
    /// Stop an account's chat (permanent unless --hours is given).
    Mute {
        #[arg(long)]
        account: String,
        #[arg(long)]
        hours: Option<u32>,
        #[arg(long, default_value = "")]
        reason: String,
    },
    /// Lift a mute.
    Unmute {
        #[arg(long)]
        account: String,
        #[arg(long, default_value = "")]
        reason: String,
    },
    /// Disconnect an account's current session.
    Kick {
        #[arg(long)]
        account: String,
        #[arg(long, default_value = "")]
        reason: String,
    },
    /// Ban an IP address or network (e.g. 203.0.113.7 or 203.0.113.0/24; permanent unless --hours is given).
    /// New connections from it are refused and matching players are disconnected.
    IpBan {
        #[arg(long)]
        ip: moderation::IpNet,
        #[arg(long)]
        hours: Option<u32>,
        #[arg(long)]
        reason: String,
    },
    /// Lift an IP ban (give the network exactly as `ip-bans` lists it, or the same address/prefix).
    IpUnban {
        #[arg(long)]
        ip: moderation::IpNet,
        #[arg(long, default_value = "")]
        reason: String,
    },
    /// List the IP bans in force.
    IpBans,
    /// Give an account a role: player (default) or moderator (may use $kick, $mute, $ban, $ann … in game).
    SetRole {
        #[arg(long)]
        account: String,
        #[arg(long)]
        role: String,
    },
    /// Show recent moderation and admin actions.
    Audit {
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
}

#[derive(Subcommand)]
enum DataCmd {
    /// Copy the GameCube maps and tables of a newserv `system` folder into the content directory.
    Import {
        /// newserv's `system` folder.
        source: PathBuf,
    },
    /// Load the imported data and report what was found.
    Check,
}

#[derive(Subcommand)]
enum AdminCmd {
    /// Set the web console's password (at least 10 characters), read from the first line of stdin.
    SetPassword,
}

#[derive(Subcommand)]
enum QuestCmd {
    /// Copy the GameCube English quests of a newserv `system/quests` folder into `<content_dir>/quests` and write
    /// `quests.toml` for them. Restart the server to load them.
    Import {
        /// newserv's `system/quests` folder (or one laid out the same way).
        source: PathBuf,
        /// Replace an existing `quests.toml` (the old one is kept as `quests.toml.bak`).
        #[arg(long)]
        replace: bool,
    },
}

#[derive(Subcommand)]
enum CharacterCmd {
    /// List an account's GameCube characters as last reported by the client.
    List {
        #[arg(long)]
        account: String,
    },
}

#[derive(Subcommand)]
enum AccountCmd {
    /// Create an account.
    Add { username: String },
    /// Set an account's status (active, suspended, disabled).
    SetStatus { username: String, status: String },
}

#[derive(Subcommand)]
enum GcLicenseCmd {
    /// Link a GameCube serial to an account. Reads the access key from the first line of stdin.
    Add {
        #[arg(long)]
        account: String,
        /// Serial as the game shows it (10 digits, dashes optional, e.g. 12-3456-7890), or as the client sends it
        /// (up to 8 hex digits).
        #[arg(long)]
        serial: String,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let cfg = match Config::load(&cli.config) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let data_dir = cfg.data_dir(&cli.config, cli.data_dir.as_deref());
    let db_path = data_dir.join("rappy.sqlite3");
    let content_dir = cfg.content_dir(&cli.config);

    let result: Result<(), BoxError> = match cli.command {
        Command::CheckConfig => match quests::QuestIndex::load(&content_dir) {
            Ok(q) => {
                println!(
                    "config ok (data dir: {}, {} quests in {})",
                    data_dir.display(),
                    q.len(),
                    content_dir.display()
                );
                if cfg.gc_login.is_some_and(|g| g.ship_bind.is_none()) {
                    println!("note: {}", rappy_server::config::MEET_NEEDS_SHIP);
                }
                Ok(())
            }
            Err(e) => Err(format!("quests: {e}").into()),
        },
        Command::Quest(QuestCmd::Import { source, replace }) => {
            quests::import(&source, &content_dir, replace)
                .map(|report| {
                    for line in &report.skipped {
                        println!("skipped {line}");
                    }
                    println!(
                        "imported {} quests into {} ({} skipped); restart the server to load them",
                        report.imported,
                        content_dir.join("quests").display(),
                        report.skipped.len()
                    );
                })
                .map_err(Into::into)
        }
        Command::Health => match db::check_ready(&db_path) {
            Ok(()) => {
                println!("ready");
                Ok(())
            }
            Err(e) => Err(format!("not ready: database {}: {e}", db_path.display()).into()),
        },
        Command::Run => {
            init_tracing(&cfg.logging.filter);
            let r = app::run(
                &cfg,
                &cli.config,
                &data_dir,
                &db_path,
                &content_dir,
                None,
                |_| {},
            );
            if let Err(e) = &r {
                tracing::error!("{e}");
            }
            return if r.is_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
        Command::Account(cmd) => admin(&data_dir, &db_path, |conn| match cmd {
            AccountCmd::Add { username } => {
                let id = identity::create_account(conn, &username)?;
                println!("created account {username:?} (id {id})");
                Ok(())
            }
            AccountCmd::SetStatus { username, status } => {
                identity::set_account_status(conn, &username, &status)?;
                println!("account {username:?} is now {status}");
                Ok(())
            }
        }),
        Command::Backup(cmd) => backup_cmd(cmd, &data_dir, &db_path),
        Command::Moderation { by, cmd } => admin(&data_dir, &db_path, |conn| {
            let actor = by
                .or_else(|| std::env::var("USERNAME").ok())
                .or_else(|| std::env::var("USER").ok())
                .unwrap_or_else(|| "cli".into());
            let until = |hours: Option<u32>| hours.map(|h| unix_now() + i64::from(h) * 3600);
            match cmd {
                ModerationCmd::Ban {
                    account,
                    hours,
                    reason,
                } => {
                    moderation::ban(conn, &actor, &account, until(hours), &reason)?;
                    println!(
                        "banned {account:?} ({})",
                        hours.map_or("permanent".into(), |h| format!("{h} h"))
                    );
                }
                ModerationCmd::Unban { account, reason } => {
                    moderation::unban(conn, &actor, &account, &reason)?;
                    println!("unbanned {account:?}");
                }
                ModerationCmd::Mute {
                    account,
                    hours,
                    reason,
                } => {
                    moderation::mute(conn, &actor, &account, until(hours), &reason)?;
                    println!(
                        "muted {account:?} ({})",
                        hours.map_or("permanent".into(), |h| format!("{h} h"))
                    );
                }
                ModerationCmd::Unmute { account, reason } => {
                    moderation::unmute(conn, &actor, &account, &reason)?;
                    println!("unmuted {account:?}");
                }
                ModerationCmd::Kick { account, reason } => {
                    moderation::kick(conn, &actor, &account, &reason)?;
                    println!(
                        "kick requested for {account:?} (applies if online within a few seconds)"
                    );
                }
                ModerationCmd::IpBan { ip, hours, reason } => {
                    moderation::ip_ban(conn, &actor, ip, until(hours), &reason)?;
                    println!(
                        "banned {ip} ({})",
                        hours.map_or("permanent".into(), |h| format!("{h} h"))
                    );
                }
                ModerationCmd::IpUnban { ip, reason } => {
                    moderation::ip_unban(conn, &actor, ip, &reason)?;
                    println!("unbanned {ip}");
                }
                ModerationCmd::SetRole { account, role } => {
                    moderation::set_role(conn, &actor, &account, &role)?;
                    println!("{account:?} is now a {role}");
                }
                ModerationCmd::IpBans => {
                    let bans = moderation::active_ip_bans(conn)?;
                    if bans.is_empty() {
                        println!("no IP bans in force");
                    }
                    for b in bans {
                        println!("{b}");
                    }
                }
                ModerationCmd::Audit { limit } => {
                    for e in moderation::audit_log(conn, limit)? {
                        let at = clock::display(e.at);
                        println!(
                            "{at}  {:<10} {:<8} {:<16} {}",
                            e.actor, e.action, e.target, e.detail
                        );
                    }
                }
            }
            Ok(())
        }),
        Command::Character(CharacterCmd::List { account }) => admin(&data_dir, &db_path, |conn| {
            let list = characters::list_for_account(conn, &account)?;
            if list.is_empty() {
                println!("no saved characters for {account:?}");
            }
            for c in list {
                println!("{c}");
            }
            Ok(())
        }),
        Command::Data(DataCmd::Import { source }) => {
            rappy_server::game_data::import(&source, &content_dir)
                .map(|r| {
                    println!(
                        "imported {} map files and {} tables into {}; restart the server (or `reload` in the web \
                         console) to use them",
                        r.map_files,
                        r.tables,
                        content_dir.display()
                    );
                })
                .map_err(Into::into)
        }
        Command::Data(DataCmd::Check) => rappy_server::game_data::ItemNames::load(&content_dir)
            .map(|names| println!("item names: {}", names.len()))
            .map_err(Into::into),
        Command::Admin(AdminCmd::SetPassword) => admin(&data_dir, &db_path, |conn| {
            eprintln!("Type the new web console password, then Enter:");
            let mut password = String::new();
            std::io::stdin().read_line(&mut password)?;
            rappy_server::admin_auth::set_password(conn, password.trim_end_matches(['\r', '\n']))?;
            println!("web console password set");
            Ok(())
        }),
        Command::GcLicense(GcLicenseCmd::Add { account, serial }) => {
            admin(&data_dir, &db_path, |conn| {
                let serial_n = identity::parse_serial(&serial).ok_or(
                    "serial must be the game's 10 digits (12-3456-7890) or 1-8 hex digits, and not zero",
                )?;
                let mut key = String::new();
                std::io::stdin().read_line(&mut key)?;
                identity::add_gc_license(
                    conn,
                    &account,
                    serial_n,
                    key.trim_end_matches(['\r', '\n']),
                )?;
                println!(
                    "linked GameCube serial {:02}-{:04}-{:04} (sent as {serial_n:08X}) to account {account:?}",
                    serial_n / 100_000_000,
                    serial_n / 10_000 % 10_000,
                    serial_n % 10_000
                );
                Ok(())
            })
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn admin(
    data_dir: &Path,
    db_path: &Path,
    f: impl FnOnce(&mut rusqlite::Connection) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    std::fs::create_dir_all(data_dir)?;
    let mut conn = db::open(db_path)?;
    let r = f(&mut conn);
    db::close(conn)?;
    r
}

fn backup_cmd(cmd: BackupCmd, data_dir: &Path, db_path: &Path) -> Result<(), BoxError> {
    match cmd {
        BackupCmd::Create { out } => {
            std::fs::create_dir_all(data_dir)?;
            let out = out.unwrap_or_else(|| backup::default_path(data_dir, "rappy"));
            let bytes = backup::create(db_path, &out)?;
            println!(
                "backup written: {} ({bytes} bytes, verified)",
                out.display()
            );
        }
        BackupCmd::List => {
            let files = backup::list(data_dir)?;
            if files.is_empty() {
                println!(
                    "no backups in {}",
                    data_dir.join(backup::BACKUP_DIR).display()
                );
            }
            for f in files {
                println!("{:>10} bytes  {}", f.bytes, f.path.display());
            }
        }
        BackupCmd::Restore { from, yes } => {
            if !yes {
                return Err(
                    "restore replaces the current database; re-run with --yes to confirm".into(),
                );
            }
            match backup::restore(data_dir, db_path, &from)? {
                Some(prev) => println!(
                    "restored {}; previous database saved to {}",
                    from.display(),
                    prev.display()
                ),
                None => println!(
                    "restored {} (there was no previous database)",
                    from.display()
                ),
            }
        }
    }
    Ok(())
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn init_tracing(filter: &str) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(filter));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        // Colours only in a terminal: not in journald, files or pipes.
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .with_writer(rappy_server::log_hub::Tee(std::io::stdout))
        .init();
}

#[cfg(test)]
mod tests {
    #[test]
    fn serials_as_shown_by_the_game_or_as_sent() {
        assert_eq!(
            rappy_server::identity::parse_serial("12-3456-7890"),
            Some(1_234_567_890)
        );
        assert_eq!(
            rappy_server::identity::parse_serial("1234567890"),
            Some(0x4996_02D2)
        );
        assert_eq!(
            rappy_server::identity::parse_serial("499602D2"),
            Some(1_234_567_890),
            "hex form"
        );
        assert_eq!(
            rappy_server::identity::parse_serial("12345678"),
            Some(0x1234_5678),
            "8 digits stay hex"
        );
        assert_eq!(
            rappy_server::identity::parse_serial("4294967296"),
            None,
            "does not fit 32 bits"
        );
        assert_eq!(rappy_server::identity::parse_serial("00-0000-0000"), None);
    }
}
