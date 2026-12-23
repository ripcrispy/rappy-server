//! Server-side drops (slice 3 of map and item tracking, TD-35): what an enemy or box drops, rolled from the imported
//! tables (`game_data`). Ported from newserv `ItemCreator.cc`, `CommonItemSet.cc`, `RareItemSet.cc` and
//! `ItemParameterTable.cc` @e37f12ab (MIT, see `LICENSES/newserv-MIT.txt`), GameCube Episodes I and II.
//!
//! The rates are ours: `drop_rate` scales the chance that anything drops, `rare_rate` the chance of each rare.
//! shortcut: battle rules that restrict drops are not known here, so battle games keep the clients' own drops.

use crate::game_data::parse_json;
use crate::items::Item;
use crate::map_state::Source;
use crate::quests::Mode;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// Names in the tables, by section ID (index 1 is spelled as in newserv's files).
const SECTIONS: [&str; 10] = [
    "Viridia",
    "Greennill",
    "Skyly",
    "Bluefull",
    "Purplenum",
    "Pinkal",
    "Redria",
    "Oran",
    "Yellowboze",
    "Whitill",
];
const DIFFICULTIES: [&str; 4] = ["Normal", "Hard", "VeryHard", "Ultimate"];
/// Box drop areas of the rare table, by episode and table index.
const BOX_AREAS: [[&str; 10]; 2] = [
    [
        "Forest1", "Forest2", "Cave1", "Cave2", "Cave3", "Mine1", "Mine2", "Ruins1", "Ruins2",
        "Ruins3",
    ],
    [
        "VRTempleAlpha",
        "VRTempleBeta",
        "VRSpaceshipAlpha",
        "VRSpaceshipBeta",
        "JungleNorth",
        "JungleEast",
        "Mountain",
        "Seaside",
        "SeabedUpper",
        "SeabedLower",
    ],
];
/// Stars from which an item is rare.
const RARE_STARS: u8 = 9;

/// Which of the ten drop areas an area uses (newserv `table_index_for_area`); bosses use a neighbour's. None = no
/// drops there.
fn table_index(area: u8) -> Option<usize> {
    const N: u8 = 0xFF;
    const INDEX: [u8; 0x24] = [
        N, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 2, 5, 7, 9, N, 9, 9, // Episode I
        N, 0, 1, 2, 3, 7, 4, 5, 6, 7, 8, 9, 8, 9, 2, 4, 7, 9, // Episode II
    ];
    INDEX
        .get(usize::from(area))
        .filter(|&&i| i != N)
        .map(|&i| usize::from(i))
}

/// A range the tables write as `[min, max]`, or one number when both are the same.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(untagged)]
enum Range {
    One(u16),
    Two(u16, u16),
}

impl Range {
    fn ends(self) -> (u16, u16) {
        match self {
            Self::One(n) => (n, n),
            Self::Two(a, b) => (a, b),
        }
    }
}

type PerArea<T> = [T; 10];

/// Common drops for one episode, mode, difficulty and section ID.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Common {
    armor_or_shield_type_bias: u8,
    armor_shield_type_index_prob_table: Vec<u32>,
    armor_slot_count_prob_table: Vec<u32>,
    base_weapon_type_prob_table: [u32; 12],
    bonus_type_prob_table: Vec<PerArea<u32>>,
    bonus_value_prob_table: Vec<[u32; 6]>,
    box_item_class_prob_table: Vec<PerArea<u32>>,
    box_meseta_ranges: PerArea<Range>,
    enemy_item_classes: HashMap<String, u8>,
    enemy_meseta_ranges: HashMap<String, Range>,
    enemy_type_drop_probs: HashMap<String, u8>,
    grind_prob_table: Vec<[u32; 4]>,
    has_rare_bonus_value_prob_table: bool,
    non_rare_bonus_prob_spec: [PerArea<u8>; 3],
    special_mult: PerArea<u8>,
    special_percent: PerArea<u8>,
    subtype_area_length_table: [i32; 12],
    subtype_base_table: [i32; 12],
    technique_index_prob_table: Vec<PerArea<u32>>,
    technique_level_ranges: Vec<PerArea<Range>>,
    tool_class_prob_table: Vec<PerArea<u32>>,
    unit_max_stars_table: PerArea<u8>,
}

/// (probability out of 2^32, first three bytes of the item).
type Rare = (u32, [u8; 3]);
/// Episode, mode, difficulty, section ID.
type Key = (u8, u8, u8, u8);

#[derive(Debug, Default)]
pub(crate) struct Params {
    /// DFP and EVP ranges of armour and shields.
    pub(crate) armor: HashMap<[u8; 3], (u16, u16)>,
    /// How much one step of a unit's +/- changes it.
    units: HashMap<u8, i32>,
    /// (stars, never drops as common) of everything known.
    stars: HashMap<[u8; 3], u8>,
    tools: HashMap<u32, [u8; 3]>,
    pub(crate) unsealable: HashSet<[u8; 3]>,
    /// Stars of each weapon special, by its number.
    specials: Vec<u8>,
    /// Common units and their +/- steps by stars.
    units_by_stars: Vec<Vec<(u8, i32)>>,
}

/// The imported drop tables.
#[derive(Debug)]
pub struct DropTables {
    common: HashMap<Key, Common>,
    rare: HashMap<(u8, u8, u8), HashMap<String, Vec<Rare>>>,
    params: Params,
}

/// What a game's drops depend on.
#[derive(Debug, Clone, Copy)]
pub struct Setup {
    pub mode: Mode,
    pub difficulty: u8,
    pub section_id: u8,
    pub drop_rate: f64,
    pub rare_rate: f64,
}

/// SplitMix64: good enough for drops, and a fixed seed repeats in tests.
#[derive(Debug)]
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 0..max.
    fn below(&mut self, max: u32) -> u32 {
        (self.next() % u64::from(max.max(1))) as u32
    }

    /// 0..1.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// An index, as likely as its weight; None if all weights are 0.
    fn weighted(&mut self, weights: impl Iterator<Item = u32> + Clone) -> Option<usize> {
        let total: u32 = weights.clone().sum();
        if total == 0 {
            return None;
        }
        let mut roll = self.below(total);
        for (i, w) in weights.enumerate() {
            if roll < w {
                return Some(i);
            }
            roll -= w;
        }
        None
    }

    fn column<const N: usize>(&mut self, table: &[[u32; N]], at: usize) -> Option<usize> {
        self.weighted(table.iter().map(|row| row[at]))
    }

    fn range(&mut self, r: Range) -> u16 {
        let (a, b) = r.ends();
        let (low, high) = (a.min(b), a.max(b));
        low + self.below(u32::from(high - low) + 1) as u16
    }
}

fn hex3(code: &str) -> Option<[u8; 3]> {
    let n = u32::from_str_radix(code, 16).ok()?;
    let [zero, a, b, c] = n.to_be_bytes();
    (code.len() == 6 && zero == 0).then_some([a, b, c])
}

fn number(v: &Value, field: &str) -> Option<i64> {
    v.get(field)?.as_i64()
}

impl Params {
    pub(crate) fn from_json(json: &Value) -> Option<Self> {
        let stars_from = number(json, "StarValueBaseIndex")?;
        let values: Vec<u8> = json
            .get("StarValues")?
            .as_array()?
            .iter()
            .map(|v| v.as_u64().unwrap_or(0) as u8)
            .collect();
        let stars = |id: i64| {
            usize::try_from(id - stars_from)
                .ok()
                .and_then(|i| values.get(i))
                .copied()
                .unwrap_or(0)
        };
        let mut p = Self::default();
        for (code, item) in json.get("Items")?.as_object()? {
            let (Some(code), Some(id)) = (hex3(code), number(item, "ID")) else {
                continue;
            };
            let star = match code[0] {
                2 => 12 * u8::from(code[1] >= 0x28),
                3 => {
                    p.tools.insert(id as u32, code);
                    12 * u8::from(number(item, "ItemFlags").unwrap_or(0) & 0x80 != 0)
                }
                _ => stars(id),
            };
            p.stars.insert(code, star);
            match code {
                [1, 1 | 2, _] => {
                    let range = |f| number(item, f).unwrap_or(0) as u16;
                    p.armor.insert(code, (range("DFPRange"), range("EVPRange")));
                }
                [1, 3, unit] => {
                    let step = number(item, "ModifierAmount").unwrap_or(0) as i32;
                    p.units.insert(unit, step);
                }
                _ => {}
            }
        }
        for v in json.get("UnsealableItems")?.as_array()? {
            let [_, a, b, c] = (v.as_u64()? as u32).to_be_bytes();
            p.unsealable.insert([a, b, c]);
        }
        let specials_from = number(json, "SpecialStarsBaseIndex")?;
        let count = json.get("Specials")?.as_array()?.len() as i64;
        p.specials = (0..count).map(|s| stars(s + specials_from)).collect();
        // GC units: 0x48 of them from item id 0x2AF; the first 0x10 also exist as --, -, + and ++ versions.
        p.units_by_stars = vec![Vec::new(); 13];
        for unit in 0..0x48u8 {
            let star = usize::from(stars(0x2AF + i64::from(unit)));
            let mut add = |stars: usize, step| {
                if let Some(list) = p.units_by_stars.get_mut(stars) {
                    list.push((unit, step));
                }
            };
            if unit < 0x10 && star > 0 {
                add(star - 1, -2);
                add(star - 1, -1);
                add(star + 1, 1);
                add(star + 1, 2);
            }
            add(star, 0);
        }
        Some(p)
    }

    fn stars(&self, item: &Item) -> u8 {
        // A technique disk's stars go by its technique, not its level.
        let code = match *item {
            [3, 2, _, _, technique, ..] => [3, 2, technique],
            [2, kind, ..] => return 12 * u8::from(kind >= 0x28),
            [a, b, c, ..] => [a, b, c],
        };
        self.stars.get(&code).copied().unwrap_or(0)
    }

    pub(crate) fn is_rare(&self, item: &Item) -> bool {
        self.stars(item) >= RARE_STARS
    }
}

/// "3/1024" or a number out of 2^32.
fn probability(v: &Value) -> Option<u32> {
    if let Some(n) = v.as_u64() {
        return u32::try_from(n).ok();
    }
    let (n, d) = v.as_str()?.split_once('/')?;
    let (n, d): (u64, u64) = (n.trim().parse().ok()?, d.trim().parse().ok()?);
    if n >= d {
        return Some(u32::MAX);
    }
    Some(((n << 32) / d) as u32)
}

/// Fill in what a table leaves out from the one before it: the previous section ID, then the previous difficulty,
/// then Normal mode (newserv `get_prev_table`).
fn common_tables(json: &Value) -> Result<HashMap<Key, Common>, String> {
    let mut merged: BTreeMap<Key, serde_json::Map<String, Value>> = BTreeMap::new();
    let mut out = HashMap::new();
    for episode in 1..=2u8 {
        for (mode, mode_name) in (0u8..).zip(["Normal", "Battle", "Challenge"]) {
            for (difficulty, difficulty_name) in (0u8..).zip(DIFFICULTIES) {
                for (section, section_name) in (0u8..).zip(SECTIONS) {
                    let name = format!("Ep{episode}:{mode_name}:{difficulty_name}:{section_name}");
                    let previous = if section > 0 {
                        Some((episode, mode, difficulty, section - 1))
                    } else if difficulty > 0 {
                        Some((episode, mode, difficulty - 1, 0))
                    } else if mode > 0 {
                        Some((episode, 0, 0, 0))
                    } else {
                        None
                    };
                    let mut table = previous
                        .and_then(|k| merged.get(&k).cloned())
                        .unwrap_or_default();
                    let own = json.get(&name).and_then(Value::as_object);
                    for (k, v) in own.into_iter().flatten() {
                        table.insert(k.clone(), v.clone());
                    }
                    let key = (episode, mode, difficulty, section);
                    let common = serde_json::from_value(Value::Object(table.clone()))
                        .map_err(|e| format!("{name}: {e}"))?;
                    merged.insert(key, table);
                    out.insert(key, common);
                }
            }
        }
    }
    Ok(out)
}

impl DropTables {
    /// None if the tables have not been imported.
    pub fn load(content_dir: &Path) -> Result<Option<Self>, String> {
        let dir = content_dir.join("tables");
        if !dir.join("common-table-v3-v4.json").exists() {
            return Ok(None);
        }
        let read = |name: &str| {
            let path = dir.join(name);
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{name}: {e}"))?;
            parse_json(&text).map_err(|e| format!("{name}: {e}"))
        };
        let common = common_tables(&read("common-table-v3-v4.json")?)?;
        let params = Params::from_json(&read("item-parameter-table-gc-v3.json")?)
            .ok_or("item-parameter-table-gc-v3.json: not an item table")?;
        let rare_json = read("rare-table-v3.json")?;
        let mut rare = HashMap::new();
        for episode in 1..=2u8 {
            for (difficulty, difficulty_name) in (0u8..).zip(DIFFICULTIES) {
                for (section, section_name) in (0u8..).zip(SECTIONS) {
                    let table = &rare_json["Normal"][format!("Episode{episode}")][difficulty_name]
                        [section_name];
                    let mut drops: HashMap<String, Vec<Rare>> = HashMap::new();
                    for (who, list) in table.as_object().into_iter().flatten() {
                        let list = list
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|entry| {
                                let code = entry.get(1)?.as_u64()? as u32;
                                let [_, a, b, c] = code.to_be_bytes();
                                Some((probability(entry.get(0)?)?, [a, b, c]))
                            })
                            .collect::<Option<Vec<_>>>()
                            .ok_or_else(|| {
                                format!("rare-table-v3.json: cannot read {section_name} {who}")
                            })?;
                        drops.insert(who.clone(), list);
                    }
                    rare.insert((episode, difficulty, section), drops);
                }
            }
        }
        Ok(Some(Self {
            common,
            rare,
            params,
        }))
    }

    /// The item for a drop request (its ID still 0), or None if nothing drops; true = from the rare table.
    pub fn roll(&self, dice: &mut Dice, s: &Setup, source: Source) -> Option<(Item, bool)> {
        let (Source::Enemy { area, .. } | Source::Box { area } | Source::SpecialBox { area, .. }) =
            source;
        let at = table_index(area)?;
        let episode = if area < 0x12 { 1 } else { 2 };
        let mode = u8::from(s.mode == Mode::Challenge) * 2;
        let section = s.section_id.min(9);
        let mut roll = Roll {
            pt: self
                .common
                .get(&(episode, mode, s.difficulty.min(3), section))?,
            params: &self.params,
            challenge: s.mode == Mode::Challenge,
            at,
            dice,
        };
        let rares = self.rare.get(&(episode, s.difficulty.min(3), section))?;
        let rare = |roll: &mut Roll, who: &str| {
            if roll.challenge {
                return None;
            }
            // All of a source's rares share one roll.
            let mut pick = roll.dice.unit();
            for &(probability, code) in rares.get(who)? {
                pick -= f64::from(probability) / 4_294_967_296.0 * s.rare_rate;
                if pick < 0.0 {
                    return roll.rare_item(code);
                }
            }
            None
        };
        match source {
            Source::Enemy { kind, .. } => {
                let chance = f64::from(*roll.pt.enemy_type_drop_probs.get(kind)?) / 100.0;
                if roll.dice.unit() >= chance * s.drop_rate {
                    return None;
                }
                if let Some(item) = rare(&mut roll, kind) {
                    return Some((item, true));
                }
                let class = match roll.dice.below(3) {
                    // No Meseta in Challenge: the other two are equally likely.
                    0 if !roll.challenge => {
                        let range = *roll.pt.enemy_meseta_ranges.get(kind)?;
                        return Some((meseta(roll.dice.range(range).into()), false));
                    }
                    0 if roll.dice.below(2) == 0 => 4,
                    1 => 4,
                    _ => *roll.pt.enemy_item_classes.get(kind)?,
                };
                Some((roll.common_item(class)?, false))
            }
            Source::Box { .. } => {
                if let Some(item) = rare(
                    &mut roll,
                    &format!("Box-{}", BOX_AREAS[usize::from(episode) - 1][at]),
                ) {
                    return Some((item, true));
                }
                let classes = &roll.pt.box_item_class_prob_table;
                let total: u32 = classes.iter().map(|c| c[at]).sum();
                let something: u32 = classes.iter().take(6).map(|c| c[at]).sum();
                if roll.dice.unit() * f64::from(total) >= f64::from(something) * s.drop_rate {
                    return None;
                }
                let class = roll.dice.weighted(classes.iter().take(6).map(|c| c[at]))?;
                Some((roll.common_item(class as u8)?, false))
            }
            Source::SpecialBox { contents, .. } => Some((roll.special_box(contents)?, false)),
        }
    }
}

fn meseta(amount: u32) -> Item {
    let mut item = [0; 0x14];
    item[0] = 4;
    item[16..20].copy_from_slice(&amount.to_le_bytes());
    item
}

struct Roll<'a> {
    pt: &'a Common,
    params: &'a Params,
    challenge: bool,
    /// Drop area, 0-9.
    at: usize,
    dice: &'a mut Dice,
}

impl Roll<'_> {
    /// 0 weapon, 1 armour, 2 shield, 3 unit, 4 tool, 5 Meseta.
    fn common_item(&mut self, class: u8) -> Option<Item> {
        let mut item = [0; 0x14];
        match class {
            0 => item = self.weapon()?,
            1 | 2 => {
                (item[0], item[1]) = (1, class);
                // The bonuses roll before the type is known, on the plainest armour's ranges, as the game does.
                self.armor_bonuses(&mut item);
                let step = self
                    .dice
                    .weighted(self.pt.armor_shield_type_index_prob_table.iter().copied())?;
                let kind = self.at + step + usize::from(self.pt.armor_or_shield_type_bias);
                item[2] = kind.saturating_sub(3) as u8;
            }
            3 => {
                let max = 1.0 + f64::from(self.pt.unit_max_stars_table[self.at]);
                let stars = (max * self.dice.unit()) as usize;
                let choices = self.params.units_by_stars.get(stars)?;
                let &(unit, step) = choices.get(self.dice.below(choices.len() as u32) as usize)?;
                (item[0], item[1], item[2]) = (1, 3, unit);
                let bonus = self.params.units.get(&unit).copied().unwrap_or(0) * step;
                item[6..8].copy_from_slice(&(bonus as i16).to_le_bytes());
            }
            4 => item = self.tool()?,
            5 => item = meseta(self.dice.range(self.pt.box_meseta_ranges[self.at]).into()),
            _ => return None,
        }
        self.finish(item)
    }

    /// Restrictions and the kill counter of items that unseal.
    fn finish(&self, mut item: Item) -> Option<Item> {
        if self.challenge {
            let restores = matches!(item, [1, 3, 0x33..=0x38, ..]);
            if restores || item[0] == 4 || self.params.is_rare(&item) {
                return None;
            }
        }
        if self
            .params
            .unsealable
            .contains(&[item[0], item[1], item[2]])
        {
            (item[10], item[11]) = (0x80, 0);
        }
        Some(item)
    }

    fn weapon(&mut self) -> Option<Item> {
        let at = self.at as i32;
        let pt = self.pt;
        // A kind that does not exist this early has no weight.
        let weights = std::iter::zip(pt.base_weapon_type_prob_table, pt.subtype_base_table)
            .map(|(weight, base)| if at + base < 0 { 0 } else { weight });
        let kind = self.dice.weighted(weights)?;
        let base = pt.subtype_base_table[kind];
        let length = pt.subtype_area_length_table[kind].max(1);
        let (first, steps) = if base < 0 { (0, at + base) } else { (base, at) };
        let mut item = [0; 0x14];
        item[1] = kind as u8 + 1;
        item[2] = (first + steps / length) as u8;
        let offset = (steps % length).clamp(0, 3) as usize;
        item[3] = self.dice.column(&pt.grind_prob_table, offset)? as u8;
        for row in 0..3 {
            let spec = pt.non_rare_bonus_prob_spec[row][self.at];
            if spec < 6 {
                self.bonus(&mut item, row, self.at, usize::from(spec))?;
            }
        }
        unique_bonuses(&mut item);
        self.special(&mut item);
        self.unidentified(&mut item);
        Some(item)
    }

    fn bonus(&mut self, item: &mut Item, row: usize, kinds: usize, values: usize) -> Option<()> {
        item[6 + row * 2] = self.dice.column(&self.pt.bonus_type_prob_table, kinds)? as u8;
        let value = self.dice.column(&self.pt.bonus_value_prob_table, values)?;
        item[7 + row * 2] = (value as i32 * 5 - 10) as i8 as u8;
        Some(())
    }

    fn special(&mut self, item: &mut Item) {
        let most = self.pt.special_mult[self.at];
        if most == 0
            || self.params.is_rare(item)
            || self.dice.below(100) >= u32::from(self.pt.special_percent[self.at])
        {
            return;
        }
        let level = (f64::from(most) * self.dice.unit()) as usize;
        let Some(&choices) = [8, 10, 11, 11].get(level) else {
            return;
        };
        let pick = self.dice.below(choices) as usize;
        let mut of_level = (1u8..)
            .zip(self.params.specials.iter().skip(1))
            .filter(|&(_, &stars)| usize::from(stars) == level + 1);
        item[4] = of_level.nth(pick).map_or(0, |(special, _)| special);
    }

    /// Rare weapons and weapons with a special have to be identified first.
    fn unidentified(&self, item: &mut Item) {
        if !self.challenge && (self.params.is_rare(item) || item[4] != 0) {
            item[4] |= 0x80;
        }
    }

    fn armor_bonuses(&mut self, item: &mut Item) {
        if item[1] == 1 {
            let slots = self.pt.armor_slot_count_prob_table.iter().copied();
            item[5] = self.dice.weighted(slots).unwrap_or(0) as u8;
        }
        let code = [item[0], item[1], item[2]];
        let (dfp, evp) = self.params.armor.get(&code).copied().unwrap_or((0, 0));
        for (at, range) in [(6, dfp), (8, evp)] {
            let bonus = (f64::from(range) * self.dice.unit()) as u16;
            item[at..at + 2].copy_from_slice(&bonus.to_le_bytes());
        }
    }

    fn tool(&mut self) -> Option<Item> {
        let class = match self.dice.column(&self.pt.tool_class_prob_table, self.at)? as u32 {
            0x1A => 0x73,
            c => c,
        };
        // Not every class exists on GC (Hit Material); then nothing drops, as in the game.
        let code = *self.params.tools.get(&class)?;
        let mut item = [0; 0x14];
        item[..3].copy_from_slice(&code);
        if item[1] == 2 {
            let technique = self
                .dice
                .column(&self.pt.technique_index_prob_table, self.at)?;
            let range = *self
                .pt
                .technique_level_ranges
                .get(technique)?
                .get(self.at)?;
            let (min, max) = range.ends();
            if min >= 0xFF || max >= 0xFF || max < min {
                return None;
            }
            (item[2], item[4]) = (self.dice.range(range) as u8, technique as u8);
        }
        crate::items::set_single(&mut item);
        Some(item)
    }

    fn mag(&mut self, item: &mut Item) {
        *item = new_mag(self.dice.below(0x12) as u8);
    }

    fn rare_item(&mut self, code: [u8; 3]) -> Option<Item> {
        let mut item = [0; 0x14];
        item[..3].copy_from_slice(&code);
        match code {
            [0, ..] => {
                if self.pt.has_rare_bonus_value_prob_table {
                    let kinds = self.dice.below(10) as usize;
                    for row in 0..3 {
                        self.bonus(&mut item, row, kinds, 5)?;
                    }
                } else {
                    for row in 0..3 {
                        let spec = self.pt.non_rare_bonus_prob_spec[row][self.at];
                        if spec < 6 {
                            self.bonus(&mut item, row, self.at, usize::from(spec))?;
                        }
                    }
                }
                unique_bonuses(&mut item);
                self.unidentified(&mut item);
            }
            [1, 1 | 2, _] => self.armor_bonuses(&mut item),
            // A rare "mag" from the table is a plain one; newserv clears its kind too.
            [2, ..] => self.mag(&mut item),
            _ => crate::items::set_single(&mut item),
        }
        self.finish(item)
    }

    /// A box the map gives fixed contents, or (param3 = 0) only a fixed kind of item.
    fn special_box(&mut self, (param3, a, b, c): (f32, i32, i32, i32)) -> Option<Item> {
        let ([a0, a1, a2, a3], [b0, b1, b2, b3]) = (a.to_be_bytes(), b.to_be_bytes());
        let kind = a0 & 0x0F;
        let mut item = [0; 0x14];
        (item[0], item[1], item[2]) = (kind, a1.wrapping_add(u8::from(kind < 2)), a2);
        if param3 == 0.0 {
            let class = match item {
                [0, ..] => 0,
                [1, slot @ 1..=3, ..] => slot,
                [2, ..] => {
                    self.mag(&mut item);
                    return self.finish(item);
                }
                [3, ..] => 4,
                [4, ..] => 5,
                _ => return None,
            };
            return self.common_item(class);
        }
        match kind {
            0 => {
                (item[3], item[4], item[6], item[7]) = (b0, a3, b2, b3);
                item[8..12].copy_from_slice(&c.to_be_bytes());
            }
            1 => (item[3], item[4], item[5]) = (b0, b1, a3),
            2 => item = new_mag(0x0E),
            3 => {
                if item[1] == 2 {
                    item[4] = a3;
                }
                crate::items::set_single(&mut item);
            }
            4 => item = meseta(u32::from(u16::from_be_bytes([b0, b1])) * 10),
            _ => return None,
        }
        Some(item)
    }
}

/// A new mag: level 5 (DEF 5), 40% synchro. Bytes 16-19 are reversed on GC.
fn new_mag(color: u8) -> Item {
    let mut item = [0; 0x14];
    (item[0], item[2]) = (2, 5);
    item[4..6].copy_from_slice(&500u16.to_le_bytes());
    item[16..20].copy_from_slice(&[color, 0, 0, 40]);
    item
}

/// Two bonuses of one kind, or a gap before one, are dropped.
fn unique_bonuses(item: &mut Item) {
    for x in [6, 8, 10] {
        for y in (6..x).step_by(2) {
            if item[y] == 0 || item[x] == item[y] {
                item[x] = 0;
            }
        }
        if item[x] == 0 {
            item[x + 1] = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probabilities_and_areas() {
        assert_eq!(probability(&Value::from("1/2")), Some(1 << 31));
        assert_eq!(probability(&Value::from("7/7")), Some(u32::MAX));
        assert_eq!(probability(&Value::from(5)), Some(5));
        assert_eq!(probability(&Value::from("x")), None);
        assert_eq!((table_index(1), table_index(0x0E)), (Some(0), Some(9)));
        assert_eq!((table_index(0), table_index(0x12)), (None, None));
        assert_eq!((table_index(0x19), table_index(0x30)), (Some(5), None));
    }

    #[test]
    fn bonuses_are_unique() {
        let mut item = [0; 0x14];
        item[6..12].copy_from_slice(&[1, 10, 1, 20, 2, 5]);
        unique_bonuses(&mut item);
        assert_eq!(item[6..12], [1, 10, 0, 0, 0, 0]);
    }

    /// The operator's own imported tables, when this checkout has them (they are never committed).
    #[test]
    fn imported_tables_roll_plausible_drops() {
        let content = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testing/server/content");
        let Some(t) = DropTables::load(&content).unwrap() else {
            return;
        };
        let setup = |difficulty, mode, drop_rate, rare_rate| Setup {
            mode,
            difficulty,
            section_id: 0,
            drop_rate,
            rare_rate,
        };
        let mut dice = Dice::new(1);
        let booma = Source::Enemy {
            kind: "BOOMA",
            area: 1,
        };
        let count = |dice: &mut Dice, s: Setup, source| {
            let all: Vec<_> = (0..20_000)
                .filter_map(|_| t.roll(dice, &s, source))
                .collect();
            let rare = all.iter().filter(|(_, rare)| *rare).count();
            (all.len(), rare)
        };
        // Booma: 28% drop chance, 7/16384 for its rare.
        let (all, rare) = count(&mut dice, setup(0, Mode::Normal, 1.0, 1.0), booma);
        assert!((5200..6000).contains(&all) && rare < 15, "{all} {rare}");
        let (more, rares) = count(&mut dice, setup(0, Mode::Normal, 2.0, 100.0), booma);
        assert!((10_500..11_900).contains(&more), "{more}");
        assert!((350..620).contains(&rares), "{rares}");
        assert_eq!(
            count(&mut dice, setup(0, Mode::Normal, 0.0, 1.0), booma).0,
            0
        );

        // Every area, difficulty and source gives well-formed items, and Challenge neither rares nor Meseta.
        for area in (1..0x24u8).filter(|&a| table_index(a).is_some()) {
            for difficulty in 0..4 {
                for mode in [Mode::Normal, Mode::Challenge] {
                    let s = setup(difficulty, mode, 1.0, 1.0);
                    for _ in 0..300 {
                        let Some((item, rare)) = t.roll(&mut dice, &s, Source::Box { area }) else {
                            continue;
                        };
                        assert!(item[0] <= 4 && item[12..16] == [0; 4], "{item:02X?}");
                        assert!(mode == Mode::Normal || (!rare && item[0] != 4));
                        if item[0] != 4 {
                            let code = match item {
                                [3, 2, ..] => [3, 2, 0],
                                [a, b, c, ..] => [a, b, c],
                            };
                            let known = item[0] == 2 || t.params.stars.contains_key(&code);
                            assert!(known, "unknown item {item:02X?}");
                        }
                    }
                }
            }
        }
        // Every enemy in the tables is one the map can name.
        for table in t.rare.values() {
            for who in table.keys().filter(|w| !w.starts_with("Box-")) {
                assert!(crate::map::drop_index(who).is_some(), "{who}");
            }
        }
    }
}
