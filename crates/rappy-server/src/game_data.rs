//! Operator-supplied GameCube game data for map and item tracking (TD-35): map files and tables, imported from a
//! newserv-style `system` folder into `<content_dir>` (gitignored; operator-supplied, never part of this repository).
//! `maps/gc-v3/` holds the set tables and enemy/object files; `tables/` the item, drop, rare, level and mag tables
//! and item names (newserv's JSON, which allows `//` comment lines).

use std::collections::HashMap;
use std::path::Path;

/// newserv `system/tables` files used for GC (item parameters, drop and rare tables, levels, mags, names).
const TABLES: &[&str] = &[
    "item-parameter-table-gc-v3.json",
    "common-table-v3-v4.json",
    "rare-table-v3.json",
    "level-table-v3.json",
    "mag-metadata-table-v3.json",
    "names-v3.json",
];

#[derive(Debug, Default)]
pub struct ImportReport {
    pub map_files: usize,
    pub tables: usize,
}

/// Copy the GC maps and tables of a newserv `system` folder into `content_dir` (existing copies are replaced).
pub fn import(source: &Path, content_dir: &Path) -> Result<ImportReport, String> {
    let io = |what: &Path, e: std::io::Error| format!("{}: {e}", what.display());
    let maps_from = source.join("maps").join("gc-v3");
    let maps_to = content_dir.join("maps").join("gc-v3");
    let tables_to = content_dir.join("tables");
    let entries = std::fs::read_dir(&maps_from).map_err(|e| io(&maps_from, e))?;
    std::fs::create_dir_all(&maps_to).map_err(|e| io(&maps_to, e))?;
    std::fs::create_dir_all(&tables_to).map_err(|e| io(&tables_to, e))?;
    let mut report = ImportReport::default();
    for entry in entries {
        let entry = entry.map_err(|e| io(&maps_from, e))?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if entry.path().is_file()
            && (name_str.ends_with(".dat")
                || name_str.ends_with(".rel")
                || name_str.ends_with(".evt"))
        {
            std::fs::copy(entry.path(), maps_to.join(&name)).map_err(|e| io(&entry.path(), e))?;
            report.map_files += 1;
        }
    }
    for table in TABLES {
        let from = source.join("tables").join(table);
        std::fs::copy(&from, tables_to.join(table)).map_err(|e| io(&from, e))?;
        report.tables += 1;
    }
    if report.map_files == 0 {
        return Err(format!("no GameCube map files in {}", maps_from.display()));
    }
    Ok(report)
}

/// newserv's JSON with `//` comment lines, trailing commas and `0x` numbers (which it also accepts) made strict.
pub fn parse_json(text: &str) -> Result<serde_json::Value, String> {
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect();
    let joined = lines.join("\n");
    // Trailing commas: a comma followed only by whitespace before } or ].
    let mut strict = String::with_capacity(joined.len());
    let chars: Vec<char> = joined.chars().collect();
    let mut in_string = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' && (i == 0 || chars[i - 1] != '\\') {
            in_string = !in_string;
        }
        if c == ',' && !in_string {
            let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
            if matches!(next, Some('}' | ']')) {
                i += 1;
                continue;
            }
        }
        if c == '0' && !in_string && chars.get(i + 1) == Some(&'x') {
            let digits: String = chars[i + 2..]
                .iter()
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            let n = u64::from_str_radix(&digits, 16).map_err(|e| format!("0x{digits}: {e}"))?;
            strict.push_str(&n.to_string());
            i += 2 + digits.len();
            continue;
        }
        strict.push(c);
        i += 1;
    }
    serde_json::from_str(&strict).map_err(|e| e.to_string())
}

/// What to call items: names by their first three bytes (newserv `names-v3.json`: "000100": "Saber"), and the class
/// of each weapon (`WeaponKind` in the item parameter table), which its bytes do not tell for rares.
#[derive(Debug, Default)]
pub struct ItemNames {
    names: HashMap<[u8; 3], String>,
    weapons: HashMap<[u8; 3], u8>,
}

/// Weapon classes by `WeaponKind`.
const WEAPON_CLASSES: [&str; 19] = [
    "Knuckle",
    "Saber",
    "Sword",
    "Dagger",
    "Partisan",
    "Slicer",
    "Handgun",
    "Rifle",
    "Mechgun",
    "Shot",
    "Cane",
    "Rod",
    "Wand",
    "Claw",
    "Double saber",
    "Twin sword",
    "Katana",
    "Launcher",
    "Card",
];

/// Techniques by number (byte 4 of a technique disk; newserv `tech_id_to_name`).
pub const TECHNIQUES: [&str; 19] = [
    "Foie", "Gifoie", "Rafoie", "Barta", "Gibarta", "Rabarta", "Zonde", "Gizonde", "Razonde",
    "Grants", "Deband", "Jellen", "Zalure", "Shifta", "Ryuker", "Resta", "Anti", "Reverser",
    "Megid",
];

/// `"000100"` as three bytes.
pub(crate) fn item_code(code: &str) -> Option<[u8; 3]> {
    let [0, a, b, c] = u32::from_str_radix(code, 16).ok()?.to_be_bytes() else {
        return None;
    };
    (code.len() == 6).then_some([a, b, c])
}

/// 40 hex digits as an item.
pub(crate) fn hex_item(text: &str) -> Option<crate::items::Item> {
    if text.len() != 40 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut item = [0; 0x14];
    for (i, b) in item.iter_mut().enumerate() {
        *b = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(item)
}

/// A JSON object from `<content_dir>/tables/`; None if it has not been imported.
pub(crate) fn table(content_dir: &Path, file: &str) -> Result<Option<serde_json::Value>, String> {
    let path = content_dir.join("tables").join(file);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let json = parse_json(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if !json.is_object() {
        return Err(format!("{}: not a JSON object", path.display()));
    }
    Ok(Some(json))
}

impl ItemNames {
    /// From the imported tables; empty without them.
    pub fn load(content_dir: &Path) -> Result<Self, String> {
        let mut out = Self::default();
        if let Some(json) = table(content_dir, "names-v3.json")? {
            let map = json.as_object().into_iter().flatten();
            out.names = map
                .filter_map(|(code, name)| Some((item_code(code)?, name.as_str()?.to_string())))
                .collect();
        }
        if let Some(json) = table(content_dir, "item-parameter-table-gc-v3.json")? {
            let items = json["Items"].as_object().into_iter().flatten();
            out.weapons = items
                .filter_map(|(code, item)| {
                    let class = u8::try_from(item.get("WeaponKind")?.as_u64()?).ok()?;
                    Some((item_code(code)?, class))
                })
                .collect();
        }
        Ok(out)
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// (icon, type) of an item for the console: the icon is one of sword, gun, cane, armor, shield, unit, mag, disk,
    /// tool and meseta.
    pub fn kind(&self, item: &[u8; 0x14]) -> (&'static str, &'static str) {
        match (item[0], item[1]) {
            (0, group) => {
                let known = self.weapons.get(&[0, item[1], item[2]]).copied();
                // Ordinary weapons are grouped by class, starting with sabers.
                let class = known.unwrap_or(if group <= 12 { group } else { u8::MAX });
                let icon = match class {
                    6..=9 | 17 => "gun",
                    10..=12 | 18 => "cane",
                    _ => "sword",
                };
                let label = WEAPON_CLASSES.get(usize::from(class));
                (icon, label.copied().unwrap_or("Weapon"))
            }
            (1, 1) => ("armor", "Armor"),
            (1, 2) => ("shield", "Shield"),
            (1, _) => ("unit", "Unit"),
            (2, _) => ("mag", "Mag"),
            (3, 2) => ("disk", "Technique disk"),
            (4, _) => ("meseta", "Meseta"),
            _ => ("tool", "Tool"),
        }
    }

    /// Named items that can be made from their name alone, sorted by code. S-rank weapons cannot: they carry a name of
    /// their own (newserv `is_s_rank_weapon`).
    pub(crate) fn makeable(&self) -> Vec<([u8; 3], &str)> {
        let mut out: Vec<_> = self
            .names
            .iter()
            .filter(|(code, name)| {
                !name.starts_with(['?', '<']) && !matches!(code, [0, 0x70..=0x88 | 0xA5..=0xA9, _])
            })
            .map(|(code, name)| (*code, name.as_str()))
            .collect();
        out.sort_unstable();
        out
    }

    /// Every named item by type, each name once, for the public item list: (icon, type, names).
    pub fn by_kind(&self) -> Vec<(&'static str, &'static str, Vec<&str>)> {
        let mut out: Vec<(&str, &str, Vec<&str>)> = Vec::new();
        let mut items: Vec<_> = self.names.iter().collect();
        items.sort();
        for (code, name) in items {
            // "????" and "<TECH-DISK>" stand for items without a name.
            if name.starts_with(['?', '<']) {
                continue;
            }
            let mut item = [0; 0x14];
            item[..3].copy_from_slice(code);
            let (icon, kind) = self.kind(&item);
            let at = match out.iter().position(|(_, k, _)| *k == kind) {
                Some(i) => i,
                None => {
                    out.push((icon, kind, Vec::new()));
                    out.len() - 1
                }
            };
            if !out[at].2.contains(&name.as_str()) {
                out[at].2.push(name);
            }
        }
        out
    }

    /// The name of an item, from its first three bytes; Meseta by its type.
    pub fn name(&self, item: &[u8; 0x14]) -> Option<&str> {
        if item[0] == 4 {
            return Some("Meseta");
        }
        let code = match *item {
            // The third byte of these is their level.
            [3, 2, _, _, technique, ..] => {
                return TECHNIQUES.get(usize::from(technique)).copied();
            }
            [2, kind, ..] => [2, kind, 0],
            [a, b, c, ..] => [a, b, c],
        };
        self.names.get(&code).map(String::as_str)
    }

    #[cfg(test)]
    pub(crate) fn for_tests(names: &[([u8; 3], &str)]) -> Self {
        Self {
            names: names.iter().map(|&(c, n)| (c, n.into())).collect(),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_kinds() {
        let mut names = ItemNames::default();
        names.weapons.insert([0, 0x20, 1], 17);
        let kind = |a, b, c| {
            let mut i = [0; 0x14];
            (i[0], i[1], i[2]) = (a, b, c);
            names.kind(&i)
        };
        assert_eq!(kind(0, 0x20, 1), ("gun", "Launcher"));
        assert_eq!(kind(0, 6, 0), ("gun", "Handgun"));
        assert_eq!(kind(0, 0x33, 0), ("sword", "Weapon"), "unknown rare");
        assert_eq!(kind(1, 2, 0), ("shield", "Shield"));
        assert_eq!(kind(3, 2, 0).0, "disk");
    }

    #[test]
    fn mags_and_disks_have_names_at_any_level() {
        let names = ItemNames::for_tests(&[([2, 1, 0], "Varuna"), ([3, 2, 0], "<TECH-DISK>")]);
        let name = |start: &[u8]| {
            let mut i = [0; 0x14];
            i[..start.len()].copy_from_slice(start);
            names.name(&i).map(str::to_string)
        };
        assert_eq!(name(&[2, 1, 38]).as_deref(), Some("Varuna"));
        assert_eq!(name(&[3, 2, 14, 0, 15]).as_deref(), Some("Resta"));
        assert_eq!(name(&[3, 2, 14, 0, 19]), None);
    }

    #[test]
    fn newserv_json_and_names() {
        let v = parse_json(
            "{\n  // a comment\n  \"a\": [1, 2,],\n  \"b\": \"x, }\",\n  \"c\": -0x1F\n}\n",
        )
        .unwrap();
        assert_eq!((&v["a"][1], &v["c"]), (&2.into(), &(-31).into()));
        assert_eq!(v["b"], "x, }", "commas inside strings are kept");

        let dir = tempfile::tempdir().unwrap();
        assert!(
            ItemNames::load(dir.path()).unwrap().is_empty(),
            "not imported yet"
        );
        std::fs::create_dir_all(dir.path().join("tables")).unwrap();
        std::fs::write(
            dir.path().join("tables/names-v3.json"),
            "{\n  // reference\n  \"000100\": \"Saber\",\n  \"030000\": \"Monomate\",\n}\n",
        )
        .unwrap();
        let names = ItemNames::load(dir.path()).unwrap();
        let mut saber = [0u8; 0x14];
        (saber[1], saber[2]) = (1, 0);
        assert_eq!(names.name(&saber), Some("Saber"));
        let mut mate = [0u8; 0x14];
        mate[0] = 3;
        assert_eq!(names.name(&mate), Some("Monomate"));
        let mut meseta = [0u8; 0x14];
        meseta[0] = 4;
        assert_eq!(names.name(&meseta), Some("Meseta"));
    }
}
