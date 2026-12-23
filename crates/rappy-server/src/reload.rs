//! Reload without a restart: the server re-reads its config file and `<content_dir>/quests/quests.toml` when either
//! changes (checked every few seconds), so `quest import` or an edit takes effect while players stay connected.
//! Reloaded: quests, Information entries, the word filter, the Meet address, item and drop settings, imported game
//! data (when the quest index or config changes) and the event schedule. Listener
//! addresses, limits, the data dir and the server name apply at the next restart. A change that does not load is
//! logged and the running settings stay. Quests already running keep their files, as in newserv.

use crate::catalog::Catalog;
use crate::config::Config;
use crate::game_data::ItemNames;
use crate::growth::Growth;
use crate::loot::DropTables;
use crate::map::MapFiles;
use crate::quests::QuestIndex;
use crate::ship::{Ship, ShipHandle};
use crate::word_filter::WordFilter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// What the content dir provides: quests and, once imported (`game_data`), item names, level and mag tables, maps and
/// drop tables.
pub struct Content {
    pub quests: QuestIndex,
    pub names: ItemNames,
    pub catalog: Catalog,
    pub growth: Option<Growth>,
    pub maps: Option<MapFiles>,
    pub drops: Option<DropTables>,
}

impl Content {
    pub fn load(content_dir: &Path) -> Result<Self, String> {
        let names = ItemNames::load(content_dir).map_err(|e| format!("item names: {e}"))?;
        Ok(Self {
            catalog: Catalog::load(content_dir, &names).map_err(|e| format!("items: {e}"))?,
            names,
            quests: QuestIndex::load(content_dir).map_err(|e| format!("quests: {e}"))?,
            growth: Growth::load(content_dir).map_err(|e| format!("level and mag tables: {e}"))?,
            maps: MapFiles::load(content_dir).map_err(|e| format!("maps: {e}"))?,
            drops: DropTables::load(content_dir).map_err(|e| format!("drop tables: {e}"))?,
        })
    }
}

/// Apply the reloadable settings (also used at startup). The config has been validated, so its schedule parses.
pub fn apply(ship: &mut Ship, cfg: &Config, content: Content) {
    ship.information = cfg.information.clone();
    ship.word_filter = WordFilter::new(&cfg.chat.filtered_words);
    ship.public_address = cfg.gc_login.as_ref().and_then(|g| g.public_address);
    ship.item_enforce = cfg.items.enforce;
    ship.keep_unequipped = cfg.items.keep_unequipped;
    ship.content_problems = problems(cfg, &content);
    ship.reload_problem = None;
    ship.quests = Arc::new(content.quests);
    ship.item_names = Arc::new(content.names);
    ship.catalog = Arc::new(content.catalog);
    ship.item_sets = Arc::new(cfg.items.sets.clone());
    ship.growth = content.growth.map(Arc::new);
    if cfg.drops.server && (content.maps.is_none() || content.drops.is_none()) {
        tracing::warn!(
            "[drops] server = true needs the imported maps and tables (`data import`); the games roll drops"
        );
    }
    ship.maps = content.maps;
    ship.drop_tables = content.drops;
    ship.drops = cfg.drops.clone();
    ship.event_schedule = cfg
        .events
        .as_ref()
        .map(|e| crate::events::Schedule::from_config(e).expect("validated with the config"));
}

/// What is wrong or missing in content that did load, in words for the operator.
fn problems(cfg: &Config, content: &Content) -> Vec<String> {
    let mut out = Vec::new();
    if content.quests.is_empty() {
        out.push("No quests: add some with `quest import`.".into());
    }
    if content.names.is_empty() || content.maps.is_none() || content.drops.is_none() {
        out.push("Game data is not imported (`data import`): items have no names and drops are not checked.".into());
        if cfg.drops.server {
            out.push("[drops] server = true does nothing until the game data is imported.".into());
        }
    }
    if !content.catalog.entries.is_empty() {
        for set in &cfg.items.sets {
            if let Err(why) = content.catalog.parse_set(&content.names, set) {
                out.push(format!(
                    "The item set \"{}\" cannot be given: {why}.",
                    set.name
                ));
            }
        }
    }
    let unread = content
        .quests
        .iter()
        .filter(|q| q.map.is_none() && q.mode != crate::quests::Mode::Download)
        .count();
    if unread > 0 {
        out.push(format!(
            "{unread} quests have a map the server cannot read; their drops are not checked."
        ));
    }
    out
}

/// The config and its quest index, or why they do not load.
pub fn load(config_path: &Path) -> Result<(Config, Content), String> {
    let cfg = Config::load(config_path).map_err(|e| e.to_string())?;
    let content = Content::load(&cfg.content_dir(config_path))?;
    Ok((cfg, content))
}

/// `load` off the async runtime: it reads and unpacks every quest.
pub async fn load_blocking(config_path: PathBuf) -> Result<(Config, Content), String> {
    tokio::task::spawn_blocking(move || load(&config_path))
        .await
        .unwrap_or_else(|e| Err(format!("failed: {e}")))
}

/// Modification times of the config file and the quest index (None = missing).
fn stamps(config_path: &Path) -> (Option<SystemTime>, Option<SystemTime>) {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let index = Config::load(config_path).ok().map(|c| {
        c.content_dir(config_path)
            .join("quests")
            .join("quests.toml")
    });
    (modified(config_path), index.as_deref().and_then(modified))
}

/// Reload whenever the config file or the quest index changes.
pub async fn watch(config_path: PathBuf, ship: ShipHandle, period: Duration) {
    let mut seen = stamps(&config_path);
    let mut ticks = tokio::time::interval(period);
    ticks.tick().await; // the first tick is immediate; the startup load already applied everything
    loop {
        ticks.tick().await;
        let now = stamps(&config_path);
        if now == seen {
            continue;
        }
        // A failed load is not retried until the files change again.
        seen = now;
        match load_blocking(config_path.clone()).await {
            Ok((cfg, content)) => {
                let count = content.quests.len();
                apply(
                    &mut ship.lock().unwrap_or_else(|e| e.into_inner()),
                    &cfg,
                    content,
                );
                tracing::info!(
                    quests = count,
                    "reloaded quests, information, word filter and events; listener settings apply at the next restart"
                );
            }
            Err(e) => {
                tracing::warn!(error = %e, "reload failed; keeping the running settings");
                ship.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .reload_problem = Some(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "[server]\nname = \"Rappy\"\n[paths]\ncontent_dir = \"content\"\n";

    fn quest(number: u32) -> String {
        format!(
            "[[quest]]\nnumber = {number}\nepisode = 1\ncategory = \"R\"\nname = \"Q\"\nsummary = \"S\"\n\
             description = \"D\"\nbin = \"q.bin\"\ndat = \"q.dat\"\n"
        )
    }

    #[tokio::test]
    async fn changes_are_picked_up_and_bad_ones_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("rappy.toml");
        let quests = dir.path().join("content/quests");
        std::fs::create_dir_all(&quests).unwrap();
        std::fs::write(quests.join("q.bin"), [1u8; 8]).unwrap();
        std::fs::write(quests.join("q.dat"), [2u8; 8]).unwrap();
        std::fs::write(&config, CONFIG).unwrap();
        let ship: ShipHandle = Arc::new(std::sync::Mutex::new(Ship::default()));
        tokio::spawn(watch(
            config.clone(),
            ship.clone(),
            Duration::from_millis(20),
        ));
        let settle = || tokio::time::sleep(Duration::from_millis(150));
        let count = || ship.lock().unwrap().quests.len();
        settle().await;

        std::fs::write(quests.join("quests.toml"), quest(58)).unwrap();
        settle().await;
        assert_eq!(count(), 1, "new quest index loaded");

        std::fs::write(
            &config,
            format!("{CONFIG}[chat]\nfiltered_words = [\"rappy\"]\n[events]\ndefault = \"xmas\"\n"),
        )
        .unwrap();
        settle().await;
        {
            let ship = ship.lock().unwrap();
            assert_eq!(&*ship.word_filter.apply(b"hi rappy"), b"hi *****");
            assert_eq!(
                ship.event_schedule.as_ref().map(|s| s.event_on(6, 1)),
                Some(1)
            );
        }

        std::fs::write(quests.join("quests.toml"), quest(58) + &quest(58)).unwrap(); // number used twice
        settle().await;
        assert_eq!(count(), 1, "a bad index keeps the running quests");
        std::fs::write(&config, "[server]\nnome = 1\n").unwrap();
        settle().await;
        assert_eq!(count(), 1, "a bad config keeps everything");
        assert!(ship.lock().unwrap().reload_problem.is_some());
        assert!(ship.lock().unwrap().event_schedule.is_some());
    }
}
