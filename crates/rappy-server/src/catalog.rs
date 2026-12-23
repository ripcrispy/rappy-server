//! What an operator can give a player: every item that can be made, with the choices that fit it (grind, attributes,
//! slots, mag stats), checked against the imported item tables. The picker on the console's Items page and the `give`
//! command use it.
//!
//! The item layout is described in newserv `ItemData.hh`; the names of specials and techniques, the equip flags and the
//! limits come from `ItemNameIndex.cc`, `StaticGameData.cc` and `ItemParameterTable.hh` (@e37f12ab, MIT, see
//! `LICENSES/newserv-MIT.txt`).

use crate::config::ItemSet;
use crate::game_data::{ItemNames, TECHNIQUES, hex_item, item_code, table};
use crate::growth::{Character, MAG_COLORS, class_flags};
use crate::items::{Item, check_count, create, max_count};
use crate::loot::Params;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// Weapon specials by number (byte 4); 0 is none.
pub const SPECIALS: [&str; 41] = [
    "None", "Draw", "Drain", "Fill", "Gush", "Heart", "Mind", "Soul", "Geist", "Master's",
    "Lord's", "King's", "Charge", "Spirit", "Berserk", "Ice", "Frost", "Freeze", "Blizzard",
    "Bind", "Hold", "Seize", "Arrest", "Heat", "Fire", "Flame", "Burning", "Shock", "Thunder",
    "Storm", "Tempest", "Dim", "Shadow", "Dark", "Hell", "Panic", "Riot", "Havoc", "Chaos",
    "Devil's", "Demon's",
];
const DISK: [u8; 3] = [3, 2, 0];
const MESETA: [u8; 3] = [4, 0, 0];
/// The game deletes the oldest items when a floor holds more (newserv `FloorItemManager::evict`).
pub const FLOOR_MAX: usize = 48;

/// One item for the picker, with the limits of its choices (0 or absent = the choice does not apply).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Entry {
    pub code: String,
    pub name: String,
    pub icon: &'static str,
    pub kind: &'static str,
    pub rare: bool,
    /// What tells it from others: stats and requirements.
    pub info: String,
    pub technique: Option<u8>,
    /// Technique disks: the highest level any class can learn.
    pub levels: u8,
    pub grind: u8,
    /// How many attributes fit.
    pub attributes: u8,
    pub special: bool,
    pub slots: u8,
    pub dfp: u16,
    pub evp: u16,
    /// Most in one stack.
    pub count: u32,
    /// Equip flags (newserv `Weapon::usability_flags`).
    #[serde(skip)]
    flags: u16,
    /// Lowest level to equip it, from 0 as stored.
    #[serde(skip)]
    level: u32,
}

/// An item and the choices made for it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Spec {
    pub code: String,
    pub technique: Option<u8>,
    /// Technique disks, from 1.
    pub level: u8,
    pub grind: u8,
    pub special: u8,
    /// Native, A.Beast, Machine, Dark, Hit in percent.
    pub attributes: [u8; 5],
    pub slots: u8,
    pub dfp: u16,
    pub evp: u16,
    /// DEF, POW, DEX, MIND in whole levels.
    pub mag: [u16; 4],
    pub synchro: u8,
    pub iq: u8,
    pub color: u8,
    pub count: u32,
}

#[derive(Debug, Default)]
pub struct Catalog {
    /// Sorted by name, the plain kinds of a name before its variants.
    pub entries: Vec<Entry>,
    params: Params,
    /// Highest level from 0 per technique and class name; 255 = cannot learn it.
    tech_levels: HashMap<String, HashMap<String, u8>>,
}

fn code_text(code: [u8; 3]) -> String {
    code.iter().map(|b| format!("{b:02X}")).collect()
}

impl Catalog {
    /// From the imported tables; empty without them.
    pub fn load(content_dir: &Path, names: &ItemNames) -> Result<Self, String> {
        match table(content_dir, "item-parameter-table-gc-v3.json")? {
            Some(json) if !names.is_empty() => Self::from_json(&json, names)
                .ok_or_else(|| "item-parameter-table-gc-v3.json is incomplete".into()),
            _ => Ok(Self::default()),
        }
    }

    fn from_json(json: &Value, names: &ItemNames) -> Option<Self> {
        let mut out = Self {
            params: Params::from_json(json)?,
            tech_levels: serde_json::from_value(json.get("MaxTechLevels")?.clone()).ok()?,
            entries: Vec::new(),
        };
        let items = json.get("Items")?.as_object()?;
        let numbers: HashMap<[u8; 3], &Value> = items
            .iter()
            .filter_map(|(code, v)| Some((item_code(code)?, v)))
            .collect();
        for (code, name) in names.makeable() {
            if let Some(e) = out.entry(code, name, numbers.get(&code).copied(), names) {
                out.entries.push(e);
            }
        }
        for (n, name) in (0u8..).zip(TECHNIQUES) {
            let best =
                |levels: &HashMap<String, u8>| levels.values().filter(|&&l| l < 30).max().copied();
            out.entries.push(Entry {
                code: code_text(DISK),
                name: name.into(),
                icon: "disk",
                kind: "Technique disk",
                technique: Some(n),
                levels: out.tech_levels.get(name).and_then(best).unwrap_or(0) + 1,
                count: 1,
                ..Entry::default()
            });
        }
        out.entries.push(Entry {
            code: code_text(MESETA),
            name: "Meseta".into(),
            icon: "meseta",
            kind: "Meseta",
            count: max_count(MESETA),
            ..Entry::default()
        });
        // The sort is stable, so items of one name stay in the order of their codes.
        out.entries.sort_by_key(|e| e.name.to_lowercase());
        // Tell apart what would otherwise look the same.
        let mut seen: HashMap<(String, String), u32> = HashMap::new();
        for e in &mut out.entries {
            let n = seen
                .entry((e.name.to_lowercase(), e.info.clone()))
                .or_default();
            *n += 1;
            if *n > 1 {
                let sep = if e.info.is_empty() { "" } else { " · " };
                e.info = format!("{}{sep}variant {n}", e.info);
            }
        }
        Some(out)
    }

    fn entry(
        &self,
        code: [u8; 3],
        name: &str,
        item: Option<&Value>,
        names: &ItemNames,
    ) -> Option<Entry> {
        let number = |field: &str| item.and_then(|i| i.get(field)?.as_u64()).unwrap_or(0);
        // Mags have a table of their own; anything else the game's table does not have cannot exist.
        if item.is_none() && code[0] != 2 {
            return None;
        }
        let mut raw = [0; 0x14];
        raw[..3].copy_from_slice(&code);
        let (icon, kind) = names.kind(&raw);
        let mut e = Entry {
            code: code_text(code),
            name: name.into(),
            icon,
            kind,
            rare: self.params.is_rare(&raw),
            count: max_count(code),
            flags: number("UsabilityFlags") as u16,
            level: number("RequiredLevel") as u32,
            ..Entry::default()
        };
        let mut info = Vec::new();
        let mut fact = |n: u64, text: String| {
            if n > 0 {
                info.push(text);
            }
        };
        match code {
            [0, ..] => {
                e.grind = number("MaxGrind") as u8;
                // Weapons that count kills keep the number where the third attribute would be.
                e.attributes = if self.params.unsealable.contains(&code) {
                    2
                } else {
                    3
                };
                e.special = !e.rare;
                let (low, high) = (number("ATPMin"), number("ATPMax"));
                fact(high, format!("{low}–{high} ATP"));
                for stat in ["ATP", "ATA", "MST"] {
                    let need = number(&format!("{stat}Required"));
                    fact(need, format!("needs {need} {stat}"));
                }
            }
            [1, 1 | 2, _] => {
                e.slots = if code[1] == 1 { 4 } else { 0 };
                (e.dfp, e.evp) = self.params.armor.get(&code).copied().unwrap_or((0, 0));
                for stat in ["DFP", "EVP"] {
                    fact(number(stat), format!("{} {stat}", number(stat)));
                }
                fact(1, format!("level {}", e.level + 1));
            }
            _ => {}
        }
        e.info = info.join(" · ");
        Some(e)
    }

    fn find(&self, code: &str, technique: Option<u8>) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|e| e.code == code && e.technique == technique)
    }

    /// The item for these choices, or what is wrong with them.
    pub fn make(&self, s: &Spec) -> Result<Item, String> {
        let e = self.find(&s.code, s.technique).ok_or("choose an item")?;
        let limit = |what: &str, value: u32, max: u32| {
            if value > max {
                return Err(format!("{what} goes up to {max}"));
            }
            Ok(())
        };
        let code = item_code(&e.code).ok_or("choose an item")?;
        let mut item = create(code, s.count)?;
        match code {
            [0, ..] => {
                limit("grind", s.grind.into(), e.grind.into())?;
                limit(
                    "the special",
                    s.special.into(),
                    if e.special {
                        SPECIALS.len() as u32 - 1
                    } else {
                        0
                    },
                )?;
                (item[3], item[4]) = (s.grind, s.special);
                let chosen = (1u8..)
                    .zip(s.attributes)
                    .filter(|&(_, percent)| percent > 0);
                if chosen.clone().count() > usize::from(e.attributes) {
                    return Err(format!("this weapon can have {} attributes", e.attributes));
                }
                for (slot, (kind, percent)) in chosen.enumerate() {
                    limit("an attribute", percent.into(), 100)?;
                    (item[6 + slot * 2], item[7 + slot * 2]) = (kind, percent);
                }
                self.finish(&mut item);
            }
            [1, ..] => {
                limit("slots", s.slots.into(), e.slots.into())?;
                limit("bonus DFP", s.dfp.into(), e.dfp.into())?;
                limit("bonus EVP", s.evp.into(), e.evp.into())?;
                item[5] = s.slots;
                item[6..8].copy_from_slice(&s.dfp.to_le_bytes());
                item[8..10].copy_from_slice(&s.evp.to_le_bytes());
            }
            [2, ..] => {
                let level: u32 = s.mag.iter().map(|&n| u32::from(n)).sum();
                if !(5..=200).contains(&level) {
                    return Err("a mag's stats add up to its level, 5 to 200".into());
                }
                limit("synchro", s.synchro.into(), 120)?;
                limit("IQ", s.iq.into(), 200)?;
                limit("the color", s.color.into(), MAG_COLORS.len() as u32 - 1)?;
                item[2] = level as u8;
                for (i, stat) in s.mag.iter().enumerate() {
                    item[4 + i * 2..6 + i * 2].copy_from_slice(&(stat * 100).to_le_bytes());
                }
                (item[16], item[18], item[19]) = (s.color, s.iq, s.synchro);
            }
            DISK => {
                if !(1..=e.levels).contains(&s.level) {
                    return Err(format!("this technique has levels 1 to {}", e.levels));
                }
                (item[2], item[4]) = (s.level - 1, s.technique.unwrap_or(0));
            }
            _ => {}
        }
        Ok(item)
    }

    /// Weapons that count kills start at 0 (the high bit is always set).
    fn finish(&self, item: &mut Item) {
        if self
            .params
            .unsealable
            .contains(&[item[0], item[1], item[2]])
        {
            (item[10], item[11]) = (0x80, 0);
        }
    }

    /// Why this character cannot use the item, for the picker.
    pub fn warnings(&self, item: &Item, c: &Character, class: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let [3, 2, level, _, technique, ..] = *item {
            let name = TECHNIQUES
                .get(usize::from(technique))
                .copied()
                .unwrap_or("");
            match self.tech_levels.get(name).and_then(|t| t.get(class)) {
                Some(&max) if max == u8::MAX => out.push(format!("{class} cannot learn {name}")),
                Some(&max) if max < level => {
                    out.push(format!(
                        "{class} learns {name} only up to level {}",
                        u16::from(max) + 1
                    ));
                }
                _ => {}
            }
            return out;
        }
        let code = code_text([item[0], item[1], item[2]]);
        if let Some(e) = self.find(&code, None) {
            let have = class_flags(c.class);
            if e.flags != 0 && e.flags & have != have {
                out.push(format!("{class} cannot equip this"));
            }
            if c.level < e.level {
                out.push(format!(
                    "needs level {}; they are level {}",
                    e.level + 1,
                    c.level + 1
                ));
            }
        }
        out
    }

    /// Items described in text: the name of a set, or one item as `Saber`, `Monomate x5`, `Meseta x500` or its 20 bytes
    /// in hex, as the console shows them. If several items share a name, the first one is meant.
    pub fn parse(
        &self,
        names: &ItemNames,
        sets: &[ItemSet],
        text: &str,
    ) -> Result<Vec<Item>, String> {
        match sets.iter().find(|s| s.name.eq_ignore_ascii_case(text)) {
            Some(set) => self.parse_set(names, set),
            None => Ok(vec![self.parse_one(names, text)?]),
        }
    }

    pub fn parse_set(&self, names: &ItemNames, set: &ItemSet) -> Result<Vec<Item>, String> {
        if set.items.len() > FLOOR_MAX {
            return Err(format!("a set can have {FLOOR_MAX} items"));
        }
        set.items
            .iter()
            .map(|i| self.parse_one(names, i).map_err(|e| format!("{i}: {e}")))
            .collect()
    }

    fn parse_one(&self, names: &ItemNames, text: &str) -> Result<Item, String> {
        if let Some(item) = hex_item(text) {
            let possible = !matches!(item, [3, 2, 30..=255, ..]);
            let known = names.name(&item).is_some_and(|n| !n.starts_with('?'));
            if !(known && possible) {
                return Err("the game has no such item".into());
            }
            check_count(&item)?;
            return Ok(item);
        }
        let (name, count) = match text.rsplit_once(" x") {
            Some((name, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => (
                name.trim(),
                n.parse().map_err(|_| "that number is too big")?,
            ),
            _ => (text, 1),
        };
        if name.eq_ignore_ascii_case("meseta") {
            return create(MESETA, count);
        }
        if self.entries.is_empty() {
            return Err("the game data is not imported (`data import`)".into());
        }
        let e = self
            .entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("no item is called \"{name}\""))?;
        let mut item = create(item_code(&e.code).ok_or("bad item code")?, count)?;
        if let Some(technique) = e.technique {
            item[4] = technique;
        }
        self.finish(&mut item);
        Ok(item)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Made-up tables with the real layout.
    pub(crate) fn catalog() -> (Catalog, ItemNames) {
        let names = ItemNames::for_tests(&[
            ([0, 1, 0], "Saber"),
            ([0, 0x70, 0], "SABER"),
            ([0, 0x33, 0], "Sealed blade"),
            ([0, 0x34, 0], "Not in the table"),
            ([1, 1, 0], "Frame"),
            ([1, 2, 1], "Ring"),
            ([1, 2, 2], "Ring"),
            ([1, 1, 0x35], "????"),
            ([2, 0, 0], "Mag"),
            ([2, 1, 0], "Varuna"),
            ([3, 0, 0], "Monomate"),
        ]);
        let json = serde_json::json!({
            "StarValueBaseIndex": 0, "StarValues": [1, 9, 0, 0, 0], "SpecialStarsBaseIndex": 4, "Specials": [{}],
            "UnsealableItems": [0x003300],
            "MaxTechLevels": { "Foie": { "HUmar": 14, "FOmar": 29, "HUcast": 255 }, "Ryuker": { "HUmar": 0 } },
            "Items": {
                "000100": { "ID": 0, "MaxGrind": 35, "ATPMin": 40, "ATPMax": 55, "ATPRequired": 30, "UsabilityFlags": 255 },
                "007000": { "ID": 0 },
                "003300": { "ID": 1, "MaxGrind": 0, "UsabilityFlags": 0xF9 },
                "010100": { "ID": 2, "DFP": 5, "EVP": 5, "DFPRange": 2, "EVPRange": 3, "RequiredLevel": 9, "UsabilityFlags": 255 },
                "010201": { "ID": 3, "DFP": 35, "UsabilityFlags": 255 },
                "010202": { "ID": 3, "DFP": 35, "UsabilityFlags": 255 },
                "030000": { "ID": 0, "ItemFlags": 127 },
            },
        });
        (Catalog::from_json(&json, &names).unwrap(), names)
    }

    fn spec(code: &str) -> Spec {
        Spec {
            code: code.into(),
            count: 1,
            ..Spec::default()
        }
    }

    #[test]
    fn entries_only_offer_what_can_exist() {
        let (c, _) = catalog();
        let find = |code: &str| c.entries.iter().find(|e| e.code == code);
        assert!(
            find("007000").is_none(),
            "S-ranks carry a name of their own"
        );
        assert!(find("003400").is_none() && find("010135").is_none());
        let saber = find("000100").unwrap();
        assert_eq!(saber.info, "40–55 ATP · needs 30 ATP");
        assert!(saber.special && !saber.rare && saber.grind == 35);
        let sealed = find("003300").unwrap();
        assert!(sealed.rare && !sealed.special && sealed.attributes == 2);
        assert_ne!(
            find("010201").unwrap().info,
            find("010202").unwrap().info,
            "same name"
        );
        let disks: Vec<_> = c.entries.iter().filter(|e| e.technique.is_some()).collect();
        assert_eq!(disks.len(), 19);
        assert_eq!(disks.iter().find(|e| e.name == "Foie").unwrap().levels, 30);
        assert_eq!(disks.iter().find(|e| e.name == "Ryuker").unwrap().levels, 1);
    }

    #[test]
    fn choices_become_bytes_and_stay_in_their_limits() {
        let (c, _) = catalog();
        let mut s = spec("000100");
        (s.grind, s.special, s.attributes) = (9, 5, [20, 0, 0, 0, 35]);
        assert_eq!(
            c.make(&s).unwrap()[..12],
            [0, 1, 0, 9, 5, 0, 1, 20, 5, 35, 0, 0]
        );
        s.attributes = [1, 1, 1, 1, 0];
        assert!(c.make(&s).is_err(), "only three fit");
        s.attributes = [101, 0, 0, 0, 0];
        assert!(c.make(&s).is_err());
        assert!(
            c.make(&Spec {
                grind: 36,
                ..spec("000100")
            })
            .is_err()
        );
        assert!(
            c.make(&Spec {
                special: 41,
                ..spec("000100")
            })
            .is_err()
        );
        assert!(
            c.make(&Spec {
                special: 1,
                ..spec("003300")
            })
            .is_err(),
            "rares have their own"
        );
        assert_eq!(c.make(&spec("003300")).unwrap()[10], 0x80, "kill counter");

        let armor = Spec {
            slots: 4,
            dfp: 2,
            evp: 3,
            ..spec("010100")
        };
        assert_eq!(
            c.make(&armor).unwrap()[..10],
            [1, 1, 0, 0, 0, 4, 2, 0, 3, 0]
        );
        assert!(c.make(&Spec { dfp: 3, ..armor }).is_err());
        assert!(
            c.make(&Spec {
                slots: 1,
                ..spec("010201")
            })
            .is_err(),
            "shields have none"
        );

        let mag = Spec {
            mag: [5, 100, 0, 95],
            synchro: 120,
            iq: 200,
            color: 3,
            ..spec("020100")
        };
        let made = c.make(&mag).unwrap();
        assert_eq!((made[1], made[2]), (1, 200));
        let seen = crate::growth::Mag::new(&made);
        assert_eq!(
            (seen.stats, seen.synchro, seen.iq, seen.color),
            ([500, 10000, 0, 9500], 120, 200, 3)
        );
        assert!(
            c.make(&Spec {
                mag: [5, 100, 0, 96],
                ..mag.clone()
            })
            .is_err(),
            "level 201"
        );
        assert!(c.make(&Spec { mag: [0; 4], ..mag }).is_err());

        let disk = Spec {
            technique: Some(0),
            level: 15,
            ..spec("030200")
        };
        assert_eq!(c.make(&disk).unwrap()[..5], [3, 2, 14, 0, 0]);
        assert!(
            c.make(&Spec {
                level: 31,
                ..disk.clone()
            })
            .is_err()
        );
        assert!(c.make(&Spec { level: 0, ..disk }).is_err());
        assert!(
            c.make(&Spec {
                count: 11,
                ..spec("030000")
            })
            .is_err()
        );
        assert!(c.make(&spec("FFFFFF")).is_err());
    }

    #[test]
    fn warnings_for_class_and_level() {
        let (c, _) = catalog();
        let mut who = crate::growth::Character::new(&[0; 0x41C]);
        assert_eq!((who.class, who.level), (0, 0), "a new HUmar");
        assert!(
            c.warnings(&c.make(&spec("000100")).unwrap(), &who, "HUmar")
                .is_empty()
        );
        let armor = c.make(&spec("010100")).unwrap();
        assert_eq!(
            c.warnings(&armor, &who, "HUmar"),
            ["needs level 10; they are level 1"]
        );
        let disk = c
            .make(&Spec {
                technique: Some(0),
                level: 20,
                ..spec("030200")
            })
            .unwrap();
        assert_eq!(
            c.warnings(&disk, &who, "HUmar"),
            ["HUmar learns Foie only up to level 15"]
        );
        assert_eq!(
            c.warnings(&disk, &who, "HUcast"),
            ["HUcast cannot learn Foie"]
        );
        let hunters_only = c.make(&spec("003300")).unwrap();
        assert!(c.warnings(&hunters_only, &who, "HUmar").is_empty());
        who.class = 10; // FOmar
        assert_eq!(
            c.warnings(&hunters_only, &who, "FOmar"),
            ["FOmar cannot equip this"]
        );
    }

    #[test]
    fn items_from_text() {
        let (c, names) = catalog();
        let crate_ = ItemSet {
            name: "Supply crate".into(),
            items: vec!["Monomate x10".into(), "Meseta x500".into()],
        };
        let bad_set = ItemSet {
            name: "Typo".into(),
            items: vec!["Monomat x10".into()],
        };
        let sets = [crate_, bad_set];
        let parse = |text: &str| c.parse(&names, &sets, text);
        let one = |text: &str| parse(text).unwrap()[0];
        assert_eq!(one("SABER")[..3], [0, 1, 0]);
        assert_eq!((one("monomate x5")[0], one("monomate x5")[5]), (3, 5));
        assert_eq!(crate::items::meseta(&one("Meseta x70")), 70);
        assert_eq!(parse("supply CRATE").unwrap().len(), 2);
        assert!(parse("Typo").unwrap_err().contains("Monomat"));
        for bad in [
            "Sabre",
            "????",
            "Saber x2",
            "Monomate x99999999999",
            "Monomate x11",
            "Meseta x0",
            "",
            " x5",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        // Raw data keeps everything about the item: here a grind of 5.
        let hex = |start: &str| format!("{start:0<40}");
        assert_eq!(one(&hex("00010005"))[3], 5);
        assert_eq!(one(&hex("0302050003"))[4], 3, "a disk");
        assert_eq!(one(&hex("020126"))[2], 0x26, "a grown mag");
        for bad in ["0302050013", "03021E", "010135", "007F00", "0300000000FF"] {
            assert!(parse(&hex(bad)).is_err(), "{bad}");
        }
        let empty = Catalog::default().parse(&ItemNames::default(), &[], "Saber");
        assert!(empty.unwrap_err().contains("not imported"));
    }
}
