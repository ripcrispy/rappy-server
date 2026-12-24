//! TOML configuration: load, validate, resolve paths.
//!
//! Relative paths in the config file resolve against the directory that
//! contains the config file, so a deployment folder can be moved as a unit.

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub server: ServerConfig,
    #[serde(default)]
    pub paths: PathsConfig,
    #[serde(default)]
    pub logging: LoggingConfig,
    /// GameCube login listener; absent = disabled.
    pub gc_login: Option<GcLoginConfig>,
    /// Entries of the main menu's Information submenu; none = no Information item.
    #[serde(default)]
    pub information: Vec<InformationEntry>,
    #[serde(default)]
    pub chat: ChatConfig,
    /// DNS responder for GC clients; absent = disabled.
    pub dns: Option<DnsConfig>,
    /// Sign-up web page; absent = disabled.
    pub web: Option<WebConfig>,
    /// Lobby holiday events by date; absent = no events unless a moderator sets one.
    pub events: Option<EventsConfig>,
    /// Web admin console; absent = disabled.
    pub admin: Option<AdminConfig>,
    #[serde(default)]
    pub items: ItemsConfig,
    #[serde(default)]
    pub drops: DropsConfig,
    #[serde(default)]
    pub backups: BackupsConfig,
}

/// `[backups]`: automatic database backups (`backup::automatic`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BackupsConfig {
    /// Hours between automatic backups; 0 = none.
    pub every_hours: u32,
    /// Automatic backups to keep; older ones are deleted. Backups made by hand are never deleted.
    pub keep: usize,
}

impl Default for BackupsConfig {
    fn default() -> Self {
        Self {
            every_hours: 24,
            keep: 7,
        }
    }
}

/// `[drops]`: who rolls what enemies and boxes drop.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DropsConfig {
    /// The server rolls drops from the imported tables; false = the leader's game does, as on the original servers.
    pub server: bool,
    /// Times the usual chance that an enemy or box drops anything (server drops only).
    pub drop_rate: f64,
    /// Times the usual chance of each rare item (server drops only).
    pub rare_rate: f64,
}

impl Default for DropsConfig {
    fn default() -> Self {
        Self {
            server: false,
            drop_rate: 1.0,
            rare_rate: 1.0,
        }
    }
}

/// Highest drop or rare rate; far beyond this everything drops its rare anyway.
const RATE_MAX: f64 = 1_000_000.0;

/// `[items]`: item tracking (`items`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ItemsConfig {
    /// Drop item commands that do not add up (newserv disconnects for them); false = only log them.
    pub enforce: bool,
    /// Change the running game at login so its online saves keep every item (`keep_items`). Retail US Plus only.
    pub keep_unequipped: bool,
    /// Sets of items to give from the admin console.
    pub sets: Vec<ItemSet>,
}

/// `[[items.sets]]`: items given together, each as in the console's `give` command, e.g. "Monomate x10".
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ItemSet {
    pub name: String,
    pub items: Vec<String>,
}

impl Default for ItemsConfig {
    fn default() -> Self {
        // One full stack, the most a player can carry, of everything that heals or feeds a mag.
        const SUPPLIES: [&str; 12] = [
            "Monomate",
            "Dimate",
            "Trimate",
            "Monofluid",
            "Difluid",
            "Trifluid",
            "Sol Atomizer",
            "Moon Atomizer",
            "Star Atomizer",
            "Antidote",
            "Antiparalysis",
            "Telepipe",
        ];
        Self {
            enforce: false,
            keep_unequipped: false,
            sets: vec![ItemSet {
                name: "Supply crate".into(),
                items: SUPPLIES.iter().map(|i| format!("{i} x10")).collect(),
            }],
        }
    }
}

/// `[admin]`: the web admin console (`admin_web`). It is plain HTTP with a password: by default it may only listen
/// on this machine.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminConfig {
    pub bind: std::net::SocketAddr,
    /// Allow a non-loopback `bind` (only behind an HTTPS reverse proxy or on a trusted network).
    #[serde(default)]
    pub allow_remote: bool,
}

/// `[events]`: the event outside any period, and dated periods (`events::Schedule`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventsConfig {
    #[serde(default = "no_event")]
    pub default: String,
    #[serde(default)]
    pub schedule: Vec<EventPeriod>,
    /// `override = "<event>"`: this event in every lobby whatever the date, until it is removed again.
    #[serde(default, rename = "override")]
    pub forced: Option<String>,
}

fn no_event() -> String {
    "none".into()
}

/// One `[[events.schedule]]` entry: `event` from `from` to `to` inclusive, as "MM-DD" in UTC.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventPeriod {
    pub event: String,
    pub from: String,
    pub to: String,
}

/// A page where visitors create an account and get a GameCube serial and access key (`crate::web`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebConfig {
    /// TCP address for the page. Plain HTTP: put an HTTPS reverse proxy in front when it is reachable from outside.
    pub bind: std::net::SocketAddr,
    /// Accounts one IP address may create per day.
    #[serde(default = "default_registrations_per_ip")]
    pub registrations_per_ip_per_day: u32,
}

fn default_registrations_per_ip() -> u32 {
    3
}

/// Answers every A query with `address`, so a GC (or Dolphin's HLE adapter) using this server as its DNS finds the
/// ship whatever host name the disc looks up.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsConfig {
    /// UDP address to listen on (the console sends to port 53).
    pub bind: std::net::SocketAddr,
    /// IPv4 address of the GameCube login listener as the client must reach it.
    pub address: std::net::Ipv4Addr,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ChatConfig {
    /// Words masked with `*` in chat, mail and game names (ASCII, case-insensitive, matched anywhere in the text).
    pub filtered_words: Vec<String>,
}

const FILTERED_WORDS_MAX: usize = 1000;
const FILTERED_WORD_LEN_MAX: usize = 32;

/// One Information entry: `title` in the menu, `summary` in the small box while the cursor is on it, `text` when
/// chosen. ASCII only (the client shows ISO-8859-1), `\n` for new lines, `\t` for PSO escapes such as `\tC6` (yellow).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InformationEntry {
    pub title: String,
    pub summary: String,
    pub text: String,
}

/// Limits from the packets: menu names are 16 bytes, 0x11 text 0x1FF, 0xD5 text 0xFFF; 2 bytes go to the "\tE" marker
/// in front of the summary and text. One of the 64 menu entries is "Go back".
const INFO_TITLE_MAX: usize = 15;
const INFO_SUMMARY_MAX: usize = 0x1FF - 2;
const INFO_TEXT_MAX: usize = 0xFFF - 2;
const INFO_ENTRIES_MAX: usize = 63;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GcLoginConfig {
    pub bind: std::net::SocketAddr,
    /// Optional second listener that greets with 0x02 (the ship greeting a GC gets after a redirect) and takes the
    /// licence from 0x9E. "Meet" needs it, and so do clients that start there (the Rappy client's `LobbySession`).
    /// Same limits and ship.
    pub ship_bind: Option<std::net::SocketAddr>,
    /// Simultaneous connections from one IP address.
    #[serde(default = "default_connections_per_ip")]
    pub max_connections_per_ip: usize,
    /// Failed licence checks one IP address may make in a burst; one more per minute after that.
    #[serde(default = "default_failed_logins_per_ip")]
    pub max_failed_logins_per_ip: u32,
    /// Address players outside should use to reach `bind` (IPv4 "a.b.c.d:port"). "Meet" uses its IP with the port of
    /// `ship_bind`. Needed behind NAT or port forwarding; without it the IP each player connected to is used.
    pub public_address: Option<std::net::SocketAddrV4>,
}

/// Said by `check-config` and at startup when `ship_bind` is not set.
pub const MEET_NEEDS_SHIP: &str = "the guild card \"Meet\" button only leads to the main menu: set [gc_login] ship_bind to make it work";

fn default_connections_per_ip() -> usize {
    crate::gc::IpLimits::default().connections
}

fn default_failed_logins_per_ip() -> u32 {
    crate::gc::IpLimits::default().failed_logins
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PathsConfig {
    /// Root for the database, backups and secrets.
    pub data_dir: PathBuf,
    /// Operator-supplied game content (quests). Never committed: it is game data.
    pub content_dir: PathBuf,
}

impl Default for PathsConfig {
    fn default() -> Self {
        // Matches the documented layout: <root>/config/rappy.toml + <root>/data/.
        Self {
            data_dir: PathBuf::from("../data"),
            content_dir: PathBuf::from("../content"),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LoggingConfig {
    /// `tracing` env-filter directive; `RUST_LOG` overrides it.
    pub filter: String,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            filter: "info".into(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read config file {}: {source}", path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid config file {}: {source}", path.display())]
    Parse {
        path: PathBuf,
        source: toml::de::Error,
    },
    #[error("invalid config: {0}")]
    Invalid(String),
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_owned(),
            source,
        })?;
        Self::parse(&text).map_err(|e| match e {
            ConfigError::Parse { source, .. } => ConfigError::Parse {
                path: path.to_owned(),
                source,
            },
            other => other,
        })
    }

    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let cfg: Config = toml::from_str(text).map_err(|source| ConfigError::Parse {
            path: PathBuf::new(),
            source,
        })?;
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if self.server.name.trim().is_empty() {
            return Err(ConfigError::Invalid("server.name must not be empty".into()));
        }
        if self.paths.data_dir.as_os_str().is_empty() {
            return Err(ConfigError::Invalid(
                "paths.data_dir must not be empty".into(),
            ));
        }
        for (name, rate) in [
            ("drop_rate", self.drops.drop_rate),
            ("rare_rate", self.drops.rare_rate),
        ] {
            if !(0.0..=RATE_MAX).contains(&rate) {
                return Err(ConfigError::Invalid(format!(
                    "drops.{name} must be between 0 and {RATE_MAX}"
                )));
            }
        }
        if let Some(set) = self
            .items
            .sets
            .iter()
            .find(|s| s.name.trim().is_empty() || s.items.is_empty())
        {
            return Err(ConfigError::Invalid(format!(
                "items.sets: the set \"{}\" needs a name and items",
                set.name
            )));
        }
        if self.backups.keep == 0 {
            return Err(ConfigError::Invalid(
                "backups.keep must be at least 1 (every_hours = 0 turns automatic backups off)"
                    .into(),
            ));
        }
        if let Some(gc) = &self.gc_login
            && (gc.max_connections_per_ip == 0 || gc.max_failed_logins_per_ip == 0)
        {
            return Err(ConfigError::Invalid(
                "gc_login per-IP limits must be at least 1".into(),
            ));
        }
        if let Some(gc) = &self.gc_login
            && gc.ship_bind == Some(gc.bind)
        {
            return Err(ConfigError::Invalid(
                "gc_login.ship_bind must differ from gc_login.bind".into(),
            ));
        }
        if let Some(a) = self.gc_login.as_ref().and_then(|g| g.public_address)
            && (a.ip().is_unspecified() || a.port() == 0)
        {
            return Err(ConfigError::Invalid(
                "gc_login.public_address needs a real address and port".into(),
            ));
        }
        if let Some(d) = &self.dns
            && d.address.is_unspecified()
        {
            return Err(ConfigError::Invalid(
                "dns.address needs a real address".into(),
            ));
        }
        if self
            .web
            .as_ref()
            .is_some_and(|w| w.registrations_per_ip_per_day == 0)
        {
            return Err(ConfigError::Invalid(
                "web.registrations_per_ip_per_day must be at least 1".into(),
            ));
        }
        if let Some(a) = &self.admin
            && !a.bind.ip().is_loopback()
            && !a.allow_remote
        {
            return Err(ConfigError::Invalid(
                "admin.bind must be a loopback address such as 127.0.0.1:8090 (the console is plain HTTP); set \
                 admin.allow_remote = true only behind HTTPS or on a trusted network"
                    .into(),
            ));
        }
        if let Some(e) = &self.events {
            crate::events::Schedule::from_config(e).map_err(ConfigError::Invalid)?;
        }
        if self.chat.filtered_words.len() > FILTERED_WORDS_MAX {
            return Err(ConfigError::Invalid(format!(
                "at most {FILTERED_WORDS_MAX} chat.filtered_words"
            )));
        }
        for w in &self.chat.filtered_words {
            // At least 2 characters: a single letter would also hit the "\tE" language marker of every line.
            if w.trim().len() < 2
                || w.len() > FILTERED_WORD_LEN_MAX
                || !w.bytes().all(|b| matches!(b, b' '..=b'~'))
            {
                return Err(ConfigError::Invalid(format!(
                    "chat.filtered_words: {w:?} must be 2-{FILTERED_WORD_LEN_MAX} printable ASCII characters"
                )));
            }
        }
        if self.information.len() > INFO_ENTRIES_MAX {
            return Err(ConfigError::Invalid(format!(
                "at most {INFO_ENTRIES_MAX} [[information]] entries"
            )));
        }
        for (i, e) in self.information.iter().enumerate() {
            for (field, value, max) in [
                ("title", &e.title, INFO_TITLE_MAX),
                ("summary", &e.summary, INFO_SUMMARY_MAX),
                ("text", &e.text, INFO_TEXT_MAX),
            ] {
                let bad = |why: &str| {
                    ConfigError::Invalid(format!("information entry {}: {field} {why}", i + 1))
                };
                if value.trim().is_empty() {
                    return Err(bad("must not be empty"));
                }
                if value.len() > max {
                    return Err(bad(&format!("is longer than {max} bytes")));
                }
                if !value
                    .bytes()
                    .all(|b| matches!(b, b' '..=b'~' | b'\n' | b'\t'))
                {
                    return Err(bad("may only use printable ASCII, \\n and \\t"));
                }
            }
        }
        tracing_subscriber::EnvFilter::try_new(&self.logging.filter)
            .map_err(|e| ConfigError::Invalid(format!("logging.filter: {e}")))?;
        Ok(())
    }

    /// Content directory: `paths.content_dir` relative to the config file.
    pub fn content_dir(&self, config_path: &Path) -> PathBuf {
        resolve(config_path, &self.paths.content_dir)
    }

    /// Data directory: CLI override wins, else `paths.data_dir` relative to the config file.
    pub fn data_dir(&self, config_path: &Path, cli_override: Option<&Path>) -> PathBuf {
        match cli_override {
            Some(p) => p.to_owned(),
            None => resolve(config_path, &self.paths.data_dir),
        }
    }
}

fn resolve(config_path: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_owned()
    } else {
        config_path.parent().unwrap_or(Path::new(".")).join(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_config_uses_defaults() {
        let cfg = Config::parse("[server]\nname = \"Rappy\"\n").unwrap();
        assert_eq!(cfg.logging.filter, "info");
        let dir = cfg.data_dir(Path::new("root/config/rappy.toml"), None);
        assert_eq!(dir, Path::new("root/config").join("../data"));
    }

    #[test]
    fn cli_data_dir_overrides_config() {
        let cfg = Config::parse("[server]\nname = \"Rappy\"\n").unwrap();
        let dir = cfg.data_dir(Path::new("c/rappy.toml"), Some(Path::new("/srv/rappy")));
        assert_eq!(dir, Path::new("/srv/rappy"));
    }

    #[test]
    fn rejects_empty_name_unknown_keys_and_bad_filter() {
        assert!(Config::parse("[server]\nname = \" \"\n").is_err());
        assert!(Config::parse("[server]\nname = \"a\"\nport = 1\n").is_err());
        assert!(Config::parse("[server]\nname = \"a\"\n[logging]\nfilter = \"=[\"\n").is_err());
        let gc = "[server]\nname = \"a\"\n[gc_login]\nbind = \"127.0.0.1:9100\"\n";
        assert_eq!(
            Config::parse(gc)
                .unwrap()
                .gc_login
                .unwrap()
                .max_connections_per_ip,
            8
        );
        assert!(Config::parse(&format!("{gc}max_failed_logins_per_ip = 0\n")).is_err());
        assert!(Config::parse(&format!("{gc}ship_bind = \"127.0.0.1:9100\"\n")).is_err());
        assert!(Config::parse(&format!("{gc}ship_bind = \"127.0.0.1:9101\"\n")).is_ok());
        let public = |a: &str| Config::parse(&format!("{gc}public_address = \"{a}\"\n"));
        assert_eq!(
            public("203.0.113.5:9100")
                .unwrap()
                .gc_login
                .unwrap()
                .public_address,
            Some("203.0.113.5:9100".parse().unwrap())
        );
        for bad in [
            "0.0.0.0:9100",
            "203.0.113.5:0",
            "203.0.113.5",
            "[::1]:9100",
            "example.org:9100",
        ] {
            assert!(public(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn information_entries_are_checked() {
        let cfg = |entry: &str| {
            Config::parse(&format!("[server]\nname = \"a\"\n[[information]]\n{entry}"))
        };
        let ok = cfg(
            "title = \"Rules\"\nsummary = \"Read me\"\ntext = \"\\tC6Be nice.\\nNo cheating.\"\n",
        )
        .unwrap();
        assert_eq!(ok.information[0].text, "\tC6Be nice.\nNo cheating.");
        for bad in [
            "title = \"\"\nsummary = \"s\"\ntext = \"t\"\n",
            "title = \"ABCDEFGHIJKLMNOP\"\nsummary = \"s\"\ntext = \"t\"\n",
            "title = \"Café\"\nsummary = \"s\"\ntext = \"t\"\n",
            "title = \"t\"\nsummary = \"s\"\n",
            "title = \"t\"\nsummary = \"s\"\ntext = \"t\"\nextra = 1\n",
        ] {
            assert!(cfg(bad).is_err(), "{bad:?}");
        }
        let long = "x".repeat(INFO_TEXT_MAX + 1);
        assert!(
            cfg(&format!(
                "title = \"t\"\nsummary = \"s\"\ntext = \"{long}\"\n"
            ))
            .is_err()
        );
    }

    #[test]
    fn filtered_words_are_checked() {
        let cfg = |words: &str| {
            Config::parse(&format!(
                "[server]\nname = \"a\"\n[chat]\nfiltered_words = {words}\n"
            ))
        };
        assert_eq!(
            cfg("[\"darn\", \"bad phrase\"]")
                .unwrap()
                .chat
                .filtered_words
                .len(),
            2
        );
        for bad in [
            "[\"\"]",
            "[\"e\"]",
            "[\" \"]",
            "[\"café\"]",
            "[\"a\\tb\"]",
            &format!("[\"{}\"]", "x".repeat(33)),
        ] {
            assert!(cfg(bad).is_err(), "{bad}");
        }
        assert!(
            Config::parse("[server]\nname = \"a\"\n")
                .unwrap()
                .chat
                .filtered_words
                .is_empty()
        );
    }

    #[test]
    fn example_config_is_valid() {
        let example = include_str!("../../../config/rappy.example.toml");
        Config::parse(example).unwrap();

        // With every "#setting" switched on it is still valid, and no setting is left out. ("# text" explains.)
        let all: String = example
            .lines()
            .map(|l| match l.strip_prefix('#') {
                Some(on) if on.starts_with(|c: char| c == '[' || c.is_ascii_lowercase()) => on,
                _ => l,
            })
            .flat_map(|l| [l, "\n"])
            .collect();
        Config::parse(&all).unwrap();
        let fields = include_str!("config.rs")
            .split("#[derive(Debug, thiserror::Error)]")
            .next()
            .unwrap()
            .lines()
            .filter_map(|l| l.strip_prefix("    pub ")?.split_once(": "))
            .map(|(name, _)| if name == "forced" { "override" } else { name });
        for name in fields {
            let known = |l: &str| {
                l.starts_with(&format!("{name} = "))
                    || l == format!("[{name}]")
                    || l == format!("[[{name}]]")
                    || l.ends_with(&format!(".{name}]]"))
            };
            assert!(all.lines().any(known), "{name} is not in the example");
        }
    }
}
