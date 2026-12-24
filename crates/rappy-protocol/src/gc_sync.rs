//! The state of a running game as a joining GameCube client receives it: enemies (6x6B), objects (6x6C), floor items
//! (6x6D) and set, event and switch flags (6x6E), each BC0-compressed in a 0x6D packet; quest flags (6x75) and the
//! other players (6x70). Layouts and compression from newserv `CommandFormats.hh`, `SendCommands.cc`, `Map.hh` and
//! `Compression.cc` @e37f12ab (MIT, see `LICENSES/newserv-MIT.txt`).

use crate::header::{HEADER_LEN, MAX_PACKET, packet};
use std::collections::HashMap;

/// 0x6D: a private command that may be longer than a 0x62.
const CMD_PRIVATE_LONG: u8 = 0x6D;
const SYNC_HEADER: usize = 0x10;
/// Size of a 6x70 on GC.
pub const PLAYER_LEN: usize = 0x494;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnemyEntry {
    pub index: u16,
    /// As in 6x0A, read as a little-endian number.
    pub flags: u32,
    pub damage: u16,
    pub dropped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectEntry {
    pub index: u16,
    pub flags: u16,
    pub dropped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetFlags {
    pub objects: Vec<u16>,
    /// One per enemy set, not per enemy.
    pub enemies: Vec<u16>,
    pub events: Vec<u16>,
    /// 0x12 floors of 0x20 bytes.
    pub switches: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloorItem {
    pub floor: u8,
    pub x: f32,
    pub z: f32,
    pub item: [u8; 0x14],
}

/// BC0: a control byte for every 8 steps (lowest bit first); 1 = a literal byte, 0 = 3-18 bytes copied from a 4 KB
/// ring that output fills from position 0xFEE.
pub fn bc0_compress(data: &[u8]) -> Vec<u8> {
    const RING_START: usize = 0xFEE;
    const REACH: usize = 0xFED;
    let mut out = Vec::new();
    // Where each three bytes were last seen; enough for the long runs these tables are made of.
    let mut seen: HashMap<[u8; 3], usize> = HashMap::new();
    let (mut at, mut control, mut step) = (0, 0, 8);
    while at < data.len() {
        if step == 8 {
            (control, step) = (out.len(), 0);
            out.push(0);
        }
        let key = |i: usize| -> Option<[u8; 3]> { data.get(i..i + 3)?.try_into().ok() };
        let from = key(at)
            .and_then(|k| seen.get(&k).copied())
            .filter(|&f| at - f <= REACH);
        let len = from.map_or(1, |f| {
            (0..18.min(data.len() - at))
                .take_while(|&i| data[f + i] == data[at + i])
                .count()
        });
        match from {
            Some(f) if len >= 3 => {
                let ring = (RING_START + f) & 0xFFF;
                out.push(ring as u8);
                out.push(((ring >> 4) & 0xF0) as u8 | (len - 3) as u8);
            }
            _ => {
                out[control] |= 1 << step;
                out.push(data[at]);
            }
        }
        let taken = if from.is_some() && len >= 3 { len } else { 1 };
        for i in at..at + taken {
            if let Some(k) = key(i) {
                seen.insert(k, i);
            }
        }
        at += taken;
        step += 1;
    }
    out
}

/// Unpack BC0 data; None if it gives more than `max` bytes. Like the game, drops a copy step that is cut off
/// (pso-decomp `Lzss::decode`).
pub fn bc0_decompress(coded: &[u8], max: usize) -> Option<Vec<u8>> {
    const RING_START: usize = 0xFEE;
    let mut ring = [0u8; 0x1000];
    let mut out = Vec::new();
    let mut put = |ring: &mut [u8; 0x1000], byte| {
        ring[(RING_START + out.len()) & 0xFFF] = byte;
        out.push(byte);
        out.len() <= max
    };
    let mut rest = coded.iter().map(|&b| usize::from(b));
    'all: while let Some(control) = rest.next() {
        for bit in 0..8 {
            let Some(a) = rest.next() else { break 'all };
            if control >> bit & 1 != 0 {
                if !put(&mut ring, a as u8) {
                    return None;
                }
                continue;
            }
            let Some(b) = rest.next() else { break 'all };
            let from = a | (b << 4 & 0xF00);
            for i in 0..(b & 0xF) + 3 {
                let byte = ring[(from + i) & 0xFFF];
                if !put(&mut ring, byte) {
                    return None;
                }
            }
        }
    }
    Some(out)
}

/// A compressed 6x6B-6x6E for client `to`; None if it does not fit one packet.
fn sync(to: u8, subcommand: u8, data: &[u8]) -> Option<Vec<u8>> {
    let compressed = bc0_compress(data);
    let size = (SYNC_HEADER + compressed.len()).next_multiple_of(4);
    if size + HEADER_LEN > usize::from(MAX_PACKET) {
        return None;
    }
    let mut p = Vec::with_capacity(size);
    p.extend_from_slice(&[subcommand, 0, 0, 0]);
    for n in [size, data.len(), compressed.len()] {
        p.extend_from_slice(&(n as u32).to_le_bytes());
    }
    p.extend_from_slice(&compressed);
    Some(packet(CMD_PRIVATE_LONG, to, &p))
}

pub fn enemies(to: u8, entries: &[EnemyEntry]) -> Option<Vec<u8>> {
    let mut d = Vec::with_capacity(entries.len() * 0x0C);
    for e in entries {
        let drop_id = if e.dropped { 0xFFFF } else { 0xCA0 + e.index };
        d.extend_from_slice(&e.flags.to_le_bytes());
        d.extend_from_slice(&drop_id.to_le_bytes());
        d.extend_from_slice(&e.damage.to_le_bytes());
        d.extend_from_slice(&[0; 4]); // buffs
    }
    sync(to, 0x6B, &d)
}

pub fn objects(to: u8, entries: &[ObjectEntry]) -> Option<Vec<u8>> {
    let mut d = Vec::with_capacity(entries.len() * 4);
    for e in entries {
        let drop_id = if e.dropped { 0xFFFF } else { 0x100 + e.index };
        d.extend_from_slice(&e.flags.to_le_bytes());
        d.extend_from_slice(&drop_id.to_le_bytes());
    }
    sync(to, 0x6C, &d)
}

/// Floor items (6x6D). Floors 0x0F and up do not fit its counts and follow as single 6x5D drops, and so does what lies
/// on a floor beyond the 50 items the game itself keeps there: the joiner's game does not limit a 6x6D.
pub fn items(to: u8, next_ids: [u32; 4], items: &[FloorItem]) -> Option<Vec<Vec<u8>>> {
    const COUNTED_FLOORS: usize = 0x0F;
    const FLOOR_ITEMS: u32 = 50;
    let id = |i: &FloorItem| u32::from_le_bytes([i.item[12], i.item[13], i.item[14], i.item[15]]);
    let mut sorted: Vec<&FloorItem> = items.iter().collect();
    // By ID within a floor: the client finds items by binary search.
    sorted.sort_by_key(|i| (i.floor, id(i)));
    let mut drops = [0u16; 16];
    let mut counts = [0u32; COUNTED_FLOORS];
    let mut list = Vec::new();
    let mut late = Vec::new();
    for i in sorted {
        let floor = usize::from(i.floor);
        let mut pos = i.x.to_le_bytes().to_vec();
        pos.extend_from_slice(&i.z.to_le_bytes());
        if floor >= COUNTED_FLOORS || counts[floor] == FLOOR_ITEMS {
            late.extend_from_slice(&[0x5D, 0x0A, 0, 0, i.floor, 0, 0, 0]);
            late.extend_from_slice(&pos);
            late.extend_from_slice(&i.item);
            late.extend_from_slice(&[0; 4]);
            continue;
        }
        counts[floor] += 1;
        let number = if floor == 0 {
            0xFFFF
        } else {
            drops[floor - 1] += 1;
            drops[floor - 1] - 1
        };
        list.extend_from_slice(&[i.floor, 0, 0xFF, 0xFF]);
        list.extend_from_slice(&pos);
        list.extend_from_slice(&[0, 0]); // room
        list.extend_from_slice(&number.to_le_bytes());
        list.extend_from_slice(&i.item);
    }
    let mut d: Vec<u8> = drops.iter().flat_map(|n| n.to_le_bytes()).collect();
    // Only four players exist; the client fills the other eight in the same way.
    for client in 0..12u32 {
        let next = next_ids.get(client as usize).copied();
        d.extend_from_slice(&next.unwrap_or(0x0001_0000 + (client << 21)).to_le_bytes());
    }
    d.extend(counts.iter().flat_map(|n| n.to_le_bytes()));
    d.extend_from_slice(&list);
    let mut out = vec![sync(to, 0x6D, &d)?];
    // Whole 0x28-byte commands per packet.
    for part in late.chunks(0x28 * 100) {
        out.push(packet(CMD_PRIVATE_LONG, to, part));
    }
    Some(out)
}

pub fn set_flags(to: u8, f: &SetFlags) -> Option<Vec<u8>> {
    let words = |v: &[u16]| -> Vec<u8> { v.iter().flat_map(|n| n.to_le_bytes()).collect() };
    let entity_size = 0x10 + 2 * (f.objects.len() + f.enemies.len());
    let event_size = 2 * f.events.len();
    let mut d = Vec::new();
    for n in [
        entity_size + event_size + f.switches.len(),
        entity_size,
        event_size,
        f.switches.len(),
    ] {
        d.extend_from_slice(&u16::try_from(n).ok()?.to_le_bytes());
    }
    for n in [
        0x10,
        f.objects.len(),
        0x10 + 2 * f.objects.len(),
        f.enemies.len(),
    ] {
        d.extend_from_slice(&(n as u32).to_le_bytes());
    }
    d.extend_from_slice(&words(&f.objects));
    d.extend_from_slice(&words(&f.enemies));
    d.extend_from_slice(&words(&f.events));
    d.extend_from_slice(&f.switches);
    sync(to, 0x6E, &d)
}

/// Quest flags that changed during the game: (difficulty, flag, set), as 6x75 commands.
pub fn quest_flags(to: u8, flags: impl Iterator<Item = (u8, u16, bool)>) -> Vec<Vec<u8>> {
    let mut d = Vec::new();
    for (difficulty, flag, set) in flags {
        d.extend_from_slice(&[0x75, 3, 0, 0]);
        for n in [flag, u16::from(!set), u16::from(difficulty), 0] {
            d.extend_from_slice(&n.to_le_bytes());
        }
    }
    d.chunks(0x0C * 100)
        .map(|part| packet(CMD_PRIVATE_LONG, to, part))
        .collect()
}

/// Name and visual config in a 6x70 (newserv `G_SyncPlayerDispAndInventory_GC_6x70`).
const PLAYER_LOOKS: usize = 0xD0;
const PLAYER_NAME_COLOR: usize = 0xE8;
const PLAYER_CLASS: usize = PLAYER_LOOKS + 0x31;
const PLAYER_TECH_LEVELS: usize = 0xBC;
const PLAYER_ITEMS: usize = 0x148;

/// Clean the looks and technique levels in every 6x70 of a payload that passed `gc_subcmd::check`, as at login, and
/// give it the name colour it may have (`gc_char::allowed_name_color`). Other commands are left alone.
pub fn clean_players(payload: &mut [u8], moderator: bool) {
    let mut rest = payload;
    while rest.len() >= 8 {
        let len = match rest[1] {
            0 => u32::from_le_bytes(rest[4..8].try_into().expect("4 bytes")) as usize,
            words => usize::from(words) * 4,
        };
        let len = len.clamp(4, rest.len());
        let (sub, tail) = rest.split_at_mut(len);
        clean_player(sub, moderator);
        rest = tail;
    }
}

fn clean_player(sub: &mut [u8], moderator: bool) {
    if sub.len() == PLAYER_LEN && sub[0] == 0x70 {
        let looks = &mut sub[PLAYER_LOOKS..PLAYER_LOOKS + crate::gc_char::LOOKS_LEN];
        crate::gc_char::clean_looks(looks.try_into().expect("0x50 bytes"));
        let class = sub[PLAYER_CLASS];
        crate::gc_char::clean_techniques(sub, class, PLAYER_TECH_LEVELS, PLAYER_ITEMS);
        let at = &mut sub[PLAYER_NAME_COLOR..PLAYER_NAME_COLOR + 4];
        let own = u32::from_le_bytes(at.try_into().expect("4 bytes"));
        at.copy_from_slice(&crate::gc_char::allowed_name_color(own, moderator).to_le_bytes());
    }
}

/// A player's own 6x70, sent again to `to` with who and where the server knows them to be. None unless `original`
/// is a GameCube 6x70.
pub fn player(
    to: u8,
    original: &[u8],
    client_id: u8,
    guild_card: u32,
    floor: u32,
) -> Option<Vec<u8>> {
    if original.len() != PLAYER_LEN || original[0] != 0x70 {
        return None;
    }
    let mut p = original.to_vec();
    p[2..4].copy_from_slice(&[client_id, 0]);
    p[8..10].copy_from_slice(&[client_id, 0]);
    p[0x70..0x74].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    p[0x74..0x78].copy_from_slice(&guild_card.to_le_bytes());
    p[0xB4..0xB8].copy_from_slice(&floor.to_le_bytes());
    p[0x490..0x494].copy_from_slice(&floor.to_le_bytes());
    Some(packet(CMD_PRIVATE_LONG, to, &p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unpack(p: &[u8], subcommand: u8) -> Vec<u8> {
        let n = |at: usize| u32::from_le_bytes(p[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!((p[0], p[4], p[5]), (0x6D, subcommand, 0));
        assert_eq!(n(8), p.len() - 4);
        let d = bc0_decompress(&p[0x14..0x14 + n(0x10)], 0x10000).unwrap();
        assert_eq!(d.len(), n(0x0C));
        d
    }

    #[test]
    fn compression_round_trips() {
        let mut noise = Vec::new();
        let mut x = 1u32;
        for i in 0..20_000u32 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            noise.push(if i % 3 == 0 { (x >> 24) as u8 & 3 } else { 0 });
        }
        for data in [
            &[][..],
            &[7],
            &[1, 2],
            &[0; 5000],
            &noise,
            b"abcabcabcabcabcd",
        ] {
            let coded = bc0_compress(data);
            assert_eq!(bc0_decompress(&coded, data.len()).unwrap(), data);
            if !data.is_empty() {
                assert_eq!(bc0_decompress(&coded, data.len() - 1), None);
            }
        }
        let cut_off = bc0_decompress(&[0, 0, 0x0F, 0], 100);
        assert_eq!(cut_off, Some(vec![0; 18]));
    }

    #[test]
    fn the_largest_map_fits_a_packet() {
        let all: Vec<EnemyEntry> = (0..0xB50)
            .map(|index| EnemyEntry {
                index,
                flags: if index % 3 == 0 { 0x800 } else { 0 },
                damage: index % 7 * 100,
                dropped: index % 3 == 0,
            })
            .collect();
        let d = unpack(&enemies(1, &all).unwrap(), 0x6B);
        assert_eq!(d.len(), 0xB50 * 0x0C);
        assert_eq!(d[0x0C + 4..0x0C + 6], 0xCA1u16.to_le_bytes());
        assert_eq!(d[4..6], [0xFF, 0xFF]);
    }

    #[test]
    fn items_and_flags_layout() {
        let item = |id: u8, floor| {
            let mut item = [0; 0x14];
            item[12] = id;
            FloorItem {
                floor,
                x: 1.0,
                z: 2.0,
                item,
            }
        };
        let p = items(2, [5, 6, 7, 8], &[item(9, 1), item(3, 1), item(1, 0x10)]).unwrap();
        assert_eq!(p.len(), 2, "floor 0x10 follows on its own");
        assert_eq!((p[1][4], p[1][8]), (0x5D, 0x10));
        let d = unpack(&p[0], 0x6D);
        assert_eq!(d.len(), 0x8C + 2 * 0x24);
        assert_eq!((d[0], d[0x20], d[0x54]), (2, 5, 2));
        assert_eq!(
            (d[0x8C], d[0x8C + 0x10 + 12], d[0x8C + 0x24 + 0x0E]),
            (1, 3, 1)
        );

        let many: Vec<FloorItem> = (0..60).map(|id| item(id, 1)).collect();
        let p = items(2, [0; 4], &many).unwrap();
        assert_eq!(unpack(&p[0], 0x6D).len(), 0x8C + 50 * 0x24);
        assert_eq!(p[1].len(), 4 + 10 * 0x28, "the rest one by one");

        let f = SetFlags {
            objects: vec![1, 2],
            enemies: vec![3],
            events: vec![4],
            switches: vec![0; 0x240],
        };
        let d = unpack(&set_flags(0, &f).unwrap(), 0x6E);
        assert_eq!(d[..8], [0x58, 2, 0x16, 0, 2, 0, 0x40, 2]);
        assert_eq!(d[0x18..0x20], [1, 0, 2, 0, 3, 0, 4, 0]);
        assert_eq!(player(0, &[0x70; 8], 0, 0, 0), None);

        let mut p = vec![0u8; PLAYER_LEN];
        p[0] = 0x70;
        p[4..8].copy_from_slice(&(PLAYER_LEN as u32).to_le_bytes());
        p[0xE8..0xEC].copy_from_slice(&0xFFFF_8000u32.to_le_bytes());
        clean_players(&mut p, false);
        assert_eq!(p[0xE8..0xEC], [0xFF; 4], "nobody else is orange");
        clean_players(&mut p, true);
        assert_eq!(p[0xE8..0xEC], [0, 0x80, 0xFF, 0xFF]);
        let mut other = vec![0x60; PLAYER_LEN];
        clean_players(&mut other, true);
        assert_eq!(other, vec![0x60; PLAYER_LEN]);
    }

    #[test]
    fn technique_levels_in_player_data_are_limited() {
        let mut p = vec![0u8; PLAYER_LEN];
        p[0] = 0x70;
        p[4..8].copy_from_slice(&(PLAYER_LEN as u32).to_le_bytes());
        p[PLAYER_CLASS] = 1; // HUnewearl: Foie to 20 (19 here), no Grants
        let second = PLAYER_ITEMS + 0x1C + 2;
        (p[0xBC], p[PLAYER_ITEMS + 2]) = (14, 5); // Foie 20: fine
        (p[0xBD], p[second]) = (14, 15); // Gifoie 30: too high
        p[0xBC + 9] = 0; // Grants
        p[0xBC + 19] = 77; // no technique
        clean_players(&mut p, false);
        assert_eq!((p[0xBC], p[PLAYER_ITEMS + 2]), (14, 5));
        assert_eq!((p[0xBD], p[second]), (14, 5));
        assert_eq!(p[0xBC + 9], 0xFF);
        assert_eq!(p[0xBC + 19], 77);
    }

    #[test]
    fn looks_in_player_data_are_cleaned_wherever_it_is() {
        let mut p = vec![0x11u8; PLAYER_LEN];
        p[..4].copy_from_slice(&[0x70, 0, 0, 0]);
        p[4..8].copy_from_slice(&(PLAYER_LEN as u32).to_le_bytes());
        p[PLAYER_CLASS] = 99;
        p[PLAYER_TECH_LEVELS..PLAYER_TECH_LEVELS + 19].fill(0xFF);
        for t in 0..19 {
            p[PLAYER_ITEMS + t * 0x1C + 2] = 0;
        }
        p[PLAYER_LOOKS + 0x38..PLAYER_LOOKS + 0x3A].fill(0xFF); // costume
        let mut payload = vec![0x05, 3, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]; // another subcommand first
        payload.extend_from_slice(&p);
        clean_players(&mut payload, false);
        assert_eq!(payload[..12], [0x05, 3, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
        let cleaned = &payload[12..];
        let looks = PLAYER_LOOKS..PLAYER_LOOKS + crate::gc_char::LOOKS_LEN;
        assert_eq!(cleaned[PLAYER_LOOKS + 0x31], 0, "HUmar");
        assert_eq!(cleaned[PLAYER_LOOKS + 0x38], (0xFFFF % 0x12) as u8);
        assert_eq!(cleaned[..looks.start], p[..looks.start]);
        assert_eq!(cleaned[looks.end..], p[looks.end..]);
    }
}
