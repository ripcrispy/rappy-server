//! The live state of a game's map: what has been hit, defeated, opened and dropped, followed from the subcommands the
//! clients relay (newserv `ReceiveSubcommands.cc` map handlers @e37f12ab, MIT, see `LICENSES/newserv-MIT.txt`).
//! It decides whether an item drop can be real, and it is what a player joining a running quest is sent.

use crate::items::{Problem, race, suspicious};
use crate::map::{FLOORS, Layout, drop_index};
use rappy_protocol::gc_sync::{EnemyEntry, ObjectEntry, SetFlags};

/// Set flags: 2 = made, 8 = defeated, 0x10 = triggered.
const DEFEATED: u16 = 8;
/// `rt_index` of a box in a drop request.
const BOX: u8 = 0x30;
const ENEMY_ID: u16 = 0x1000;
pub const OBJECT_ID: u16 = 0x4000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Drop {
    #[default]
    None,
    /// Someone defeated or opened it and asked for its item.
    Asked,
    Dropped,
}

#[derive(Debug, Clone, Copy, Default)]
struct ObjectState {
    flags: u16,
    set_flags: u16,
    drop: Drop,
}

#[derive(Debug, Clone, Copy, Default)]
struct EnemyState {
    flags: u32,
    damage: u16,
    drop: Drop,
}

/// What an accepted drop request is for; enough to make the item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    Enemy {
        kind: &'static str,
        area: u8,
    },
    Box {
        area: u8,
    },
    /// A box whose contents the map decides: (param3, param4, param5, param6).
    SpecialBox {
        area: u8,
        contents: (f32, i32, i32, i32),
    },
}

/// A 6x60 or 6xA2 the map agrees with.
#[derive(Debug, Clone, PartialEq)]
pub struct DropRequest {
    pub source: Source,
    pub floor: u8,
    pub entity: u16,
    pub x: f32,
    pub z: f32,
    pub room: u16,
    /// The client named another kind of enemy; `source` is the map's.
    pub mismatch: Option<String>,
}

impl DropRequest {
    /// As the 6x60 a client would send the leader.
    pub fn encode(&self) -> Vec<u8> {
        let (kind, area) = match self.source {
            Source::Enemy { kind, area } => (drop_index(kind).unwrap_or(0), area),
            Source::Box { area } | Source::SpecialBox { area, .. } => (BOX, area),
        };
        let mut p = vec![0x60, 6, 0, 0, self.floor, kind];
        p.extend_from_slice(&self.entity.to_le_bytes());
        p.extend_from_slice(&self.x.to_le_bytes());
        p.extend_from_slice(&self.z.to_le_bytes());
        p.extend_from_slice(&self.room.to_le_bytes());
        p.extend_from_slice(&[0, 0, area, 0, 0, 0]);
        p
    }

    /// The 6x5F that makes `item` appear for this request.
    pub fn answer(&self, item: &crate::items::Item) -> Vec<u8> {
        let source = match self.source {
            Source::Enemy { .. } => 1,
            _ => 2,
        };
        let mut p = vec![0x5F, 0x0B, 0, 0, self.floor, source];
        p.extend_from_slice(&self.entity.to_le_bytes());
        p.extend_from_slice(&self.x.to_le_bytes());
        p.extend_from_slice(&self.z.to_le_bytes());
        p.extend_from_slice(&[0; 4]); // room, drop number
        p.extend_from_slice(item);
        p.extend_from_slice(&[0; 4]);
        p
    }
}

#[derive(Debug)]
pub struct MapState {
    layout: Layout,
    ultimate: bool,
    objects: Vec<ObjectState>,
    enemies: Vec<EnemyState>,
    /// Per enemy set.
    sets: Vec<u16>,
    events: Vec<u16>,
    switches: [[u8; 0x20]; FLOORS],
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

impl MapState {
    pub fn new(layout: Layout, difficulty: u8) -> Self {
        Self {
            ultimate: difficulty == 3,
            objects: vec![ObjectState::default(); layout.objects.len()],
            enemies: vec![EnemyState::default(); layout.enemies.len()],
            sets: vec![0; layout.sets.len()],
            events: vec![0; layout.events.len()],
            switches: [[0; 0x20]; FLOORS],
            layout,
        }
    }

    /// Back to the start (a Challenge stage retried).
    pub fn reset(&mut self) {
        let layout = std::mem::replace(
            &mut self.layout,
            Layout {
                objects: Vec::new(),
                enemies: Vec::new(),
                sets: Vec::new(),
                events: Vec::new(),
                areas: [0; FLOORS],
            },
        );
        *self = Self::new(layout, if self.ultimate { 3 } else { 0 });
    }

    /// (enemies defeated, enemies in all) for the console: set heads only.
    pub fn progress(&self) -> (usize, usize) {
        let real = |i: usize| !matches!(self.layout.enemies[i].kind, "NON_ENEMY_NPC" | "UNKNOWN");
        let heads = self.layout.sets.iter().zip(&self.sets);
        let (mut done, mut all) = (0, 0);
        for (_, flags) in heads.filter(|(head, _)| real(**head)) {
            all += 1;
            done += usize::from(flags & DEFEATED != 0);
        }
        (done, all)
    }

    /// Follow one relayed subcommand (already checked by `gc_subcmd`). `private` ones change nothing on other clients'
    /// maps, so only drops are looked at there.
    pub fn apply(&mut self, sub: &[u8], private: bool) -> Result<Option<DropRequest>, Problem> {
        match sub[0] {
            0x60 | 0xA2 => return self.request(sub).map(Some),
            0x5F => self.dropped(sub)?,
            _ if private => {}
            // A malformed or out-of-range update changes nothing; the clients ignore it too.
            _ => {
                let _ = self.update(sub);
            }
        }
        Ok(None)
    }

    fn update(&mut self, sub: &[u8]) -> Option<()> {
        let id = u16_at(sub, 2)?;
        match sub[0] {
            0x05 => {
                let on = sub.get(0x0B)? & 1 != 0;
                self.switch(usize::from(*sub.get(0x0A)?), u16_at(sub, 8)?, on)?;
            }
            0x0A => {
                let index = usize::from(u16_at(sub, 4)?);
                // The game flags are the one big-endian field here on GC.
                let mut flags = u32_at(sub, 8)?.swap_bytes();
                if flags & 0xD000_0000 != 0 {
                    return None;
                }
                let e = self.enemies.get_mut(index)?;
                if self.ultimate {
                    flags = (flags & !0x3F) | (e.flags & 0x3F);
                }
                let damage = u16_at(sub, 6)?;
                (e.flags, e.damage) = (flags, damage);
                if let Some(real) = self.layout.enemies[index].alias_of {
                    (self.enemies[real].flags, self.enemies[real].damage) = (flags, damage);
                }
            }
            0x0B | 0x86 | 0x91 => {
                self.objects.get_mut(u32_at(sub, 8)? as usize)?.flags = u32_at(sub, 4)? as u16;
                if sub[0] == 0x91 && *sub.get(0x12)? == 1 {
                    self.switch(usize::from(*sub.get(0x13)?), u16_at(sub, 0x10)?, true)?;
                }
            }
            0x67 => {
                let (floor, event) = (u32_at(sub, 4)?, u32_at(sub, 8)?);
                for (e, flags) in self.layout.events.iter().zip(&mut self.events) {
                    if u32::from(e.floor) == floor && e.id == event {
                        *flags |= 4;
                    }
                }
            }
            0x76 => {
                let flags = u16_at(sub, 6)?;
                if id >= OBJECT_ID {
                    self.objects.get_mut(usize::from(id - OBJECT_ID))?.set_flags |= flags;
                } else if id >= ENEMY_ID {
                    let set = self.layout.enemies.get(usize::from(id - ENEMY_ID))?.set;
                    self.sets[set] |= flags;
                    self.wave_changed(set);
                }
            }
            0x93 => {
                let on = *sub.get(8)? == 1;
                self.switch(usize::from(u16_at(sub, 4)?), u16_at(sub, 6)?, on)?;
            }
            0x9C if self.ultimate => {
                let index = usize::from(id.checked_sub(ENEMY_ID)?);
                let flags = u32_at(sub, 4)?;
                if flags & !0x3F == 0 {
                    self.enemies.get_mut(index)?.flags |= flags;
                    if let Some(real) = self.layout.enemies[index].alias_of {
                        self.enemies[real].flags |= flags;
                    }
                }
            }
            _ => {}
        }
        Some(())
    }

    fn switch(&mut self, floor: usize, number: u16, on: bool) -> Option<()> {
        let byte = self
            .switches
            .get_mut(floor)?
            .get_mut(usize::from(number >> 3))?;
        let mask = 0x80 >> (number & 7);
        if on {
            *byte |= mask;
        } else {
            *byte &= !mask;
        }
        Some(())
    }

    /// 0x05 from a switch: unlock the closed doors that need this and other switches (newserv
    /// `door_states_for_switch_flag`). Returns their indexes and new flags.
    pub fn open_doors(&mut self, sub: &[u8]) -> Vec<(u16, u16)> {
        let &[0x05, _, lo, hi, _, _, _, _, number, 0, floor, on, ..] = sub else {
            return Vec::new();
        };
        // 0xFFFF: a script, not a switch.
        if on & 1 == 0 || (lo, hi) == (0xFF, 0xFF) {
            return Vec::new();
        }
        let mut opened = Vec::new();
        for (i, (o, state)) in (0..).zip(self.layout.objects.iter().zip(&mut self.objects)) {
            let switches = match o.kind {
                0x01AB | 0x01C0 | 0x0202 | 0x0221 | 0x0222 => o.param5.clamp(0, 4),
                0x00C1 | 0x0100 => 4 - o.param5.clamp(0, 4),
                0x014A => 4,
                0x014B => 2,
                _ => 0,
            };
            let own = o.param4..o.param4.saturating_add(switches);
            if o.floor == floor
                && switches > 1
                && (0..=0xFF).contains(&o.param4)
                && own.contains(&i32::from(number))
                && state.flags & 1 == 0
            {
                state.flags |= 1;
                opened.push((i, state.flags));
            }
        }
        opened
    }

    /// When every enemy of a wave is defeated its events are finished, and what they open or wake up changes too.
    fn wave_changed(&mut self, set: usize) {
        let l = &self.layout;
        let of = |s: usize| {
            let e = &l.enemies[l.sets[s]];
            (e.floor, e.room, e.wave)
        };
        let wave = of(set);
        if (0..self.sets.len()).any(|s| of(s) == wave && self.sets[s] & DEFEATED == 0) {
            return;
        }
        for (event, flags) in l.events.iter().zip(&mut self.events) {
            if (event.floor, event.room, event.wave) != wave {
                continue;
            }
            *flags = (*flags | 0x18) & !4;
            let a = &event.actions;
            let mut at = 0;
            while let Some(&op) = a.get(at) {
                let args = u16_at(a, at + 1).zip(u16_at(a, at + 3));
                match (op, args) {
                    (0x08, Some((room, group))) => {
                        for (o, state) in l.objects.iter().zip(&mut self.objects) {
                            let named = (o.floor, o.room, o.group) == (event.floor, room, group);
                            if named && state.set_flags & 0x0A == 0 {
                                state.set_flags |= 0x10;
                            }
                        }
                    }
                    (0x09 | 0x0D, Some((room, wave))) => {
                        for (s, flags) in self.sets.iter_mut().enumerate() {
                            if of(s) == (event.floor, room, wave) && *flags & 0x0A == 0 {
                                *flags |= 2;
                            }
                        }
                    }
                    _ => {}
                }
                at += match op {
                    0x00 => 1,
                    0x0A | 0x0B => 3,
                    0x08 | 0x09 | 0x0C => 5,
                    _ => break,
                };
            }
        }
    }

    /// A request for the item of an enemy or box.
    fn request(&mut self, sub: &[u8]) -> Result<DropRequest, Problem> {
        let short = || suspicious("a drop request is too short");
        let float = |at| u32_at(sub, at).map(f32::from_bits).ok_or_else(short);
        let (floor, kind) = (
            *sub.get(4).ok_or_else(short)?,
            *sub.get(5).ok_or_else(short)?,
        );
        let entity = u16_at(sub, 6).ok_or_else(short)?;
        let index = usize::from(entity);
        let mut mismatch = None;
        let (source, drop, on_floor) = if kind == BOX {
            let o = self.layout.objects.get(index).ok_or_else(|| {
                suspicious(format!(
                    "asked for the item of box {index:#x}, which is not on the map"
                ))
            })?;
            let area = self.layout.areas[usize::from(o.floor)];
            let special = matches!(o.kind, 0x92 | 0x161) && o.param1 <= 0.0;
            let source = if special {
                Source::SpecialBox {
                    area,
                    contents: (o.param3, o.param4, o.param5, o.param6),
                }
            } else {
                Source::Box { area }
            };
            (source, &mut self.objects[index].drop, o.floor)
        } else {
            let e = self.layout.enemies.get(index).ok_or_else(|| {
                suspicious(format!(
                    "asked for the item of enemy {index:#x}, which is not on the map"
                ))
            })?;
            let real = e.alias_of.unwrap_or(index);
            let e = &self.layout.enemies[real];
            let name = match (e.kind, kind) {
                ("BULCLAW", 0x27) => "BULK",
                ("DARK_GUNNER", 0x23) => "DEATH_GUNNER",
                (k, _) => k,
            };
            if drop_index(name) != Some(kind) {
                mismatch = Some(format!(
                    "asked for the item of enemy kind {kind:#04x}, but enemy {index:#x} is a {name}"
                ));
            }
            let area = self.layout.areas[usize::from(e.floor)];
            (
                Source::Enemy { kind: name, area },
                &mut self.enemies[real].drop,
                e.floor,
            )
        };
        if on_floor != floor {
            return Err(suspicious(format!(
                "asked for an item on floor {floor}, but its enemy or box is on floor {on_floor}"
            )));
        }
        if *drop != Drop::None {
            return Err(race("that enemy or box was already asked for its item"));
        }
        let request = DropRequest {
            source,
            floor,
            entity,
            x: float(8)?,
            z: float(0x0C)?,
            room: u16_at(sub, 0x10).ok_or_else(short)?,
            mismatch,
        };
        *drop = Drop::Asked;
        Ok(request)
    }

    /// An item the leader's client says an enemy or box dropped: something must have asked for it, once.
    fn dropped(&mut self, sub: &[u8]) -> Result<(), Problem> {
        let short = || suspicious("a drop is too short");
        let source = *sub.get(5).ok_or_else(short)?;
        let index = usize::from(u16_at(sub, 6).ok_or_else(short)?);
        let drop = if source == 2 {
            self.objects.get_mut(index).map(|o| &mut o.drop)
        } else {
            let real = self
                .layout
                .enemies
                .get(index)
                .map(|e| e.alias_of.unwrap_or(index));
            real.map(|r| &mut self.enemies[r].drop)
        };
        match drop {
            Some(d) if *d == Drop::Asked => {
                *d = Drop::Dropped;
                Ok(())
            }
            Some(Drop::Dropped) => Err(suspicious(format!(
                "a second item from {} {index:#x}",
                if source == 2 { "box" } else { "enemy" }
            ))),
            _ => Err(suspicious(format!(
                "an item from {} {index:#x}, which nobody defeated or opened",
                if source == 2 { "box" } else { "enemy" }
            ))),
        }
    }

    /// A quest flag was set by a player on `floor`: Dark Falz and Olga Flow announce their defeat that way, and no
    /// client asks for their item, so the server does (newserv `on_set_quest_flag`).
    pub fn final_boss_drop(&mut self, floor: u8, flag: u16, normal: bool) -> Option<DropRequest> {
        let area = *self.layout.areas.get(usize::from(floor))?;
        let (kind, x, z) = match (area, flag) {
            (0x0E, 0x35) if normal => ("DARK_FALZ_2", -58.0, 31.0),
            (0x0E, 0x37) if !normal => ("DARK_FALZ_3", 10160.0, 0.0),
            (0x1F, 0x57) => ("OLGA_FLOW_2", -9999.0, 0.0),
            _ => return None,
        };
        let mut enemies = self.layout.enemies.iter();
        let at =
            enemies.position(|e| e.floor == floor && e.kind == kind && e.alias_of.is_none())?;
        if self.enemies[at].drop != Drop::None {
            return None;
        }
        self.enemies[at].drop = Drop::Asked;
        Some(DropRequest {
            source: Source::Enemy { kind, area },
            floor,
            entity: at as u16,
            x,
            z,
            room: 2,
            mismatch: None,
        })
    }

    /// Everything a joining client needs to build the same map: enemies, objects, and set/event/switch flags.
    pub fn sync(&self) -> (Vec<EnemyEntry>, Vec<ObjectEntry>, SetFlags) {
        let enemies = self
            .enemies
            .iter()
            .enumerate()
            .map(|(i, e)| EnemyEntry {
                flags: e.flags,
                damage: e.damage,
                dropped: e.drop != Drop::None,
                index: i as u16,
            })
            .collect();
        let objects = self
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| ObjectEntry {
                flags: o.flags,
                dropped: o.drop != Drop::None,
                index: i as u16,
            })
            .collect();
        let flags = SetFlags {
            objects: self.objects.iter().map(|o| o.set_flags).collect(),
            enemies: self.sets.clone(),
            events: self.events.clone(),
            switches: self.switches.concat(),
        };
        (enemies, objects, flags)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::tests::small;

    fn state() -> MapState {
        // Booma (0), Rag Rappy (1), Bulclaw (2) + 4 claws.
        MapState::new(small(&[(0x44, 0), (0x41, 0), (0xA7, 0)]), 0)
    }

    #[test]
    fn one_switch_opens_doors_for_several() {
        let mut layout = small(&[]);
        // A cave door with switches 8-10 (4 - 1).
        (layout.objects[1].kind, layout.objects[1].param4) = (0xC1, 8);
        layout.objects[1].param5 = 1;
        let mut m = MapState::new(layout, 0);
        let switch = |number, floor, on| [5, 3, 1, 0x40, 0, 0, 0, 0, number, 0, floor, on];
        for other in [switch(11, 1, 1), switch(9, 2, 1), switch(9, 1, 0)] {
            assert!(m.open_doors(&other).is_empty());
        }
        let mut script = switch(9, 1, 1);
        script[2..4].fill(0xFF);
        assert!(m.open_doors(&script).is_empty());
        assert_eq!(m.open_doors(&switch(10, 1, 1)), [(1, 1)]);
        assert!(m.open_doors(&switch(9, 1, 1)).is_empty(), "open already");
        assert_eq!(m.sync().1[1].flags, 1);

        // A door for one player is the game's own business.
        let mut layout = small(&[]);
        (layout.objects[1].kind, layout.objects[1].param4) = (0xC1, 8);
        layout.objects[1].param5 = 3;
        let mut m = MapState::new(layout, 0);
        assert!(m.open_doors(&switch(8, 1, 1)).is_empty());
    }

    fn request(kind: u8, entity: u16) -> Vec<u8> {
        let mut s = vec![0u8; 0x18];
        (s[0], s[1], s[4], s[5]) = (0x60, 6, 1, kind);
        s[6..8].copy_from_slice(&entity.to_le_bytes());
        s
    }

    fn drop(source: u8, entity: u16) -> Vec<u8> {
        let mut s = vec![0u8; 0x2C];
        (s[0], s[1], s[4], s[5]) = (0x5F, 11, 1, source);
        s[6..8].copy_from_slice(&entity.to_le_bytes());
        s
    }

    fn set_flags(id: u16, flags: u16) -> Vec<u8> {
        let mut s = vec![0x76, 2, 0, 0, 1, 0, 0, 0];
        s[2..4].copy_from_slice(&id.to_le_bytes());
        s[6..8].copy_from_slice(&flags.to_le_bytes());
        s
    }

    #[test]
    fn each_enemy_and_box_drops_once_and_only_if_asked() {
        let mut m = state();
        assert!(
            !m.apply(&drop(1, 0), false).unwrap_err().race,
            "nobody asked"
        );
        let r = m.apply(&request(0x09, 0), true).unwrap().unwrap();
        assert_eq!(
            r.source,
            Source::Enemy {
                kind: "BOOMA",
                area: 1
            }
        );
        assert!(m.apply(&request(0x09, 0), true).unwrap_err().race);
        m.apply(&drop(1, 0), false).unwrap();
        let twice = m.apply(&drop(1, 0), false).unwrap_err();
        assert!(!twice.race && twice.reason.contains("second item"));

        let wrong = m.apply(&request(0x02, 1), true).unwrap().unwrap();
        assert!(wrong.mismatch.unwrap().contains("RAG_RAPPY"));
        assert_eq!(r.encode()[..8], request(0x09, 0)[..8]);
        assert_eq!(r.answer(&[7; 0x14]).len(), 0x2C);
        m.apply(&request(0x27, 2), true).unwrap(); // a Bulclaw without its claws
        assert!(m.apply(&request(0x09, 99), true).is_err());

        let plain = m.apply(&request(BOX, 0), true).unwrap().unwrap();
        assert_eq!(plain.source, Source::Box { area: 1 });
        let special = m.apply(&request(BOX, 1), true).unwrap().unwrap();
        assert!(matches!(special.source, Source::SpecialBox { .. }));
        m.apply(&drop(2, 1), false).unwrap();
        assert!(m.apply(&drop(2, 7), false).is_err());
        assert!(m.apply(&request(0x09, 0)[..8], true).is_err(), "too short");
    }

    #[test]
    fn a_defeated_wave_finishes_its_event() {
        let mut m = state();
        m.apply(
            &[0x67, 4, 0, 0, 1, 0, 0, 0, 0x65, 0, 0, 0, 0, 0, 0, 0],
            false,
        )
        .unwrap();
        assert_eq!(m.events, [4]);
        m.apply(&set_flags(0x1000, 8), false).unwrap();
        m.apply(&set_flags(0x1001, 8), false).unwrap();
        assert_eq!(m.events, [4], "the Bulclaw is still there");
        m.apply(&set_flags(0x1004, 8), false).unwrap(); // a claw stands for its whole set
        assert_eq!(m.events, [0x18]);
        assert_eq!(
            m.objects[0].set_flags, 0x10,
            "the event made the boxes appear"
        );
        assert_eq!(m.progress(), (3, 3));
        m.reset();
        assert_eq!((m.events[0], m.progress()), (0, (0, 3)));
    }

    #[test]
    fn switches_and_damage_are_followed() {
        let mut m = state();
        m.apply(&[0x05, 3, 0, 0, 0, 0, 0, 0, 9, 0, 1, 1], false)
            .unwrap();
        assert_eq!(m.switches[1][1], 0x40);
        m.apply(&[0x05, 3, 0, 0, 0, 0, 0, 0, 9, 0, 1, 0], false)
            .unwrap();
        assert_eq!(m.switches[1][1], 0);
        m.apply(&[0x0A, 3, 0, 0x10, 0, 0, 50, 0, 0, 0, 8, 0], false)
            .unwrap();
        assert_eq!((m.enemies[0].damage, m.enemies[0].flags), (50, 0x800));
        m.apply(&[0x05, 3, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 1], false)
            .unwrap();
    }
}
