//! Operator-supplied online quests: `<content_dir>/quests/quests.toml` lists them, with `.bin`/`.dat` files already
//! in the client's online format (PRS-compressed, as newserv keeps them). The server never alters quest files; it
//! reads their maps (`map`) for item checks. Quest files are game data: they are never part of this repository.

use crate::map::RawMap;
use crate::quest_condition::Condition;
use rappy_protocol::gc_quest;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Normal,
    Battle,
    Challenge,
    /// Offered from the main menu and saved to the memory card for offline play, never started online.
    Download,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct IndexFile {
    #[serde(default)]
    quest: Vec<Entry>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    number: u32,
    episode: u8,
    #[serde(default = "normal")]
    mode: Mode,
    category: String,
    name: String,
    summary: String,
    description: String,
    bin: String,
    dat: String,
    /// Challenge stage number for the client's times window: Ep I 51-59, Ep II 61-65.
    #[serde(skip_serializing_if = "Option::is_none")]
    stage: Option<u8>,
    /// Other languages' .bin files by newserv's letter (j, e, g, f, s); `bin` serves everyone else.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    languages: std::collections::BTreeMap<String, String>,
    /// Shown only when this holds for every player in the game (`quest_condition` syntax).
    #[serde(skip_serializing_if = "Option::is_none")]
    available_if: Option<String>,
    /// Listed, but only startable when this holds for every player.
    #[serde(skip_serializing_if = "Option::is_none")]
    enabled_if: Option<String>,
    /// Players may join a team while it plays this quest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    joinable: bool,
}

fn normal() -> Mode {
    Mode::Normal
}

#[derive(Debug)]
pub struct Quest {
    pub number: u32,
    pub episode: u8,
    pub mode: Mode,
    pub category: String,
    pub name: String,
    pub summary: String,
    pub description: String,
    /// Challenge stage number (sent in the 0xA3 header), if any.
    pub stage: Option<u8>,
    /// Ready to send (`pad_for_transfer` applied).
    pub bin: Vec<u8>,
    pub dat: Vec<u8>,
    pub available_if: Option<Condition>,
    pub enabled_if: Option<Condition>,
    /// Download quests only: the .bin and .dat as download files (V2-encrypted, headed, padded for transfer).
    pub download: Option<(Vec<u8>, Vec<u8>)>,
    /// Per client language (0 Japanese, 1 English, 2 German, 3 French, 4 Spanish), ready to send; None = `bin`.
    pub bin_by_language: [Option<Vec<u8>>; LANGUAGES.len()],
    /// Players may join a team while it plays this quest.
    pub joinable: bool,
    /// Its enemies and boxes; None if the files cannot be read (then drops are not checked in it).
    pub map: Option<RawMap>,
}

/// Language letters in newserv's file names, indexed by the client's language number.
pub const LANGUAGES: [char; 5] = ['j', 'e', 'g', 'f', 's'];

impl Quest {
    /// The script for a client language (from its login), or the default.
    pub fn bin_for(&self, language: u8) -> &[u8] {
        self.bin_by_language
            .get(usize::from(language))
            .and_then(Option::as_deref)
            .unwrap_or(&self.bin)
    }

    pub fn bin_name(&self) -> String {
        format!("quest{}.bin", self.number)
    }
    pub fn dat_name(&self) -> String {
        format!("quest{}.dat", self.number)
    }
}

#[derive(Debug, Default)]
pub struct QuestIndex {
    quests: Vec<Arc<Quest>>,
}

#[derive(Debug, thiserror::Error)]
pub enum QuestError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("invalid {path}: {source}")]
    Parse {
        path: String,
        source: toml::de::Error,
    },
    #[error("quest {number}: {why}")]
    Invalid { number: u32, why: String },
}

impl QuestIndex {
    /// Load `<content_dir>/quests/quests.toml`; no index file = no quests.
    pub fn load(content_dir: &Path) -> Result<Self, QuestError> {
        let dir = content_dir.join("quests");
        let path = dir.join("quests.toml");
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(source) => {
                return Err(QuestError::Read {
                    path: path.display().to_string(),
                    source,
                });
            }
        };
        let file: IndexFile = toml::from_str(&text).map_err(|source| QuestError::Parse {
            path: path.display().to_string(),
            source,
        })?;
        let mut quests: Vec<Arc<Quest>> = Vec::new();
        for e in file.quest {
            let bad = |why: String| QuestError::Invalid {
                number: e.number,
                why,
            };
            if quests.iter().any(|q| q.number == e.number) {
                return Err(bad("number used twice".into()));
            }
            if !(1..=2).contains(&e.episode) {
                return Err(bad("episode must be 1 or 2".into()));
            }
            if let Some(stage) = e.stage {
                let range = if e.episode == 1 { 51..=59 } else { 61..=65 };
                if e.mode != Mode::Challenge || !range.contains(&stage) {
                    return Err(bad(format!(
                        "stage is only for challenge quests: {}-{} in Episode {}",
                        range.start(),
                        range.end(),
                        e.episode
                    )));
                }
            }
            for (field, value, max) in [
                ("category", &e.category, gc_quest::NAME_MAX),
                ("name", &e.name, gc_quest::NAME_MAX),
                ("summary", &e.summary, gc_quest::SUMMARY_MAX),
                ("description", &e.description, gc_quest::INFO_MAX - 2),
            ] {
                if value.trim().is_empty() || value.len() > max {
                    return Err(bad(format!("{field} must be 1-{max} bytes")));
                }
                if !value
                    .bytes()
                    .all(|b| matches!(b, b' '..=b'~' | b'\n' | b'\t'))
                {
                    return Err(bad(format!(
                        "{field} may only use printable ASCII, \\n and \\t"
                    )));
                }
            }
            let read = |rel: &str| -> Result<Vec<u8>, QuestError> {
                // Files stay inside the quests folder: no absolute paths or "..".
                let rel_path = Path::new(rel);
                if rel_path.is_absolute()
                    || rel_path
                        .components()
                        .any(|c| !matches!(c, std::path::Component::Normal(_)))
                {
                    return Err(bad(format!(
                        "{rel:?} must be a path inside the quests folder"
                    )));
                }
                let data =
                    std::fs::read(dir.join(rel_path)).map_err(|source| QuestError::Read {
                        path: dir.join(rel_path).display().to_string(),
                        source,
                    })?;
                let data = gc_quest::pad_for_transfer(data);
                if data.len() > gc_quest::FILE_MAX {
                    return Err(bad(format!(
                        "{rel:?} is larger than {} bytes",
                        gc_quest::FILE_MAX
                    )));
                }
                Ok(data)
            };
            let condition =
                |field: &str, text: &Option<String>| -> Result<Option<Condition>, QuestError> {
                    text.as_deref()
                        .map(Condition::parse)
                        .transpose()
                        .map_err(|why| bad(format!("{field}: {why}")))
                };
            let available_if = condition("available_if", &e.available_if)?;
            let enabled_if = condition("enabled_if", &e.enabled_if)?;
            let (bin, dat) = (read(&e.bin)?, read(&e.dat)?);
            let download = if e.mode == Mode::Download {
                Some(download_files(&bin, &dat).map_err(bad)?)
            } else {
                None
            };
            let mut bin_by_language: [Option<Vec<u8>>; LANGUAGES.len()] = Default::default();
            for (letter, path) in &e.languages {
                let i = LANGUAGES
                    .iter()
                    .position(|l| letter.len() == 1 && letter.starts_with(*l))
                    .ok_or_else(|| {
                        bad(format!("language {letter:?} is not one of j, e, g, f, s"))
                    })?;
                bin_by_language[i] = Some(read(path)?);
            }
            let map = match e.mode {
                Mode::Download => None,
                _ => quest_map(&bin, &dat, e.episode)
                    .inspect_err(|why| {
                        tracing::warn!(quest = e.number, %why, "quest map not readable; its drops are not checked");
                    })
                    .ok(),
            };
            quests.push(Arc::new(Quest {
                joinable: e.joinable && e.mode == Mode::Normal,
                map,
                number: e.number,
                episode: e.episode,
                mode: e.mode,
                category: e.category,
                name: e.name,
                summary: e.summary,
                description: e.description,
                stage: e.stage,
                bin,
                dat,
                available_if,
                enabled_if,
                download,
                bin_by_language,
            }));
        }
        let index = Self { quests };
        let downloads = index.download_categories();
        let too_many = downloads.len() > gc_quest::MENU_ENTRIES_MAX
            || downloads
                .iter()
                .any(|c| index.download_quests(c).len() > gc_quest::MENU_ENTRIES_MAX);
        if too_many {
            return Err(QuestError::Invalid {
                number: 0,
                why: format!(
                    "the download menu has more than {} categories or quests in one",
                    gc_quest::MENU_ENTRIES_MAX
                ),
            });
        }
        for ep in 1..=2 {
            for mode in [Mode::Normal, Mode::Battle, Mode::Challenge] {
                let cats = index.categories(mode, ep);
                if cats.len() > gc_quest::MENU_ENTRIES_MAX {
                    return Err(QuestError::Invalid {
                        number: 0,
                        why: format!(
                            "more than {} categories in one menu",
                            gc_quest::MENU_ENTRIES_MAX
                        ),
                    });
                }
                for c in &cats {
                    if index.in_category(mode, ep, c).len() > gc_quest::MENU_ENTRIES_MAX {
                        return Err(QuestError::Invalid {
                            number: 0,
                            why: format!(
                                "category {c:?} has more than {} quests",
                                gc_quest::MENU_ENTRIES_MAX
                            ),
                        });
                    }
                }
            }
        }
        Ok(index)
    }

    pub fn len(&self) -> usize {
        self.quests.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<Quest>> {
        self.quests.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.quests.is_empty()
    }

    /// Category names for a game's mode and episode, in file order.
    pub fn categories(&self, mode: Mode, episode: u8) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for q in self
            .quests
            .iter()
            .filter(|q| q.mode == mode && q.episode == episode)
        {
            if !out.contains(&q.category.as_str()) {
                out.push(&q.category);
            }
        }
        out
    }

    pub fn in_category(&self, mode: Mode, episode: u8, category: &str) -> Vec<&Arc<Quest>> {
        self.quests
            .iter()
            .filter(|q| q.mode == mode && q.episode == episode && q.category == category)
            .collect()
    }

    /// Download quest categories, both episodes together (newserv shows the download menu without an episode).
    pub fn download_categories(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for q in self.quests.iter().filter(|q| q.mode == Mode::Download) {
            if !out.contains(&q.category.as_str()) {
                out.push(&q.category);
            }
        }
        out
    }

    pub fn download_quests(&self, category: &str) -> Vec<&Arc<Quest>> {
        self.quests
            .iter()
            .filter(|q| q.mode == Mode::Download && q.category == category)
            .collect()
    }

    pub fn get(&self, number: u32) -> Option<&Arc<Quest>> {
        self.quests.iter().find(|q| q.number == number)
    }
}

/// newserv quest folders that hold GC Ep I&II online quests, in menu order, with their menu names and modes (newserv
/// `QuestCategories`, `system/config.example.json` @e37f12ab, MIT). Others (download, hidden, solo, Blue Burst
/// government) are not online quests a GC game can start.
const NEWSERV_FOLDERS: &[(&str, &str, Mode)] = &[
    ("government-console-ep1", "Hero in Red", Mode::Normal),
    (
        "government-console-ep2",
        "The Military's Hero",
        Mode::Normal,
    ),
    ("retrieval", "Retrieval", Mode::Normal),
    ("extermination", "Extermination", Mode::Normal),
    ("events", "Events", Mode::Normal),
    ("shops", "Shops", Mode::Normal),
    ("vr", "Virtual Reality", Mode::Normal),
    ("tower", "Control Tower", Mode::Normal),
    ("team", "Team", Mode::Normal),
    ("battle", "Battle", Mode::Battle),
    ("challenge-ep1", "Challenge", Mode::Challenge),
    ("challenge-ep2", "Challenge", Mode::Challenge),
    ("challenge-solo-ep1", "Solo Challenge", Mode::Challenge),
    ("challenge-solo-ep2", "Solo Challenge", Mode::Challenge),
    ("download", "Download", Mode::Download),
];

/// A download quest's files: each PRS file headed with its decompressed size and a random seed, V2-encrypted
/// (newserv `create_download_quest`, without its header rewrite: the files are sent in the language they are in).
fn download_files(bin: &[u8], dat: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let file = |data: &[u8], what: &str| -> Result<Vec<u8>, String> {
        let size = rappy_protocol::prs::decompress(data, DOWNLOAD_MAX)
            .map_err(|e| format!("{what} does not decompress: {e:?}"))?
            .len();
        let seed = getrandom::u32().map_err(|e| format!("no randomness: {e}"))?;
        Ok(gc_quest::pad_for_transfer(gc_quest::download_file(
            data,
            size as u32,
            seed,
        )))
    };
    Ok((file(bin, ".bin")?, file(dat, ".dat")?))
}

/// Largest decompressed download quest file; the compressed size is already capped by `gc_quest::FILE_MAX`.
const DOWNLOAD_MAX: usize = 16 << 20;

/// Largest decompressed quest script read for its header; real ones are well under this.
const SCRIPT_MAX: usize = 4 << 20;

#[derive(Debug, Default)]
pub struct ImportReport {
    pub imported: usize,
    /// One line per quest file left out, with the reason.
    pub skipped: Vec<String>,
}

/// Copy the GC English quests of a newserv-style `system/quests` folder into `<content_dir>/quests/<folder>/` and
/// write `quests.toml` for them. Names, descriptions and episodes come from the quest files themselves; challenge
/// stages from newserv's `DescriptionFlag`. An existing `quests.toml` is kept unless `replace`, and then moved to
/// `quests.toml.bak`. The result is loaded once to prove the server accepts it.
pub fn import(source: &Path, content_dir: &Path, replace: bool) -> Result<ImportReport, String> {
    let dest = content_dir.join("quests");
    let index_path = dest.join("quests.toml");
    if index_path.exists() && !replace {
        return Err(format!(
            "{} exists; pass --replace to move it to quests.toml.bak and write a new one",
            index_path.display()
        ));
    }
    let mut report = ImportReport::default();
    let mut entries: Vec<Entry> = Vec::new();
    let mut copies = Vec::new();
    for &(folder, category, mode) in NEWSERV_FOLDERS {
        let Ok(dir) = std::fs::read_dir(source.join(folder)) else {
            continue;
        };
        let mut names: Vec<String> = dir
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with("-gc-e.bin"))
            .collect();
        names.sort();
        for bin_name in names {
            let stem = bin_name.trim_end_matches("-gc-e.bin");
            let skip = |why: &str| format!("{folder}/{bin_name}: {why}");
            let Some(number) = stem.get(1..).and_then(|n| n.parse::<u32>().ok()) else {
                report.skipped.push(skip("no quest number in the name"));
                continue;
            };
            if entries.iter().any(|e| e.number == number) {
                report.skipped.push(skip("quest number already imported"));
                continue;
            }
            let Some(dat_name) = [format!("{stem}-gc-e.dat"), format!("{stem}-gc.dat")]
                .into_iter()
                .find(|d| source.join(folder).join(d).is_file())
            else {
                report.skipped.push(skip("no .dat file"));
                continue;
            };
            let bin = std::fs::read(source.join(folder).join(&bin_name))
                .map_err(|e| skip(&e.to_string()))?;
            let header = match read_header(&bin) {
                Ok(h) => h,
                Err(why) => {
                    report.skipped.push(skip(&why));
                    continue;
                }
            };
            // A folder named for an episode wins over the script scan.
            let episode = if folder.ends_with("ep2") {
                2
            } else if folder.ends_with("ep1") {
                1
            } else {
                header.episode
            };
            let json = std::fs::read_to_string(source.join(folder).join(format!("{stem}.json")))
                .unwrap_or_default();
            let stage = if mode == Mode::Challenge {
                json_field(&json, "DescriptionFlag").and_then(|v| v.parse().ok())
            } else {
                None
            };
            let condition = |key: &str| -> Result<Option<String>, String> {
                let Some(text) = json_field(&json, key) else {
                    return Ok(None);
                };
                let text = text.trim_matches('"').to_string();
                Condition::parse(&text)
                    .map(|_| Some(text))
                    .map_err(|why| format!("{key} {why}"))
            };
            let (available_if, enabled_if) =
                match (condition("AvailableIf"), condition("EnabledIf")) {
                    (Ok(a), Ok(e)) => (a, e),
                    (Err(why), _) | (_, Err(why)) => {
                        report.skipped.push(skip(&why));
                        continue;
                    }
                };
            if mode == Mode::Challenge && stage.is_none() {
                report
                    .skipped
                    .push(skip("challenge quest without a DescriptionFlag stage"));
                continue;
            }
            // Other languages of the same quest (newserv names them q###-gc-<letter>.bin).
            let languages: std::collections::BTreeMap<String, String> = LANGUAGES
                .iter()
                .filter(|&&l| l != 'e')
                .map(|l| (l.to_string(), format!("{stem}-gc-{l}.bin")))
                .filter(|(_, f)| source.join(folder).join(f).is_file())
                .collect();
            // A download quest is re-encoded at load, so both files must really be PRS.
            if mode == Mode::Download {
                let dat = std::fs::read(source.join(folder).join(&dat_name))
                    .map_err(|e| skip(&e.to_string()))?;
                if let Err(why) = download_files(&bin, &dat) {
                    report.skipped.push(skip(&why));
                    continue;
                }
            }
            for f in languages.values() {
                copies.push((folder, f.clone(), None));
            }
            copies.push((folder, bin_name.clone(), Some(dat_name.clone())));
            entries.push(Entry {
                number,
                episode,
                mode,
                category: category.into(),
                summary: header.summary.unwrap_or_else(|| header.name.clone()),
                description: header.description.unwrap_or_else(|| header.name.clone()),
                name: header.name,
                bin: format!("{folder}/{bin_name}"),
                dat: format!("{folder}/{dat_name}"),
                stage,
                languages: languages
                    .into_iter()
                    .map(|(l, f)| (l, format!("{folder}/{f}")))
                    .collect(),
                available_if,
                enabled_if,
                joinable: json_field(&json, "Joinable") == Some("true"),
            });
        }
    }
    if entries.is_empty() {
        return Err(format!(
            "no GC English quests (*-gc-e.bin with a .dat) in the newserv folders under {}",
            source.display()
        ));
    }
    let io = |what: &Path, e: std::io::Error| format!("{}: {e}", what.display());
    for (folder, bin, dat) in &copies {
        std::fs::create_dir_all(dest.join(folder)).map_err(|e| io(&dest.join(folder), e))?;
        for f in std::iter::once(bin).chain(dat) {
            std::fs::copy(source.join(folder).join(f), dest.join(folder).join(f))
                .map_err(|e| io(&source.join(folder).join(f), e))?;
        }
    }
    report.imported = entries.len();
    let text = toml::to_string(&IndexFile { quest: entries }).map_err(|e| e.to_string())?;
    if index_path.exists() {
        std::fs::rename(&index_path, dest.join("quests.toml.bak"))
            .map_err(|e| io(&index_path, e))?;
    }
    std::fs::write(
        &index_path,
        format!(
            "# Written by `rappy-server quest import {}`.\n{text}",
            source.display()
        ),
    )
    .map_err(|e| io(&index_path, e))?;
    QuestIndex::load(content_dir).map_err(|e| format!("the imported index does not load: {e}"))?;
    Ok(report)
}

fn quest_map(bin: &[u8], dat: &[u8], episode: u8) -> Result<RawMap, String> {
    let script = rappy_protocol::prs::decompress(bin, SCRIPT_MAX)
        .map_err(|e| format!("script does not decompress: {e:?}"))?;
    let word = |at: usize| {
        let b = script.get(at..at + 4)?;
        Some(u32::from_le_bytes(b.try_into().ok()?) as usize)
    };
    let (code, labels) = word(0).zip(word(4)).ok_or("script has no header")?;
    let code = script
        .get(code..labels.min(script.len()))
        .unwrap_or_default();
    RawMap::from_quest(dat, crate::map::quest_areas(code, episode))
}

struct Header {
    name: String,
    summary: Option<String>,
    description: Option<String>,
    episode: u8,
}

/// Name, descriptions and episode from a PRS-compressed GC quest script (newserv `PSOQuestHeaderV3`: code offset at
/// 0, label table offset at 4, name at 0x14 (0x20 bytes), short description at 0x34 (0x80), long at 0xB4 (0x120)).
fn read_header(bin: &[u8]) -> Result<Header, String> {
    let script = rappy_protocol::prs::decompress(bin, SCRIPT_MAX)
        .map_err(|e| format!("cannot decompress: {e:?}"))?;
    if script.len() < 0x1D4 {
        return Err("too short for a quest header".into());
    }
    let text = |at: usize, len: usize, max: usize| -> Option<String> {
        let raw = &script[at..at + len];
        let raw = &raw[..raw.iter().position(|&b| b == 0).unwrap_or(len)];
        // Drop the language marker; the server adds its own where the client needs one.
        let raw = raw
            .strip_prefix(b"\tE")
            .or_else(|| raw.strip_prefix(b"\tJ"))
            .unwrap_or(raw);
        let mut s: String = raw
            .iter()
            .map(|&b| match b {
                b' '..=b'~' | b'\n' | b'\t' => char::from(b),
                _ => '?',
            })
            .collect();
        s.truncate(max);
        let s = s.trim_end().to_string();
        (!s.trim().is_empty()).then_some(s)
    };
    let name = text(0x14, 0x20, gc_quest::NAME_MAX).ok_or("no name in the header")?;
    let summary = text(0x34, 0x80, gc_quest::SUMMARY_MAX);
    let description = text(0xB4, 0x120, gc_quest::INFO_MAX - 2);
    // set_episode (opcode F8BC, u32 argument) in the code; newserv reads it the same way. Without one: Episode I.
    let u32_at = |at: usize| {
        u32::from_le_bytes([script[at], script[at + 1], script[at + 2], script[at + 3]])
    };
    let (code, labels) = (u32_at(0) as usize, u32_at(4) as usize);
    let code = script
        .get(code..labels.min(script.len()))
        .unwrap_or_default();
    let episode = code
        .windows(6)
        .find_map(|w| match w {
            [0xF8, 0xBC, 0, 0, 0, 0] => Some(1),
            [0xF8, 0xBC, 1, 0, 0, 0] => Some(2),
            _ => None,
        })
        .unwrap_or(1);
    Ok(Header {
        name,
        summary,
        description,
        episode,
    })
}

/// The raw value of `"key": value` in newserv's quest JSON (a number, or a string with its quotes), from the first
/// line that is not a `//` comment. The files have comments and one setting per line, so no JSON parser.
fn json_field<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let quoted = format!("\"{key}\"");
    json.lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .find_map(|l| l.trim().strip_prefix(quoted.as_str()))
        .and_then(|rest| rest.trim_start().strip_prefix(':'))
        .map(|v| v.trim().trim_end_matches(',').trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, index: &str) {
        let q = dir.join("quests");
        std::fs::create_dir_all(&q).unwrap();
        std::fs::write(q.join("quests.toml"), index).unwrap();
        std::fs::write(q.join("a.bin"), vec![1u8; 0x400]).unwrap();
        std::fs::write(q.join("a.dat"), vec![2u8; 10]).unwrap();
    }

    const ONE: &str = "[[quest]]\nnumber = 58\nepisode = 1\ncategory = \"Retrieval\"\nname = \"Test\"\n\
                       summary = \"Short\"\ndescription = \"Long text\"\nbin = \"a.bin\"\ndat = \"a.dat\"\n";

    /// PRS made only of literals (8 per control byte), then the stop opcode. `data.len()` must be a multiple of 8.
    fn literal_prs(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for chunk in data.chunks(8) {
            out.push(0xFF);
            out.extend_from_slice(chunk);
        }
        out.extend_from_slice(&[0x02, 0, 0]);
        out
    }

    fn script(name: &[u8], summary: &[u8], code: &[u8]) -> Vec<u8> {
        let mut s = vec![0u8; 0x200];
        s[0..4].copy_from_slice(&0x1D4u32.to_le_bytes());
        s[4..8].copy_from_slice(&0x1E0u32.to_le_bytes());
        s[0x14..0x14 + name.len()].copy_from_slice(name);
        s[0x34..0x34 + summary.len()].copy_from_slice(summary);
        s[0x1D4..0x1D4 + code.len()].copy_from_slice(code);
        literal_prs(&s)
    }

    #[test]
    fn imports_a_newserv_quest_folder() {
        let src = tempfile::tempdir().unwrap();
        let put = |rel: &str, data: &[u8]| {
            let p = src.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, data).unwrap();
        };
        put(
            "retrieval/q059-gc-e.bin",
            &script(
                b"\tELost TEST",
                b"\tEFind it.\xE9",
                &[0xF8, 0xBC, 1, 0, 0, 0],
            ),
        );
        put("retrieval/q059-gc.dat", b"dat");
        put("retrieval/q059-gc-j.bin", b"the Japanese script");
        put("retrieval/q060-gc-e.bin", &script(b"No dat", b"", &[]));
        put(
            "challenge-ep1/c88101-gc-e.bin",
            &script(b"Stage 1", b"", &[]),
        );
        put("challenge-ep1/c88101-gc.dat", b"dat");
        put(
            "challenge-ep1/c88101.json",
            b"{\n  // stage\n  \"DescriptionFlag\": 51,\n  // \"EnabledIf\": \"F_0001\",\n  \"EnabledIf\": \"CC_Ep1_1\"\n}",
        );
        put(
            "retrieval/q059.json",
            b"{\n  \"AvailableIf\": \"!V_V1Present\",\n  \"Joinable\": true,\n}",
        );
        put(
            "challenge-ep1/c88102-gc-e.bin",
            &script(b"No stage", b"", &[]),
        );
        put("challenge-ep1/c88102-gc.dat", b"dat");
        put("download/q900-gc-e.bin", &script(b"Download", b"", &[]));
        put("download/q900-gc.dat", b"not PRS"); // skipped: a download quest is re-encoded
        put("download/q901-gc-e.bin", &script(b"Take home", b"", &[]));
        put("download/q901-gc.dat", &literal_prs(&[7; 8]));

        let content = tempfile::tempdir().unwrap();
        let report = import(src.path(), content.path(), false).unwrap();
        assert_eq!(report.imported, 3, "{:?}", report.skipped);
        assert_eq!(
            report.skipped.len(),
            3,
            "no .dat, no stage, bad download .dat: {:?}",
            report.skipped
        );

        let idx = QuestIndex::load(content.path()).unwrap();
        let q = idx.get(59).unwrap();
        assert_eq!(
            (q.name.as_str(), q.summary.as_str(), q.description.as_str()),
            ("Lost TEST", "Find it.?", "Lost TEST")
        );
        assert_eq!(
            (q.episode, q.mode, q.category.as_str()),
            (2, Mode::Normal, "Retrieval"),
            "set_episode 1 = Ep II"
        );
        let d = idx.get(901).unwrap();
        assert!(d.mode == Mode::Download && d.download.is_some() && idx.get(900).is_none());
        assert_eq!(idx.download_categories(), ["Download"]);
        let c = idx.get(88101).unwrap();
        assert_eq!((c.episode, c.mode, c.stage), (1, Mode::Challenge, Some(51)));
        assert!(
            c.enabled_if.is_some() && c.available_if.is_none(),
            "commented-out line ignored"
        );
        let q59 = idx.get(59).unwrap();
        assert!(q59.available_if.is_some());
        assert_eq!(
            q59.bin_for(0),
            b"the Japanese script",
            "other languages come along"
        );
        assert_eq!(q59.bin_for(2), q59.bin_for(1), "no German: English");
        assert!(
            content
                .path()
                .join("quests/retrieval/q059-gc-j.bin")
                .is_file()
        );
        assert!(
            content
                .path()
                .join("quests/retrieval/q059-gc.dat")
                .is_file()
        );

        assert!(
            import(src.path(), content.path(), false).is_err(),
            "keeps an existing index"
        );
        import(src.path(), content.path(), true).unwrap();
        assert!(content.path().join("quests/quests.toml.bak").is_file());
        assert!(import(&src.path().join("missing"), content.path(), true).is_err());
    }

    #[test]
    fn loads_validates_and_groups() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            QuestIndex::load(dir.path()).unwrap().is_empty(),
            "no index = no quests"
        );
        write(dir.path(), ONE);
        let idx = QuestIndex::load(dir.path()).unwrap();
        assert_eq!(idx.categories(Mode::Normal, 1), ["Retrieval"]);
        assert!(
            idx.categories(Mode::Normal, 2).is_empty()
                && idx.categories(Mode::Battle, 1).is_empty()
        );
        let q = idx.get(58).unwrap();
        assert_eq!(
            (q.bin.len(), q.dat.len()),
            (0x401, 10),
            "a 0x400-byte file is padded"
        );
        assert_eq!(
            (q.bin_name(), q.dat_name()),
            ("quest58.bin".into(), "quest58.dat".into())
        );

        for bad in [
            ONE.replace("a.bin", "../a.bin"),
            ONE.replace("a.bin", "missing.bin"),
            ONE.replace("episode = 1", "episode = 3"),
            ONE.replace("Test", "Tést"),
            format!("{ONE}{ONE}"),
            ONE.replace("number", "numbr"),
            ONE.replace("episode = 1", "episode = 1\nstage = 53"), // stage on a normal quest
            ONE.replace(
                "episode = 1",
                "episode = 1\nmode = \"challenge\"\nstage = 61",
            ), // Ep II stage in Ep I
            ONE.replace("episode = 1", "episode = 1\navailable_if = \"F_0169\""), // quest flags: BB only
            format!("{ONE}[quest.languages]\nx = \"a.bin\"\n"), // no such language
            format!("{ONE}[quest.languages]\nj = \"missing.bin\"\n"),
            ONE.replace(
                "episode = 1",
                "episode = 1\nenabled_if = \"V_NumPlayers ==\"",
            ),
        ] {
            write(dir.path(), &bad);
            assert!(QuestIndex::load(dir.path()).is_err(), "{bad}");
        }
    }
}
