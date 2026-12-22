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

/// newserv's JSON with `//` comment lines (and trailing commas, which it also accepts) made strict.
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
        strict.push(c);
        i += 1;
    }
    serde_json::from_str(&strict).map_err(|e| e.to_string())
}

/// Item names by their first three bytes (newserv `names-v3.json`: "000100": "Saber").
#[derive(Debug, Default)]
pub struct ItemNames(HashMap<[u8; 3], String>);

impl ItemNames {
    /// From `<content_dir>/tables/names-v3.json`; empty if it has not been imported.
    pub fn load(content_dir: &Path) -> Result<Self, String> {
        let path = content_dir.join("tables").join("names-v3.json");
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let json = parse_json(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let map = json
            .as_object()
            .ok_or_else(|| format!("{}: not a JSON object", path.display()))?;
        let mut names = HashMap::with_capacity(map.len());
        for (code, name) in map {
            let (Some(name), Ok(n)) = (name.as_str(), u32::from_str_radix(code, 16)) else {
                continue;
            };
            if code.len() == 6 {
                let [_, a, b, c] = n.to_be_bytes();
                names.insert([a, b, c], name.to_string());
            }
        }
        Ok(Self(names))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The name of an item, from its first three bytes; Meseta by its type.
    pub fn name(&self, item: &[u8; 0x14]) -> Option<&str> {
        if item[0] == 4 {
            return Some("Meseta");
        }
        self.0.get(&[item[0], item[1], item[2]]).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newserv_json_and_names() {
        let v =
            parse_json("{\n  // a comment\n  \"a\": [1, 2,],\n  \"b\": \"x, }\",\n}\n").unwrap();
        assert_eq!(v["a"][1], 2);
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
