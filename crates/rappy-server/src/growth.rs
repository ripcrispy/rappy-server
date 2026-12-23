//! What grows while playing: a character's stats (level-ups, materials) and its mag (feeding, evolution), so the
//! console shows them as they are now and not as they were on joining. Followed by `items::Tracker`.
//!
//! Stat, inventory and mag layouts and the feeding and evolution rules are newserv's (`LevelTable.hh`,
//! `PlayerInventory.hh`, `ItemData.cc`, `Items.cc` `apply_mag_feed_result` @e37f12ab, MIT, see
//! `LICENSES/newserv-MIT.txt`); maximum HP and TP are pso-decomp's (`TObjAction.cpp` `recalc_combat_stats`,
//! `PlayerClassStats.cpp` @5a79d15c, MIT, see `LICENSES/pso-decomp-MIT.txt`). The tables are operator-supplied.
//!
//! Stats are without equipment, as the client stores them. Its level-up command (6x30) counts equipment in, so only
//! the level is taken from it and the gains come from the level table.
//!
//! shortcut: mag cells and other item combinations are not followed (the mag keeps its old kind until its player
//! next joins); read the combination table if that matters.

use crate::game_data::table;
use crate::items::Item;
use rappy_protocol::gc_lobby::CharData;
use serde_json::Value;
use std::path::Path;

pub const ATP: usize = 0;
pub const MST: usize = 1;
pub const EVP: usize = 2;
pub const HP: usize = 3;
pub const DFP: usize = 4;
pub const ATA: usize = 5;
pub const LCK: usize = 6;
/// The stats' names in the level table, in the order the character data has them.
const STATS: [&str; 7] = ["ATP", "MST", "EVP", "HP", "DFP", "ATA", "LCK"];
const STATS_AT: usize = 0x34C;
/// HP by class group: hunters, rangers, forces.
const HP_FACTORS: [f32; 3] = [2.0, 1.85, 1.45];

/// 0 hunter, 1 ranger, 2 force.
fn group(class: u8) -> usize {
    match class {
        3..=5 | 11 => 1,
        6..=8 | 10 => 2,
        _ => 0,
    }
}

fn is_male(class: u8) -> bool {
    matches!(class, 0 | 2 | 3 | 4 | 7 | 10)
}

fn is_android(class: u8) -> bool {
    matches!(class, 2 | 4 | 5 | 9)
}

/// What a class is, as the equip flags of items have it (newserv `Weapon::usability_flags`): hunter 1, ranger 2, force
/// 4, human 8, android 0x10, newman 0x20, male 0x40, female 0x80.
pub fn class_flags(class: u8) -> u16 {
    let race = match class {
        1 | 7 | 8 => 0x20,
        _ if is_android(class) => 0x10,
        _ => 8,
    };
    1 << group(class) | race | if is_male(class) { 0x40 } else { 0x80 }
}

/// A player's character as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Character {
    pub class: u8,
    pub section_id: u8,
    /// From 0, as stored.
    pub level: u32,
    /// Without equipment; ATA in tenths.
    pub stats: [u16; 7],
    hp_points: u16,
    tp_points: u16,
    /// Power, mind, evade, def and luck materials used.
    materials: [u8; 5],
    /// Item ID of the mag it wears.
    pub mag: Option<u32>,
}

impl Character {
    /// From (sanitized) character data; `mag` is left for the tracker, which numbers the items.
    pub fn new(c: &CharData) -> Self {
        Self {
            class: crate::characters::class(c),
            section_id: rappy_protocol::gc_game::section_id(c),
            level: crate::characters::level(c) - 1,
            stats: std::array::from_fn(|i| {
                u16::from_le_bytes([c[STATS_AT + i * 2], c[STATS_AT + i * 2 + 1]])
            }),
            hp_points: c[1].into(),
            tp_points: c[2].into(),
            materials: rappy_protocol::gc_char::materials(c),
            mag: None,
        }
    }

    fn maximum(&self, factor: f32, stat: usize, points: u16) -> u32 {
        (factor * (f32::from(self.stats[stat]) + self.level as f32) + f32::from(points)) as u32
    }

    pub fn max_hp(&self) -> u32 {
        self.maximum(HP_FACTORS[group(self.class)], HP, self.hp_points)
    }

    pub fn max_tp(&self) -> u32 {
        if is_android(self.class) {
            return 0;
        }
        let factor = if group(self.class) == 2 { 1.5 } else { 1.0 };
        self.maximum(factor, MST, self.tp_points)
    }

    /// Materials used so far, by name.
    pub fn materials(&self) -> [(&'static str, u16); 7] {
        let [power, mind, evade, def, luck] = self.materials.map(u16::from);
        [
            ("HP", self.hp_points / 2),
            ("TP", self.tp_points / 2),
            ("Power", power),
            ("Mind", mind),
            ("Evade", evade),
            ("Def", def),
            ("Luck", luck),
        ]
    }

    /// Used a material: two points each.
    pub fn use_material(&mut self, item: &Item) {
        let counted = match item[..3] {
            [3, 0x0B, n @ 0..=2] => Some(n),
            [3, 0x0B, n @ 5..=6] => Some(n - 2),
            _ => None, // HP and TP are counted by their points
        };
        if let Some(n) = counted {
            let used = &mut self.materials[usize::from(n)];
            *used = used.saturating_add(1);
        }
        let stat = match item[..3] {
            [3, 0x0B, 0] => &mut self.stats[ATP],
            [3, 0x0B, 1] => &mut self.stats[MST],
            [3, 0x0B, 2] => &mut self.stats[EVP],
            [3, 0x0B, 3] => &mut self.hp_points,
            [3, 0x0B, 4] => &mut self.tp_points,
            [3, 0x0B, 5] => &mut self.stats[DFP],
            [3, 0x0B, 6] => &mut self.stats[LCK],
            _ => return,
        };
        *stat = stat.saturating_add(2);
    }
}

/// What a mag's item data says. GameCube clients store the last four bytes the other way round.
#[derive(Debug, PartialEq, Eq)]
pub struct Mag {
    /// DEF, POW, DEX, MIND in hundredths of a level.
    pub stats: [u16; 4],
    pub synchro: u8,
    pub iq: u8,
    pub color: u8,
    pub blasts: Vec<&'static str>,
}

const BLASTS: [&str; 6] = [
    "Farlla",
    "Estlla",
    "Golla",
    "Pilla",
    "Leilla",
    "Mylla & Youlla",
];
pub const MAG_COLORS: [&str; 19] = [
    "Red",
    "Blue",
    "Yellow",
    "Green",
    "Purple",
    "Black",
    "White",
    "Cyan",
    "Brown",
    "Orange",
    "Light blue",
    "Olive",
    "Turquoise",
    "Fuchsia",
    "Grey",
    "Cream",
    "Pink",
    "Dark green",
    "Costume",
];
const COLOR: usize = 16;
const FLAGS: usize = 17;
const IQ: usize = 18;
const SYNCHRO: usize = 19;

fn mag_stats(i: &Item) -> [u16; 4] {
    std::array::from_fn(|n| u16::from_le_bytes([i[4 + n * 2], i[5 + n * 2]]))
}

/// The photon blast in the center, right and left slot. The left one counts only those not in the other two.
fn blasts(i: &Item) -> [Option<u8>; 3] {
    let (center, right, left) = (i[3] & 7, i[3] >> 3 & 7, i[3] >> 6);
    let left = (0..6)
        .filter(|&b| b != center && b != right)
        .nth(left.into());
    [
        (i[FLAGS] & 1 != 0).then_some(center),
        (i[FLAGS] & 2 != 0).then_some(right),
        left.filter(|_| i[FLAGS] & 4 != 0),
    ]
}

fn add_blast(i: &mut Item, blast: u8) {
    let have = blasts(i);
    if blast >= 6 || have.contains(&Some(blast)) {
        return;
    }
    match have {
        [None, ..] => {
            i[3] |= blast;
            i[FLAGS] |= 1;
        }
        [_, None, _] => {
            i[3] |= blast << 3;
            i[FLAGS] |= 2;
        }
        [_, _, None] => {
            let before = have.iter().flatten().filter(|&&b| b < blast).count() as u8;
            i[3] |= (blast - before) << 6;
            i[FLAGS] |= 4;
        }
        _ => {}
    }
}

impl Mag {
    pub fn new(i: &Item) -> Self {
        Self {
            stats: mag_stats(i),
            synchro: i[SYNCHRO],
            iq: i[IQ],
            color: i[COLOR],
            blasts: blasts(i)
                .into_iter()
                .flatten()
                .filter_map(|b| BLASTS.get(usize::from(b)).copied())
                .collect(),
        }
    }

    pub fn level(&self) -> u16 {
        self.stats.iter().map(|s| s / 100).sum()
    }

    /// What it adds to its owner's DFP, ATP, ATA (in tenths) and MST.
    pub fn bonus(&self) -> [(&'static str, u16); 4] {
        let [def, pow, dex, mind] = self.stats.map(|s| s / 100);
        [
            ("DFP", def),
            ("ATP", pow * 2),
            ("ATA", dex * 5),
            ("MST", mind * 2),
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Best {
    Pow,
    Dex,
    Mind,
}

/// The kind a mag of `level` becomes (newserv: these rules are hardcoded in the client). `stats` are whole levels.
fn evolve(kind: u8, evolution: u8, stats: [u16; 4], class: u8, section_id: u8) -> u8 {
    use Best::{Dex, Mind, Pow};
    let [def, pow, dex, mind] = stats;
    let level: u16 = stats.iter().sum();
    let group = group(class);
    let best = |tie| {
        let top = pow.max(dex).max(mind);
        match (pow == top, dex == top, mind == top) {
            (true, false, false) => Pow,
            (false, true, false) => Dex,
            (false, false, true) => Mind,
            _ => tie,
        }
    };
    match level {
        10..35 if evolution < 1 => [0x01, 0x0D, 0x19][group],
        35..50 if evolution < 2 => match (kind, best([Pow, Dex, Mind][group_of(kind)])) {
            (0x0D, Dex) => 0x02,
            (0x0D, Pow) => 0x03,
            (0x0D, Mind) => 0x0B,
            (0x01, Pow) => 0x0E,
            (0x01, Dex) => 0x0F,
            (0x01, Mind) => 0x04,
            (0x19, Mind) => 0x1A,
            (0x19, Pow) => 0x1B,
            (0x19, Dex) => 0x14,
            _ => kind,
        },
        50.. if level.is_multiple_of(5) && evolution < 4 => {
            let trio = usize::from(section_id % 3);
            let balanced = match trio {
                0 => pow + mind == def + dex,
                1 => pow + dex == mind + def,
                _ => pow + def == mind + dex,
            };
            if level >= 100 && balanced {
                const RARE: [[u8; 6]; 3] = [
                    [0x39, 0x3B, 0x3A, 0x3B, 0x3A, 0x3B],
                    [0x3D, 0x3C, 0x3D, 0x3C, 0x3D, 0x3E],
                    [0x41, 0x3F, 0x41, 0x40, 0x41, 0x40],
                ];
                return RARE[group][trio * 2 + usize::from(!is_male(class))];
            }
            let odd = section_id & 1 == 1;
            let pick = |cond: bool, odds: [u8; 2], evens: [u8; 2]| {
                let pair = if odd { odds } else { evens };
                pair[usize::from(!cond)]
            };
            match (group, best([Pow, Dex, Mind][group])) {
                (0, Pow) => pick(dex < mind, [0x08, 0x06], [0x0C, 0x05]),
                (0, Dex) => pick(mind < pow, [0x12, 0x10], [0x17, 0x13]),
                (0, Mind) => pick(pow < dex, [0x16, 0x24], [0x07, 0x1E]),
                (1, Dex) => pick(mind < pow, [0x0A, 0x05], [0x0C, 0x06]),
                (1, Pow) => pick(dex < mind, [0x0A, 0x26], [0x0C, 0x06]),
                (1, Mind) => pick(pow < dex, [0x18, 0x1E], [0x08, 0x05]),
                (_, Mind | Dex) if def >= 45 => 0x24,
                (_, Pow) if def >= 45 => 0x23,
                (_, Mind) => pick(pow < dex, [0x17, 0x09], [0x1E, 0x1C]),
                (_, Pow) => pick(dex < mind, [0x1C, 0x20], [0x1F, 0x25]),
                (_, Dex) => pick(mind < pow, [0x12, 0x0C], [0x15, 0x11]),
            }
        }
        _ => kind,
    }
}

/// Which class group a first-stage mag belongs to (it decides ties at level 35, whoever feeds it).
fn group_of(kind: u8) -> usize {
    match kind {
        0x0D => 1,
        0x19 => 2,
        _ => 0,
    }
}

/// How feeding an item changes a mag: DEF, POW, DEX, MIND, synchro, IQ.
type Feed = [i8; 6];

#[derive(Debug, Default)]
struct MagKind {
    feed_table: usize,
    blast: u8,
    evolution: u8,
}

/// The imported tables.
#[derive(Debug, Default)]
pub struct Growth {
    /// By class, then level: what reaching it adds.
    levels: Vec<Vec<[u16; 7]>>,
    /// By class.
    caps: Vec<[u16; 7]>,
    /// By feed table, then fed item.
    feeds: Vec<Vec<Feed>>,
    mags: Vec<MagKind>,
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn stats(v: &Value) -> Option<[u16; 7]> {
    let mut out = [0; 7];
    for (o, name) in out.iter_mut().zip(STATS) {
        *o = u16::try_from(v[name].as_u64()?).ok()?;
    }
    Some(out)
}

impl Growth {
    /// None without the imported tables.
    pub fn load(content_dir: &Path) -> Result<Option<Self>, String> {
        let (Some(levels), Some(items), Some(mags)) = (
            table(content_dir, "level-table-v3.json")?,
            table(content_dir, "item-parameter-table-gc-v3.json")?,
            table(content_dir, "mag-metadata-table-v3.json")?,
        ) else {
            return Ok(None);
        };
        let read = || -> Option<Self> {
            Some(Self {
                levels: list(&levels["LevelDeltas"])
                    .map(|class| list(class).map(stats).collect())
                    .collect::<Option<_>>()?,
                caps: list(&levels["MaxStats"])
                    .map(stats)
                    .collect::<Option<_>>()?,
                feeds: list(&items["MagFeedResults"])
                    .map(|t| list(t).map(feed_row).collect())
                    .collect::<Option<_>>()?,
                mags: list(&mags["Mags"])
                    .enumerate()
                    .map(|(kind, m)| {
                        let evolution = m["EvolutionNumber"].as_u64()?;
                        let item = &items["Items"][format!("02{kind:02X}")];
                        Some(MagKind {
                            // A kind without item data is never fed.
                            feed_table: item["FeedTable"].as_u64().unwrap_or(u64::MAX) as usize,
                            blast: item["PhotonBlast"].as_u64().unwrap_or(0xFF) as u8,
                            evolution: evolution as u8,
                        })
                    })
                    .collect::<Option<_>>()?,
            })
        };
        let out = read().ok_or("level or mag tables: unexpected layout")?;
        if out.levels.len() < 12 || out.caps.len() < 12 {
            return Err("level-table-v3.json: fewer than 12 classes".into());
        }
        Ok(Some(out))
    }

    /// The character reached `level` (from 0).
    pub fn level_up(&self, c: &mut Character, level: u32) {
        let class = usize::from(c.class);
        let (Some(gains), Some(caps)) = (self.levels.get(class), self.caps.get(class)) else {
            return;
        };
        for l in c.level + 1..=level {
            let Some(gain) = gains.get(l as usize) else {
                return;
            };
            for stat in [ATP, MST, EVP, HP, DFP, ATA] {
                c.stats[stat] = (c.stats[stat] + gain[stat]).min(caps[stat]);
            }
            c.level = l;
        }
    }

    /// Feed `fed` to `mag`, whose owner has this class and section ID.
    pub fn feed(&self, mag: &mut Item, fed: &Item, class: u8, section_id: u8) {
        let row = match fed[..3] {
            [3, kind @ (0 | 1), size @ 0..=2] => usize::from(kind * 3 + size),
            [3, 6, cure @ (0 | 1)] => usize::from(6 + cure),
            [3, atomizer @ 3..=5, 0] => usize::from(5 + atomizer),
            _ => return,
        };
        let Some(kind) = self.mags.get(usize::from(mag[1])) else {
            return;
        };
        let Some(&[def, pow, dex, mind, synchro, iq]) =
            self.feeds.get(kind.feed_table).and_then(|t| t.get(row))
        else {
            return;
        };
        for (n, delta) in [def, pow, dex, mind].into_iter().enumerate() {
            let mut stats = mag_stats(mag);
            let level: u16 = stats.iter().map(|s| s / 100).sum();
            let part = (stats[n] % 100) as i16;
            let mut delta = i16::from(delta);
            if delta < 0 && -delta >= part {
                continue; // never loses a level
            }
            if level >= 200 {
                delta = delta.min(99 - part);
            }
            stats[n] = stats[n].saturating_add_signed(delta);
            mag[4 + n * 2..6 + n * 2].copy_from_slice(&stats[n].to_le_bytes());
        }
        mag[SYNCHRO] = mag[SYNCHRO].saturating_add_signed(synchro).min(120);
        mag[IQ] = mag[IQ].saturating_add_signed(iq).min(200);
        let whole = mag_stats(mag).map(|s| s / 100);
        mag[2] = whole.iter().sum::<u16>() as u8;
        let new = evolve(mag[1], kind.evolution, whole, class, section_id);
        if new != mag[1] {
            mag[1] = new;
            if let Some(kind) = self.mags.get(usize::from(new)) {
                add_blast(mag, kind.blast);
            }
        }
    }
}

fn feed_row(v: &Value) -> Option<Feed> {
    let mut out = [0; 6];
    for (o, name) in out
        .iter_mut()
        .zip(["DEF", "POW", "DEX", "MIND", "Synchro", "IQ"])
    {
        *o = i8::try_from(v[name].as_i64()?).ok()?;
    }
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn mag(kind: u8, stats: [u16; 4]) -> Item {
        let mut i = [0; 0x14];
        (i[0], i[1]) = (2, kind);
        i[2] = stats.iter().map(|s| s / 100).sum::<u16>() as u8;
        for (n, s) in stats.iter().enumerate() {
            i[4 + n * 2..6 + n * 2].copy_from_slice(&s.to_le_bytes());
        }
        i
    }

    /// Two kinds of mag, one feed table, one level.
    pub(crate) fn growth() -> Growth {
        let kind = |evolution, blast| MagKind {
            feed_table: 0,
            blast,
            evolution,
        };
        Growth {
            levels: vec![vec![[0; 7], [7, 5, 5, 3, 1, 7, 0], [6, 4, 6, 2, 1, 7, 0]]; 12],
            caps: vec![[100, 100, 100, 100, 17, 100, 100]; 12],
            feeds: vec![vec![[5, 40, -5, 0, 3, -1]; 11]],
            mags: vec![kind(0, 0xFF), kind(1, 2)],
        }
    }

    pub(crate) fn character() -> Character {
        Character {
            class: 0,
            section_id: 0,
            level: 0,
            stats: [35, 29, 45, 20, 16, 30, 10],
            hp_points: 0,
            tp_points: 0,
            materials: [0; 5],
            mag: None,
        }
    }

    #[test]
    fn stats_from_character_data() {
        let mut c = Box::new([0u8; 0x41C]);
        // A level 3 RAmarl with two HP materials.
        (c[1], c[0x3A1], c[0x364]) = (4, 11, 2);
        for (i, s) in [26u16, 29, 45, 20, 17, 59, 10].iter().enumerate() {
            c[STATS_AT + i * 2..][..2].copy_from_slice(&s.to_le_bytes());
        }
        let c = Character::new(&c);
        assert_eq!((c.level, c.stats[ATP], c.stats[LCK]), (2, 26, 10));
        assert_eq!((c.max_hp(), c.max_tp()), (44, 31), "1.85 × 22 + 4, 29 + 2");
    }

    #[test]
    fn levels_and_materials_raise_stats() {
        let mut c = character();
        growth().level_up(&mut c, 2);
        assert_eq!(c.stats, [48, 38, 56, 25, 17, 44, 10], "DFP at its limit");
        assert_eq!(c.level, 2);
        growth().level_up(&mut c, 1);
        assert_eq!(c.level, 2, "never down");
        let mut power = [0; 0x14];
        (power[0], power[1]) = (3, 0x0B);
        c.use_material(&power);
        assert_eq!(c.stats[ATP], 50);
        for kind in [6, 6, 3] {
            power[2] = kind;
            c.use_material(&power);
        }
        let used = c.materials().map(|(_, n)| n);
        assert_eq!(used, [1, 0, 1, 0, 0, 0, 2], "HP, power and two luck");
    }

    /// Bytes of a real level 6 mag: DEF 5.20, POW 1.24.
    #[test]
    fn mag_data() {
        let mut i = mag(0, [520, 124, 14, 0]);
        i[16..].copy_from_slice(&[9, 0, 9, 49]);
        let m = Mag::new(&i);
        assert_eq!((m.level(), m.synchro, m.iq), (6, 49, 9));
        assert_eq!(MAG_COLORS[usize::from(m.color)], "Orange");
        assert!(m.blasts.is_empty());
        assert_eq!(m.bonus()[..2], [("DFP", 5), ("ATP", 2)]);
    }

    #[test]
    fn photon_blasts_fill_center_right_left() {
        let mut i = mag(0, [0; 4]);
        for b in [1, 3, 1, 5, 0] {
            add_blast(&mut i, b);
        }
        assert_eq!(blasts(&i), [Some(1), Some(3), Some(5)]);
        assert_eq!(i[3], 0b11_011_001);
        assert_eq!(Mag::new(&i).blasts, ["Estlla", "Pilla", "Mylla & Youlla"]);
    }

    #[test]
    fn feeding() {
        let g = growth();
        let mut monomate = [0; 0x14];
        monomate[0] = 3;
        let mut m = mag(0, [500, 370, 104, 0]);
        g.feed(&mut m, &monomate, 0, 0);
        assert_eq!(mag_stats(&m), [505, 410, 104, 0], "DEX keeps its level");
        assert_eq!((m[SYNCHRO], m[IQ]), (3, 0));
        assert_eq!((m[1], m[2]), (1, 10), "level 10: a HUmar's becomes Varuna");
        assert_eq!(Mag::new(&m).blasts, ["Golla"]);

        let mut full = mag(1, [500, 19_580, 0, 0]);
        g.feed(&mut full, &monomate, 0, 0);
        assert_eq!(
            mag_stats(&full),
            [505, 19_599, 0, 0],
            "level 200 is the end"
        );
        let before = full;
        g.feed(&mut full, &mag(0, [0; 4]), 0, 0);
        assert_eq!(full, before, "not food");
    }

    #[test]
    fn evolutions() {
        assert_eq!(evolve(0x0D, 1, [5, 10, 10, 10], 0, 0), 0x02, "a tie");
        assert_eq!(evolve(0x01, 1, [5, 0, 0, 30], 6, 0), 0x04);
        assert_eq!(evolve(0x0E, 2, [5, 45, 0, 0], 0, 0), 0x05, "Viridia");
        assert_eq!(evolve(0x0E, 2, [5, 45, 0, 0], 0, 1), 0x06, "Greenill");
        assert_eq!(evolve(0x0E, 2, [5, 46, 0, 0], 0, 1), 0x0E, "not at 51");
        assert_eq!(evolve(0x1A, 2, [45, 0, 0, 55], 8, 1), 0x24);
        assert_eq!(evolve(0x05, 3, [5, 50, 45, 0], 0, 0), 0x39, "rare, male");
        assert_eq!(evolve(0x05, 3, [5, 50, 45, 0], 1, 0), 0x3B, "rare, female");
        assert_eq!(evolve(0x39, 4, [5, 50, 50, 0], 0, 0), 0x39);
    }

    /// The operator's own imported tables, when this checkout has them (they are never committed).
    #[test]
    fn imported_tables() {
        let content = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testing/server/content");
        let Some(g) = Growth::load(&content).unwrap() else {
            return;
        };
        let mut c = character();
        c.class = 11;
        c.stats = [18, 20, 36, 16, 13, 40, 10];
        g.level_up(&mut c, 2);
        assert_eq!(
            c.stats,
            [26, 29, 45, 20, 17, 59, 10],
            "a real level 3 RAmarl"
        );
        let mut m = mag(0, [500, 0, 0, 0]);
        let mut monomate = [0; 0x14];
        monomate[0] = 3;
        g.feed(&mut m, &monomate, 0, 0);
        assert_eq!(mag_stats(&m), [505, 40, 5, 0]);
        assert_eq!((m[SYNCHRO], m[IQ]), (3, 3));
        assert!(g.mags.iter().all(|k| k.feed_table < g.feeds.len()));
    }
}
