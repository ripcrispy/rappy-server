//! Sanitising GameCube character data (`TPlyCharData`, 0x41C bytes from 0x61/0x98) before the server copies it into
//! other players' join packets (0x64/0x65/0x67/0x68).
//!
//! Appearance limits follow newserv `PlayerSubordinates.hh` `enforce_lobby_join_limits_for_version` for V3 clients and
//! `StaticGameData.cc` `class_flags_for_class` (@e37f12ab, MIT, see `LICENSES/newserv-MIT.txt`). Our additions, where
//! newserv does not check: inventory count bound, unused item slots zeroed (except a technique's extra byte), NPC classes (12–18) and section ids ≥ 10
//! replaced, non-finite body proportions zeroed. Item contents are not checked (that needs the game's item tables).
//!
//! Technique levels are brought within the class caps of pso-decomp `PlayerClassParams.cpp`
//! `class_technique_cap_table` (@5a79d15c, MIT, see `LICENSES/pso-decomp-MIT.txt`), the table the Rappy client checks
//! every received record against (it drops the session on an over-cap level). A level is stored split, as the game's
//! `split_capped_value` writes it: up to 14 in the technique byte, the rest in byte 2 of the inventory item with the
//! same index (newserv `extension_data1`); 0xFF = not learned.
//!
//! Layout (all little-endian on the wire; Rappy `join-lobby-character-data-commands.md` + newserv):
//! inventory @0x000 (`num_items` u8, then 30 × 0x1C items @0x004), display data @0x34C: stats (0x24), visual
//! config @0x370 (name[16], then the shared part @0x380), config @0x3C0, technique levels @0x408.

use crate::gc_lobby::CharData;

const MAX_ITEMS: usize = 30;
const ITEM_LEN: usize = 0x1C;
const ITEMS_AT: usize = 0x004;

const NAME_AT: usize = 0x370;
/// newserv clears name bytes after 0x0C (`name.clear_after_bytes(0x0C)`).
const NAME_KEEP: usize = 0x0C;
const VIS: usize = 0x380;
pub(crate) const NAME_COLOR: usize = VIS + 0x08;
const NAME_COLOR_CHECKSUM: usize = VIS + 0x1C;
const SECTION_ID: usize = VIS + 0x20;
const CHAR_CLASS: usize = VIS + 0x21;
const VERSION: usize = VIS + 0x23;
const CLASS_FLAGS: usize = VIS + 0x24;
const COSTUME: usize = VIS + 0x28; // then skin, face, head, hair (u16 each)
const PROPORTIONS: [usize; 2] = [VIS + 0x38, VIS + 0x3C];

/// Player classes 0–11 (HUmar … RAmarl): class flags (newserv `class_flags_for_class`).
const CLASS_FLAGS_BY_CLASS: [u32; 12] = [
    0x25, 0x2A, 0x31, 0x45, 0x51, 0x52, 0x86, 0x89, 0x8A, 0x32, 0x85, 0x46,
];
/// Per-class maxima for costume, skin, face, head, hair (newserv `v3_v4_class_maxes`, first 12 rows).
const CLASS_MAXES: [[u16; 5]; 12] = [
    [0x12, 0x04, 0x05, 0x00, 0x0A],
    [0x12, 0x04, 0x05, 0x00, 0x0A],
    [0x00, 0x19, 0x00, 0x05, 0x00],
    [0x12, 0x04, 0x05, 0x00, 0x0A],
    [0x00, 0x19, 0x00, 0x05, 0x00],
    [0x00, 0x19, 0x00, 0x05, 0x00],
    [0x12, 0x04, 0x05, 0x00, 0x0A],
    [0x12, 0x04, 0x05, 0x00, 0x0A],
    [0x12, 0x04, 0x05, 0x00, 0x0A],
    [0x00, 0x19, 0x00, 0x05, 0x00],
    [0x12, 0x04, 0x05, 0x00, 0x0A],
    [0x12, 0x04, 0x05, 0x00, 0x0A],
];

const TECH_LEVELS: usize = 0x408;
const TECH_COUNT: usize = 19;
const NOT_LEARNED: u8 = 0xFF;
const N: u8 = NOT_LEARNED; // the class cannot learn it
/// Highest technique level (0-based) per class and technique (Foie … Megid; pso-decomp `class_technique_cap_table`).
const TECH_CAPS: [[u8; TECH_COUNT]; 12] = [
    [
        14, 14, 14, 14, 14, 14, 14, 14, 14, N, N, 14, 14, N, 14, 14, 4, N, N,
    ], // HUmar
    [
        19, 19, 19, 19, 19, 19, 19, 19, 19, N, 19, 19, 19, 19, 19, 19, 6, N, N,
    ], // HUnewearl
    [N; TECH_COUNT], // HUcast
    [
        14, 14, 14, 14, 14, 14, 14, 14, 14, N, 14, N, N, 14, 14, 14, 4, N, N,
    ], // RAmar
    [N; TECH_COUNT], // RAcast
    [N; TECH_COUNT], // RAcaseal
    [
        29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 6, 29, 29,
    ], // FOmarl
    [
        29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 6, 29, 29,
    ], // FOnewm
    [
        29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 6, 29, 29,
    ], // FOnewearl
    [N; TECH_COUNT], // HUcaseal
    [
        29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 29, 6, 29, 29,
    ], // FOmar
    [
        19, 19, 19, 19, 19, 19, 19, 19, 19, N, 19, 19, 19, 19, 19, 19, 6, N, N,
    ], // RAmarl
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidCharacter {
    /// `num_items` larger than the 30-slot inventory: no real client sends this.
    TooManyItems(u8),
}

/// Meseta carried: the last field of the stats at 0x34C (newserv `PlayerStats`).
pub fn meseta(c: &CharData) -> u32 {
    u32::from_le_bytes(c[0x36C..0x370].try_into().expect("4 bytes"))
}

/// A Challenge time in seconds: the low half XORed with a mask in the high half, which has 4 to 12 bits set
/// (newserv `decrypt_challenge_time`). None if it is empty or not one.
pub fn challenge_time(raw: u32) -> Option<u16> {
    let mask = (raw >> 16) as u16;
    (4..=12)
        .contains(&mask.count_ones())
        .then_some(mask ^ raw as u16)
        .filter(|&t| t != 0 && t != 0xFFFF)
}

/// The 0x14-byte item data of each inventory item (`num_items` of them; each 0x1C slot is present u16, unknown u16,
/// flags u32, then the item: newserv `PlayerInventoryItem`). The caller has sanitized `c`, so `num_items` is at most 30.
pub fn inventory_items(c: &CharData) -> Vec<[u8; 0x14]> {
    (0..usize::from(c[0]).min(30))
        .map(|slot| {
            let at = ITEMS_AT + slot * ITEM_LEN + 8;
            c[at..at + 0x14].try_into().expect("0x14 bytes")
        })
        .collect()
}

/// What the character wears (item flag 8 = equipped: newserv `PlayerInventoryItem`), as places in `inventory_items`.
pub fn equipped(c: &CharData) -> Vec<usize> {
    (0..usize::from(c[0]).min(MAX_ITEMS))
        .filter(|slot| c[ITEMS_AT + slot * ITEM_LEN + 4] & 8 != 0)
        .collect()
}

/// Name colour (ARGB) of a moderator, near the orange of lobby arrow 7.
pub const MODERATOR_NAME_COLOR: u32 = 0xFFFF_8000;

/// The name colour other players see: orange for a moderator, and nothing like it for anyone else.
pub fn shown_name_color(c: &CharData, moderator: bool) -> u32 {
    let own = u32::from_le_bytes(c[NAME_COLOR..NAME_COLOR + 4].try_into().expect("4 bytes"));
    allowed_name_color(own, moderator)
}

/// `shown_name_color` for a colour that is not in character data (6x70).
pub fn allowed_name_color(own: u32, moderator: bool) -> u32 {
    let [b, g, r, _] = own.to_le_bytes();
    if moderator {
        MODERATOR_NAME_COLOR
    } else if r >= 0xC0 && (0x40..=0xC0).contains(&g) && b < 0x60 {
        0xFFFF_FFFF
    } else {
        own
    }
}

/// The fourth byte of these item slots counts the power, mind, evade, def and luck materials used, even with no item
/// in them (newserv `PlayerInventory.hh`).
const MATERIAL_SLOTS: std::ops::Range<usize> = 8..13;

/// Power, mind, evade, def and luck materials used.
pub fn materials(c: &CharData) -> [u8; 5] {
    std::array::from_fn(|i| c[ITEMS_AT + (MATERIAL_SLOTS.start + i) * ITEM_LEN + 3])
}

/// The name and visual config: also in the middle of a 6x70.
pub(crate) const LOOKS_LEN: usize = 0x50;

/// Bring a name and visual config (class, costume, colours, body) within what the game can show.
pub(crate) fn clean_looks(c: &mut [u8; LOOKS_LEN]) {
    c[NAME_KEEP..0x10].fill(0);

    if c[SECTION_ID - NAME_AT] >= 10 {
        c[SECTION_ID - NAME_AT] = 0;
    }
    if usize::from(c[CHAR_CLASS - NAME_AT]) >= CLASS_FLAGS_BY_CLASS.len() {
        c[CHAR_CLASS - NAME_AT] = 0; // NPC/invalid class → HUmar
    }
    let class = usize::from(c[CHAR_CLASS - NAME_AT]);
    c[VERSION - NAME_AT] = c[VERSION - NAME_AT].min(3);
    c[CLASS_FLAGS - NAME_AT..CLASS_FLAGS - NAME_AT + 4]
        .copy_from_slice(&CLASS_FLAGS_BY_CLASS[class].to_le_bytes());
    for (i, &max) in CLASS_MAXES[class].iter().enumerate() {
        let at = COSTUME - NAME_AT + i * 2;
        let v = u16::from_le_bytes([c[at], c[at + 1]]);
        let v = if max == 0 { 0 } else { v % max };
        c[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }
    if c[NAME_COLOR - NAME_AT..NAME_COLOR - NAME_AT + 4] == [0; 4] {
        c[NAME_COLOR - NAME_AT..NAME_COLOR - NAME_AT + 4].copy_from_slice(&[0xFF; 4]);
    }
    c[NAME_COLOR_CHECKSUM - NAME_AT..NAME_COLOR_CHECKSUM - NAME_AT + 4].fill(0);
    for at in PROPORTIONS.map(|at| at - NAME_AT) {
        let f = f32::from_le_bytes(c[at..at + 4].try_into().expect("4 bytes"));
        if !f.is_finite() {
            c[at..at + 4].copy_from_slice(&0f32.to_le_bytes());
        }
    }
}

/// Bring technique levels within the caps of `class` (0–11: `clean_looks` first). In `c`, the levels start at `levels`
/// and the inventory items at `items`.
pub(crate) fn clean_techniques(c: &mut [u8], class: u8, levels: usize, items: usize) {
    for (t, &cap) in TECH_CAPS[usize::from(class)].iter().enumerate() {
        let extra_at = items + t * ITEM_LEN + 2;
        let (level, extra) = (c[levels + t], c[extra_at]);
        let new = if cap == NOT_LEARNED || level == NOT_LEARNED {
            (NOT_LEARNED, 0) // an extra byte here would turn "not learned" into a level (the client adds with wrap)
        } else if u16::from(level) + u16::from(extra) > u16::from(cap) {
            (cap.min(14), cap.saturating_sub(14))
        } else {
            (level, extra)
        };
        (c[levels + t], c[extra_at]) = new;
    }
}

/// Make a character safe to show to other clients. Errors mean the data cannot come from a real client.
pub fn sanitize(c: &mut CharData) -> Result<(), InvalidCharacter> {
    let n = c[0];
    if usize::from(n) > MAX_ITEMS {
        return Err(InvalidCharacter::TooManyItems(n));
    }
    for slot in usize::from(n)..MAX_ITEMS {
        let at = ITEMS_AT + slot * ITEM_LEN;
        let extra = c[at + 2]; // holds technique `slot`'s levels above 14 even with no item; checked below
        let materials = c[at + 3];
        c[at..at + ITEM_LEN].fill(0);
        if slot < TECH_COUNT {
            c[at + 2] = extra;
        }
        if MATERIAL_SLOTS.contains(&slot) {
            c[at + 3] = materials;
        }
    }

    clean_looks(
        (&mut c[NAME_AT..NAME_AT + LOOKS_LEN])
            .try_into()
            .expect("0x50 bytes"),
    );
    let class = c[CHAR_CLASS];
    clean_techniques(c, class, TECH_LEVELS, ITEMS_AT);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orange_names_are_for_moderators() {
        for own in [0xFFFF_FFFF, 0xFF80_C0FF, 0xFFFF_0000, 0xFFFF_8000] {
            assert_eq!(allowed_name_color(own, true), MODERATOR_NAME_COLOR);
        }
        for orange in [0xFFFF_8000, 0xFFFF_A500, 0x00F0_7010, 0xFFFF_AE35] {
            assert_eq!(allowed_name_color(orange, false), 0xFFFF_FFFF, "{orange:X}");
        }
        for other in [0xFFFF_FFFF, 0xFF80_C0FF, 0xFFFF_0000, 0xFFFF_FF00] {
            assert_eq!(allowed_name_color(other, false), other);
        }
    }

    fn u16_at(c: &CharData, at: usize) -> u16 {
        u16::from_le_bytes([c[at], c[at + 1]])
    }

    /// A plausible FOnewearl (class 8).
    fn sample() -> Box<CharData> {
        let mut c = Box::new([0u8; 0x41C]);
        c[0] = 2;
        c[ITEMS_AT..ITEMS_AT + 2 * ITEM_LEN].fill(0x11);
        c[TECH_LEVELS..TECH_LEVELS + 20].fill(NOT_LEARNED);
        (c[TECH_LEVELS], c[ITEMS_AT + 2]) = (14, 5); // Foie level 20 (19 = 14 + 5)
        c[ITEMS_AT + ITEM_LEN + 2] = 0; // Gifoie not learned: no extra
        c[NAME_AT..NAME_AT + 7].copy_from_slice(b"\tEALICE");
        c[NAME_COLOR..NAME_COLOR + 4].copy_from_slice(&0xFF80_C0FFu32.to_le_bytes());
        c[SECTION_ID] = 4;
        c[CHAR_CLASS] = 8;
        c[VERSION] = 3;
        c[CLASS_FLAGS..CLASS_FLAGS + 4].copy_from_slice(&0x8Au32.to_le_bytes());
        c[COSTUME..COSTUME + 10].copy_from_slice(&[3, 0, 1, 0, 2, 0, 0, 0, 7, 0]);
        c[PROPORTIONS[0]..PROPORTIONS[0] + 4].copy_from_slice(&0.5f32.to_le_bytes());
        c
    }

    #[test]
    fn challenge_times() {
        assert_eq!(challenge_time(0x00FF_00FF ^ 754), Some(754));
        assert_eq!(challenge_time(0), None);
        assert_eq!(challenge_time(0x0007_0007 ^ 754), None, "three mask bits");
    }

    #[test]
    fn equipped_items_are_found() {
        let mut c = sample(); // two items
        c[ITEMS_AT + 4] = 0x44;
        c[ITEMS_AT + ITEM_LEN + 4] = 0x4C;
        c[ITEMS_AT + 2 * ITEM_LEN + 4] = 0x4C; // no such item
        assert_eq!(equipped(&c), [1]);
    }

    #[test]
    fn a_valid_character_is_unchanged() {
        let original = sample();
        let mut c = original.clone();
        sanitize(&mut c).unwrap();
        assert_eq!(c, original);
    }

    #[test]
    fn hostile_appearance_is_brought_into_range() {
        let mut c = sample();
        c[CHAR_CLASS] = 15; // NPC class
        c[SECTION_ID] = 200;
        c[VERSION] = 9;
        c[COSTUME..COSTUME + 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
        c[NAME_COLOR..NAME_COLOR + 4].fill(0);
        c[NAME_COLOR_CHECKSUM] = 0x55;
        c[NAME_AT + 0x0C..NAME_AT + 0x10].fill(b'X');
        c[PROPORTIONS[1]..PROPORTIONS[1] + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        sanitize(&mut c).unwrap();
        assert_eq!((c[CHAR_CLASS], c[SECTION_ID], c[VERSION]), (0, 0, 3));
        assert_eq!(
            &c[CLASS_FLAGS..CLASS_FLAGS + 4],
            &0x25u32.to_le_bytes(),
            "HUmar flags"
        );
        assert_eq!(u16_at(&c, COSTUME), 0xFFFF % 0x12);
        assert_eq!(&c[NAME_COLOR..NAME_COLOR + 4], &[0xFF; 4]);
        assert_eq!(c[NAME_COLOR_CHECKSUM], 0);
        assert!(c[NAME_AT + 0x0C..NAME_AT + 0x10].iter().all(|&b| b == 0));
        assert_eq!(
            f32::from_le_bytes(c[PROPORTIONS[1]..PROPORTIONS[1] + 4].try_into().unwrap()),
            0.0
        );
    }

    #[test]
    fn androids_have_no_costume_or_hair() {
        let mut c = sample();
        c[CHAR_CLASS] = 2; // HUcast
        sanitize(&mut c).unwrap();
        assert_eq!((u16_at(&c, COSTUME), u16_at(&c, COSTUME + 8)), (0, 0));
        assert_eq!(u16_at(&c, COSTUME + 2), 1, "skin kept: 1 < 0x19");
    }

    #[test]
    fn inventory_count_is_bounded_and_unused_slots_cleared() {
        let mut c = sample();
        c[ITEMS_AT + 5 * ITEM_LEN] = 0xEE; // garbage in slot 5, beyond num_items
        sanitize(&mut c).unwrap();
        assert_eq!(c[ITEMS_AT + 5 * ITEM_LEN], 0);
        assert_eq!(c[ITEMS_AT], 0x11, "used slots kept");
        c[0] = 31;
        assert_eq!(sanitize(&mut c), Err(InvalidCharacter::TooManyItems(31)));
    }

    /// Level as the client reads it: technique byte + extra byte, wrapping.
    fn tech(c: &CharData, t: usize) -> u8 {
        c[TECH_LEVELS + t].wrapping_add(c[ITEMS_AT + t * ITEM_LEN + 2])
    }

    #[test]
    fn technique_levels_are_brought_within_the_class_caps() {
        let mut c = sample(); // FOnewearl: 29, Anti 6
        c[TECH_LEVELS + 16] = 9; // Anti over 6
        (c[TECH_LEVELS + 1], c[ITEMS_AT + ITEM_LEN + 2]) = (14, 40); // Gifoie 54 over 29
        c[TECH_LEVELS + 19] = 77; // byte 19: no technique, left alone
        (c[TECH_LEVELS + 6], c[ITEMS_AT + 6 * ITEM_LEN + 2]) = (14, 10); // Zonde 24, extra in an empty slot
        sanitize(&mut c).unwrap();
        assert_eq!(tech(&c, 0), 19, "within the cap: kept");
        assert_eq!(
            (c[TECH_LEVELS + 16], c[ITEMS_AT + 16 * ITEM_LEN + 2]),
            (6, 0)
        );
        assert_eq!((c[TECH_LEVELS + 1], c[ITEMS_AT + ITEM_LEN + 2]), (14, 15));
        assert_eq!(c[TECH_LEVELS + 19], 77);
        assert_eq!(
            tech(&c, 6),
            24,
            "extra byte kept although slot 6 holds no item"
        );

        let mut c = sample();
        c[CHAR_CLASS] = 0; // HUmar: Foie 14, no Grants
        c[TECH_LEVELS + 9] = 3;
        sanitize(&mut c).unwrap();
        assert_eq!((c[TECH_LEVELS], c[ITEMS_AT + 2]), (14, 0));
        assert_eq!(c[TECH_LEVELS + 9], NOT_LEARNED);

        let mut c = sample();
        c[CHAR_CLASS] = 2; // HUcast: no techniques at all
        sanitize(&mut c).unwrap();
        assert!((0..TECH_COUNT).all(|t| tech(&c, t) == NOT_LEARNED));
    }

    #[test]
    fn sanitising_is_idempotent_on_random_input() {
        let mut x: u32 = 0xC0FF_EE11;
        for _ in 0..500 {
            let mut c = Box::new([0u8; 0x41C]);
            for b in c.iter_mut() {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                *b = x as u8;
            }
            c[0] %= 31;
            sanitize(&mut c).unwrap();
            let class = usize::from(c[CHAR_CLASS]);
            for (t, &cap) in TECH_CAPS[class].iter().enumerate() {
                let level = tech(&c, t);
                assert!(level == NOT_LEARNED || (cap != NOT_LEARNED && level <= cap));
            }
            let once = c.clone();
            sanitize(&mut c).unwrap();
            assert_eq!(c, once);
        }
    }
}
