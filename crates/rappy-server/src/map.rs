//! What is on each floor of a game: every object, enemy and wave event in the order the clients number them (slice 2
//! of map and item tracking, TD-35). Free-play floors come from the imported map files (`game_data`), quest floors
//! from the quest's `.dat`. Ported from newserv `Map.cc` @e37f12ab (MIT, see `LICENSES/newserv-MIT.txt`): set tables,
//! section layouts, random (Challenge) enemies, enemy numbering and the rare enemy roll.

use rappy_protocol::cipher::V2Cipher;
use std::collections::HashMap;
use std::path::Path;

pub const FLOORS: usize = 0x12;
/// Largest decompressed quest map; real ones are far smaller.
const QUEST_MAP_MAX: usize = 4 << 20;
/// Bounds what a hostile or broken map can make the server hold. Boss maps need about 0x400.
const ENTITIES_MAX: usize = 0x4000;

/// One enemy or object of the map as the files list it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Object {
    pub floor: u8,
    pub kind: u16,
    pub group: u16,
    pub room: u16,
    /// Drop settings of a specialised box: three floats, three integers.
    pub param1: f32,
    pub param3: f32,
    pub param4: i32,
    pub param5: i32,
    pub param6: i32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct EnemySet {
    kind: u16,
    children: u16,
    room: u16,
    wave: u16,
    param2: f32,
    param6: i16,
    param7: i16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub floor: u8,
    pub id: u32,
    pub room: u16,
    pub wave: u16,
    /// What happens once the wave is defeated (newserv `disassemble_action_stream`).
    pub actions: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enemy {
    pub floor: u8,
    /// newserv's `EnemyType` name, as the drop tables use it.
    pub kind: &'static str,
    pub room: u16,
    pub wave: u16,
    /// Index into `Layout::sets` of the set this enemy belongs to.
    pub set: usize,
    /// First enemy of its set; the others are its children.
    pub head: bool,
    /// Another body of the same boss.
    pub alias_of: Option<usize>,
}

#[derive(Debug, Clone, Default)]
struct RawFloor {
    objects: Vec<Object>,
    enemies: Vec<EnemySet>,
    events: Vec<Event>,
    random: Option<Random>,
}

/// Undecided enemies of a Challenge quest floor: the clients pick them with the game's random seed.
#[derive(Debug, Clone, Default)]
struct Random {
    events: Vec<RandomEvent>,
    rooms: Vec<(u16, u16)>,
    definitions: Vec<Definition>,
    weights: Vec<(u8, u8, u8)>,
}

#[derive(Debug, Clone, Default)]
struct RandomEvent {
    id: u32,
    room: u16,
    wave: u16,
    delay: (u16, u16),
    enemies: (u8, u8),
    max_waves: u16,
    actions: Vec<u8>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Definition {
    index: u16,
    children: (u16, u16),
    param2: f32,
    param6: i16,
    param7: i16,
}

/// Map files as read, before the game's seed decides random enemies and rares.
#[derive(Debug, Clone)]
pub struct RawMap {
    floors: Vec<RawFloor>,
    /// Which area each floor shows (0-0x11 Episode I, 0x12-0x23 Episode II).
    pub areas: [u8; FLOORS],
}

/// A game's map: entities in the clients' numbering.
#[derive(Debug, Clone)]
pub struct Layout {
    pub objects: Vec<Object>,
    pub enemies: Vec<Enemy>,
    /// Enemy index of each set's head.
    pub sets: Vec<usize>,
    pub events: Vec<Event>,
    pub areas: [u8; FLOORS],
}

/// What the numbering and the rare roll depend on.
#[derive(Debug, Clone, Copy)]
pub struct Params {
    pub episode: u8,
    pub difficulty: u8,
    pub event: u8,
    pub seed: u32,
}

pub fn default_areas(episode: u8) -> [u8; FLOORS] {
    let first = if episode == 2 { 0x12 } else { 0 };
    std::array::from_fn(|f| first + f as u8)
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}
fn float(b: &[u8], at: usize) -> Option<f32> {
    le32(b, at).map(f32::from_bits)
}

fn objects(floor: u8, data: &[u8]) -> Result<Vec<Object>, String> {
    if !data.len().is_multiple_of(0x44) {
        return Err("object list size is not a multiple of its entry size".into());
    }
    let read = |e: &[u8]| {
        Some(Object {
            floor,
            kind: le16(e, 0)?,
            group: le16(e, 0x0A)?,
            room: le16(e, 0x0C)?,
            param1: float(e, 0x28)?,
            param3: float(e, 0x30)?,
            param4: le32(e, 0x34)? as i32,
            param5: le32(e, 0x38)? as i32,
            param6: le32(e, 0x3C)? as i32,
        })
    };
    Ok(data
        .as_chunks::<0x44>()
        .0
        .iter()
        .filter_map(|c| read(c))
        .collect())
}

fn enemies(data: &[u8]) -> Result<Vec<EnemySet>, String> {
    if !data.len().is_multiple_of(0x48) {
        return Err("enemy list size is not a multiple of its entry size".into());
    }
    let read = |e: &[u8]| {
        Some(EnemySet {
            kind: le16(e, 0)?,
            children: le16(e, 6)?,
            room: le16(e, 0x0C)?,
            wave: le16(e, 0x0E)?,
            param2: float(e, 0x30)?,
            param6: le16(e, 0x40)? as i16,
            param7: le16(e, 0x42)? as i16,
        })
    };
    Ok(data
        .as_chunks::<0x48>()
        .0
        .iter()
        .filter_map(|c| read(c))
        .collect())
}

/// An events section: fixed events, or (`evt2`) random ones.
fn events(floor: u8, data: &[u8]) -> Result<(Vec<Event>, Option<Vec<RandomEvent>>), String> {
    let short = || String::from("event list is cut short");
    let actions_at = le32(data, 0).ok_or_else(short)? as usize;
    let entries_at = le32(data, 4).ok_or_else(short)? as usize;
    let count = le32(data, 8).ok_or_else(short)? as usize;
    let random = be32(data, 12).ok_or_else(short)? == 0x6576_7432; // "evt2"
    let len = if random { 0x18 } else { 0x14 };
    let entries = count
        .checked_mul(len)
        .and_then(|n| data.get(entries_at..entries_at.checked_add(n)?))
        .ok_or_else(short)?;
    let stream = data.get(actions_at..).ok_or_else(short)?;
    let actions = |at: usize| stream.get(at..).map(actions_of).unwrap_or_default();
    if random {
        let read = |e: &[u8]| {
            Some(RandomEvent {
                id: le32(e, 0)?,
                room: le16(e, 8)?,
                wave: le16(e, 0x0A)?,
                delay: (le16(e, 0x0C)?, le16(e, 0x0E)?),
                enemies: (e[0x10], e[0x11]),
                max_waves: le16(e, 0x12)?,
                actions: actions(le32(e, 0x14)? as usize),
            })
        };
        return Ok((
            Vec::new(),
            Some(entries.chunks_exact(len).filter_map(read).collect()),
        ));
    }
    let read = |e: &[u8]| {
        Some(Event {
            floor,
            id: le32(e, 0)?,
            room: le16(e, 8)?,
            wave: le16(e, 0x0A)?,
            actions: actions(le32(e, 0x10)? as usize),
        })
    };
    Ok((entries.chunks_exact(len).filter_map(read).collect(), None))
}

/// The part of an action stream one event runs: up to and including its stop.
fn actions_of(stream: &[u8]) -> Vec<u8> {
    let mut at = 0;
    while let Some(&op) = stream.get(at) {
        at += match op {
            0x00 => 1,
            0x08 | 0x09 | 0x0C => 5,
            0x0A | 0x0B => 3,
            0x0D => {
                at += 5;
                break;
            }
            _ => {
                at += 1;
                break;
            }
        };
    }
    stream[..at.min(stream.len())].to_vec()
}

impl RawMap {
    fn empty(areas: [u8; FLOORS]) -> Self {
        Self {
            floors: vec![RawFloor::default(); FLOORS],
            areas,
        }
    }

    /// A quest's `.dat` (still PRS-compressed), with the areas its script assigns to floors.
    pub fn from_quest(dat: &[u8], areas: [u8; FLOORS]) -> Result<Self, String> {
        let data = rappy_protocol::prs::decompress(dat, QUEST_MAP_MAX)
            .map_err(|e| format!("does not decompress: {e:?}"))?;
        let mut map = Self::empty(areas);
        let mut random_rooms: HashMap<usize, Vec<(u16, u16)>> = HashMap::new();
        let mut random_defs = HashMap::new();
        let mut random_events = HashMap::new();
        let mut at = 0;
        while at < data.len() {
            let short = || String::from("section is cut short");
            let kind = le32(&data, at).ok_or_else(short)?;
            let section = le32(&data, at + 4).ok_or_else(short)? as usize;
            let floor = le32(&data, at + 8).ok_or_else(short)? as usize;
            let len = le32(&data, at + 12).ok_or_else(short)? as usize;
            if kind == 0 && section == 0 {
                break;
            }
            if section < 0x10 || floor >= FLOORS {
                return Err(format!("invalid section at {at:#x}"));
            }
            at += 0x10;
            let body = data
                .get(at..at.checked_add(len).ok_or_else(short)?)
                .ok_or_else(short)?;
            at += len;
            let f = &mut map.floors[floor];
            match kind {
                1 => f.objects = objects(floor as u8, body)?,
                2 => f.enemies = enemies(body)?,
                3 => {
                    let (fixed, random) = events(floor as u8, body)?;
                    f.events = fixed;
                    if let Some(r) = random {
                        random_events.insert(floor, r);
                    }
                }
                4 => {
                    random_rooms.insert(floor, random_locations(body).ok_or_else(short)?);
                }
                5 => {
                    random_defs.insert(floor, random_definitions(body).ok_or_else(short)?);
                }
                _ => return Err(format!("unknown section type {kind}")),
            }
        }
        for (floor, events) in random_events {
            let (Some(rooms), Some((definitions, weights))) =
                (random_rooms.remove(&floor), random_defs.remove(&floor))
            else {
                return Err("random enemies without their locations or definitions".into());
            };
            map.floors[floor].random = Some(Random {
                events,
                rooms,
                definitions,
                weights,
            });
        }
        Ok(map)
    }

    /// Number everything as the clients of a game with these settings do.
    pub fn layout(&self, p: Params) -> Result<Layout, String> {
        let mut l = Layout {
            objects: Vec::new(),
            enemies: Vec::new(),
            sets: Vec::new(),
            events: Vec::new(),
            areas: self.areas,
        };
        let mut dice = RandomState::new(p.seed);
        for (floor, f) in self.floors.iter().enumerate() {
            l.objects.extend_from_slice(&f.objects);
            let drawn;
            let (enemies, events) = match &f.random {
                None => (&f.enemies, &f.events),
                Some(r) => {
                    drawn = dice.draw(floor as u8, r)?;
                    (&drawn.0, &drawn.1)
                }
            };
            for e in enemies {
                add_enemies(&mut l, floor as u8, self.areas[floor], e);
                if l.enemies.len() > ENTITIES_MAX {
                    return Err("too many enemies".into());
                }
            }
            l.events.extend_from_slice(events);
        }
        if l.objects.len() > ENTITIES_MAX {
            return Err("too many objects".into());
        }
        for (i, e) in l.enemies.iter_mut().enumerate() {
            e.kind = decide_kind(e.kind, i, p);
        }
        Ok(l)
    }
}

/// Rooms of a random-locations section: (room, number of places). The places themselves are not needed.
fn random_locations(b: &[u8]) -> Option<Vec<(u16, u16)>> {
    let at = le32(b, 0)? as usize;
    let count = le32(b, 8)? as usize;
    let rows = b.get(at..at.checked_add(count.checked_mul(8)?)?)?;
    rows.as_chunks::<8>()
        .0
        .iter()
        .map(|r| Some((le16(r, 0)?, le16(r, 2)?)))
        .collect()
}

type Definitions = (Vec<Definition>, Vec<(u8, u8, u8)>);

fn random_definitions(b: &[u8]) -> Option<Definitions> {
    let table = |at: usize, count: usize, len: usize| {
        let (at, count) = (le32(b, at)? as usize, le32(b, count)? as usize);
        b.get(at..at.checked_add(count.checked_mul(len)?)?)
    };
    let definitions = table(0, 8, 0x20)?
        .as_chunks::<0x20>()
        .0
        .iter()
        .map(|e| {
            Some(Definition {
                index: le16(e, 0x18)?,
                children: (le16(e, 0x1C)?, le16(e, 0x1E)?),
                param2: float(e, 4)?,
                param7: le16(e, 0x14)? as i16,
                param6: le16(e, 0x16)? as i16,
            })
        })
        .collect::<Option<_>>()?;
    let weights = table(4, 12, 4)?
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| (w[0], w[1], w[2]))
        .collect();
    Some((definitions, weights))
}

/// The client's random enemy placement (newserv `MapFile::RandomState`, `materialize_random_sections`).
struct RandomState {
    random: V2Cipher,
    places: V2Cipher,
}

/// newserv `RAND_ENEMY_BASE_TYPES`; 0xE0 really is in the client's list twice.
const RANDOM_KINDS: [u16; 41] = [
    0x44, 0x43, 0x41, 0x42, 0x40, 0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x80, 0x81, 0x82, 0x83, 0x84,
    0x85, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9,
    0xDA, 0xDB, 0xDC, 0xDD, 0xDE, 0xDF, 0xE0, 0xE0, 0xE1,
];

impl RandomState {
    fn new(seed: u32) -> Self {
        Self {
            random: V2Cipher::new(seed),
            places: V2Cipher::new(0),
        }
    }

    /// `f32` on purpose: the client rounds the same way.
    fn between(&mut self, min: usize, max: usize) -> usize {
        let v = (max + 1) as f32 * self.random.next_word() as f32 / 4_294_967_296.0;
        (v.floor() as usize).max(min)
    }

    fn draw(&mut self, floor: u8, r: &Random) -> Result<(Vec<EnemySet>, Vec<Event>), String> {
        let total: usize = r.weights.iter().map(|w| usize::from(w.2)).sum();
        let (mut sets, mut events) = (Vec::new(), Vec::new());
        for source in &r.events {
            let waves = self.between(1, usize::from(source.max_waves));
            let mut wave = u32::from(source.wave);
            let mut id = source.id;
            for left in (0..waves).rev() {
                let count =
                    self.between(usize::from(source.enemies.0), usize::from(source.enemies.1));
                // The shuffle of places draws from its own sequence, so skipping its result changes nothing here.
                if let Some(&(_, places)) = r.rooms.iter().find(|(room, _)| *room == source.room) {
                    for _ in 0..4 * u32::from(places) {
                        self.places.next_word();
                    }
                }
                for _ in 0..count {
                    let mut roll = self.between(0, total.saturating_sub(1));
                    for &(kind, def, weight) in &r.weights {
                        if roll >= usize::from(weight) {
                            roll -= usize::from(weight);
                            continue;
                        }
                        if kind != 0xFF && def != 0xFF {
                            let d = r
                                .definitions
                                .iter()
                                .find(|d| d.index == u16::from(def))
                                .ok_or("random enemy definition not found")?;
                            sets.push(EnemySet {
                                kind: *RANDOM_KINDS
                                    .get(usize::from(kind))
                                    .ok_or("unknown random enemy")?,
                                children: self
                                    .between(usize::from(d.children.0), usize::from(d.children.1))
                                    as u16,
                                room: source.room,
                                wave: wave as u16,
                                param2: d.param2,
                                param6: d.param6,
                                param7: d.param7,
                            });
                        }
                        break;
                    }
                }
                self.between(usize::from(source.delay.0), usize::from(source.delay.1));
                let next = source.id.wrapping_add(wave).wrapping_add(10_000);
                let actions = if left > 0 {
                    let mut a = vec![0x0C];
                    a.extend_from_slice(&next.to_le_bytes());
                    a.push(0x01);
                    a
                } else {
                    source.actions.clone()
                };
                events.push(Event {
                    floor,
                    id,
                    room: source.room,
                    wave: wave as u16,
                    actions,
                });
                id = next;
                wave += 1;
            }
            if sets.len() > ENTITIES_MAX {
                return Err("too many random enemies".into());
            }
        }
        Ok((sets, events))
    }
}

/// People and other non-enemies in the enemy list.
fn is_npc(kind: u16) -> bool {
    matches!(kind,
        0x01..=0x0E | 0x19..=0x22 | 0x24..=0x29 | 0x2B..=0x2D | 0x30..=0x33 | 0x45 | 0x46 | 0xA9
        | 0xD0..=0xD3 | 0xF0..=0x100)
}

/// Add a set's head and children (newserv `SuperMap::add_enemy_and_children`). Rare variants forced by the map come
/// out under their rare name here; the random ones are decided in `decide_kind`.
fn add_enemies(l: &mut Layout, floor: u8, area: u8, e: &EnemySet) {
    let of3 = |kinds: [&'static str; 3]| kinds[usize::from(e.param6.clamp(0, 2) as u16)];
    let pick = |c: bool, yes: &'static str, no: &'static str| if c { yes } else { no };
    let set = l.sets.len();
    let first = l.enemies.len();
    l.sets.push(first);
    let mut add = |kind: &'static str, alias_of: Option<usize>| {
        l.enemies.push(Enemy {
            floor,
            kind,
            room: e.room,
            wave: e.wave,
            set,
            head: l.enemies.len() == first,
            alias_of,
        });
    };
    let mut many = |list: &[(&'static str, usize)]| {
        for &(kind, n) in list {
            for _ in 0..n {
                add(kind, None);
            }
        }
    };
    // (head, child, default number of children)
    let (head, child, default) = match e.kind {
        k if is_npc(k) => ("NON_ENEMY_NPC", "NON_ENEMY_NPC", 0),
        0x40 => {
            let k = pick(e.param6 >= 1, "HILDEBLUE", "HILDEBEAR");
            (k, "HILDEBEAR", 0)
        }
        0x41 => (
            pick(e.param6 != 0, "RARE_RAPPY", "RAG_RAPPY"),
            "RAG_RAPPY",
            0,
        ),
        0x42 => ("MONEST", "MOTHMANT", 30),
        0x43 => {
            let k = pick(e.param2 >= 1.0, "BARBAROUS_WOLF", "SAVAGE_WOLF");
            (k, k, 0)
        }
        0x44 => {
            let k = of3(["BOOMA", "GOBOOMA", "GIGOBOOMA"]);
            (k, k, 0)
        }
        0x60 => ("GRASS_ASSASSIN", "GRASS_ASSASSIN", 0),
        0x61 => {
            let k = pick(area == 0x23, "DEL_LILY", "POISON_LILY");
            (k, k, 0)
        }
        0x62 => ("NANO_DRAGON", "NANO_DRAGON", 0),
        0x63 => {
            let k = of3(["EVIL_SHARK", "PAL_SHARK", "GUIL_SHARK"]);
            (k, k, 0)
        }
        0x64 => {
            let n = if e.children == 0 {
                4
            } else {
                usize::from(e.children)
            };
            let k = pick(e.param7 & 1 != 0, "POUILLY_SLIME", "POFUILLY_SLIME");
            return many(&[(k, n + 1)]);
        }
        0x65 => return many(&[("PAN_ARMS", 1), ("HIDOOM", 1), ("MIGIUM", 1)]),
        0x80 => {
            let k = pick(e.param6 != 0, "GILLCHIC", "DUBCHIC");
            (k, k, 0)
        }
        0x81 => ("GARANZ", "GARANZ", 0),
        0x82 => {
            let k = pick(e.param2 >= 1.0, "SINOW_GOLD", "SINOW_BEAT");
            (k, k, 4)
        }
        0x83 => ("CANADINE", "CANADINE", 0),
        0x84 => ("CANANE", "CANADINE_GROUP", 8),
        0x85 => ("DUBWITCH", "DUBWITCH", 0),
        0xA0 => ("DELSABER", "DELSABER", 0),
        0xA1 => return many(&[("CHAOS_SORCERER", 1), ("BEE_R", 1), ("BEE_L", 1)]),
        0xA2 => ("DARK_GUNNER", "DARK_GUNNER", 0),
        0xA3 => ("DARK_GUNNER_CONTROL", "DARK_GUNNER_CONTROL", 0),
        0xA4 => ("CHAOS_BRINGER", "CHAOS_BRINGER", 0),
        0xA5 => ("DARK_BELRA", "DARK_BELRA", 0),
        0xA6 => {
            let k = of3(["DIMENIAN", "LA_DIMENIAN", "SO_DIMENIAN"]);
            (k, k, 0)
        }
        0xA7 => ("BULCLAW", "CLAW", 4),
        0xA8 => ("CLAW", "CLAW", 0),
        0xC0 => {
            let k = pick(area < 0x12, "DRAGON", "GAL_GRYPHON");
            (k, k, 0)
        }
        0xC1 => {
            return many(&[
                ("DE_ROL_LE", 1),
                ("DE_ROL_LE_BODY", 0x0A),
                ("DE_ROL_LE_MINE", 0x09),
            ]);
        }
        0xC2 => {
            return many(&[
                ("VOL_OPT_1", 1),
                ("VOL_OPT_PILLAR", 6),
                ("VOL_OPT_MONITOR", 0x18),
                ("NONE", 2),
                ("VOL_OPT_AMP", 1),
                ("VOL_OPT_CORE", 1),
                ("NONE", 1),
            ]);
        }
        0xC5 => ("VOL_OPT_2", "VOL_OPT_2", 0),
        0xC8 => {
            many(&[("DARK_FALZ_3", 1), ("DARVANT", 0x1FD)]);
            for kind in ["DARK_FALZ_3", "DARK_FALZ_2", "DARK_FALZ_1"] {
                add(kind, Some(first));
            }
            return;
        }
        0xCA => {
            many(&[("OLGA_FLOW_2", 1)]);
            for _ in 0..0x200 {
                add("OLGA_FLOW_2", Some(first));
            }
            return;
        }
        0xCB => {
            return many(&[
                ("BARBA_RAY", 1),
                ("BARBA_RAY_JOINT", 0x0A),
                ("PIG_RAY", 0x24),
                ("BARBA_RAY", 1),
            ]);
        }
        0xCC => ("GOL_DRAGON", "GOL_DRAGON", 5),
        0xD4 => {
            let k = pick(e.param6 > 0, "SINOW_SPIGELL", "SINOW_BERILL");
            (k, k, 4)
        }
        0xD5 => {
            let k = pick(e.param6 > 0, "MERILTAS", "MERILLIA");
            (k, k, 0)
        }
        0xD6 => {
            let k = match e.param6 {
                0 => "MERICAROL",
                1 => "MERIKLE",
                2 => "MERICUS",
                _ => "MERICARAND",
            };
            (k, k, 0)
        }
        0xD7 => {
            let k = pick(e.param6 > 0, "ZOL_GIBBON", "UL_GIBBON");
            (k, k, 0)
        }
        0xD8 => ("GIBBLES", "GIBBLES", 0),
        0xD9 => ("GEE", "GEE", 0),
        0xDA => ("GI_GUE", "GI_GUE", 0),
        0xDB => ("DELDEPTH", "DELDEPTH", 0),
        0xDC => ("DELBITER", "DELBITER", 0),
        0xDD => {
            let k = pick(e.param6 > 0, "DOLMDARL", "DOLMOLM");
            (k, k, 0)
        }
        0xDE => ("MORFOS", "MORFOS", 0),
        0xDF => ("RECOBOX", "RECON", 0),
        0xE0 if matches!(area, 0x22 | 0x23) => ("EPSILON", "EPSIGARD", 4),
        0xE0 => {
            let k = pick(e.param6 > 0, "SINOW_ZELE", "SINOW_ZOA");
            (k, k, 0)
        }
        0xE1 => ("ILL_GILL", "ILL_GILL", 0),
        _ => ("UNKNOWN", "UNKNOWN", 0),
    };
    let children = if e.children == 0 {
        default
    } else {
        usize::from(e.children)
    };
    many(&[(head, 1), (child, children)]);
}

/// The first number of the V2 cipher for a seed, without building the cipher (newserv `PSOV2Encryption::single`).
fn first_word(seed: u32) -> u32 {
    0xC6DC_AB76u32.wrapping_mul(seed).wrapping_sub(0x9E19_77BA)
}

/// The kind an enemy really has in this game: the client's rare roll, the random Merillia-family member, the rappy
/// of the season, and Dark Falz's last form (the second in Normal).
fn decide_kind(kind: &'static str, index: usize, p: Params) -> &'static str {
    let roll = || {
        let word = first_word(p.seed.wrapping_add(0x1000).wrapping_add(index as u32));
        f64::from(word >> 16) / 65536.0
    };
    let rare = || roll() < 0.002;
    let rare_rappy = if p.episode != 2 {
        "AL_RAPPY"
    } else {
        match p.event {
            1 => "SAINT_RAPPY",
            4 => "EGG_RAPPY",
            5 => "HALLO_RAPPY",
            _ => "LOVE_RAPPY",
        }
    };
    match kind {
        "HILDEBEAR" if rare() => "HILDEBLUE",
        "RAG_RAPPY" if rare() => rare_rappy,
        "RARE_RAPPY" => rare_rappy,
        "POISON_LILY" if rare() => "NAR_LILY",
        "POFUILLY_SLIME" if rare() => "POUILLY_SLIME",
        "MERICARAND" => match roll() {
            r if r > 0.9 => "MERIKLE",
            r if r > 0.8 => "MERICUS",
            _ => "MERICAROL",
        },
        "DARK_FALZ_3" if p.difficulty == 0 => "DARK_FALZ_2",
        k => k,
    }
}

/// The number the client gives an enemy kind in its drop requests (newserv `EnemyType.cc`); None = never drops.
pub fn drop_index(kind: &str) -> Option<u8> {
    Some(match kind {
        "HILDEBEAR" => 0x01,
        "HILDEBLUE" => 0x02,
        "MOTHMANT" => 0x03,
        "MONEST" => 0x04,
        "RAG_RAPPY" => 0x05,
        "AL_RAPPY" => 0x06,
        "SAVAGE_WOLF" => 0x07,
        "BARBAROUS_WOLF" => 0x08,
        "BOOMA" => 0x09,
        "GOBOOMA" => 0x0A,
        "GIGOBOOMA" => 0x0B,
        "GRASS_ASSASSIN" => 0x0C,
        "POISON_LILY" => 0x0D,
        "NAR_LILY" => 0x0E,
        "NANO_DRAGON" => 0x0F,
        "EVIL_SHARK" => 0x10,
        "PAL_SHARK" => 0x11,
        "GUIL_SHARK" => 0x12,
        "POFUILLY_SLIME" => 0x13,
        "POUILLY_SLIME" => 0x14,
        "PAN_ARMS" => 0x15,
        "MIGIUM" => 0x16,
        "HIDOOM" => 0x17,
        "DUBCHIC" => 0x18,
        "GARANZ" => 0x19,
        "SINOW_BEAT" => 0x1A,
        "SINOW_GOLD" => 0x1B,
        "CANADINE" | "CANADINE_GROUP" => 0x1C,
        "CANANE" => 0x1D,
        "DELSABER" => 0x1E,
        "CHAOS_SORCERER" => 0x1F,
        "DARK_GUNNER" => 0x22,
        "DEATH_GUNNER" => 0x23,
        "CHAOS_BRINGER" => 0x24,
        "DARK_BELRA" => 0x25,
        "CLAW" => 0x26,
        "BULK" => 0x27,
        "BULCLAW" => 0x28,
        "DIMENIAN" => 0x29,
        "LA_DIMENIAN" => 0x2A,
        "SO_DIMENIAN" => 0x2B,
        "DRAGON" => 0x2C,
        "DE_ROL_LE" => 0x2D,
        "VOL_OPT_2" => 0x2E,
        "DARK_FALZ_2" | "DARK_FALZ_3" => 0x2F,
        "GILLCHIC" => 0x32,
        "LOVE_RAPPY" => 0x33,
        "MERILLIA" => 0x34,
        "MERILTAS" => 0x35,
        "GEE" => 0x36,
        "GI_GUE" => 0x37,
        "MERICAROL" | "MERICARAND" => 0x38,
        "MERIKLE" => 0x39,
        "MERICUS" => 0x3A,
        "UL_GIBBON" => 0x3B,
        "ZOL_GIBBON" => 0x3C,
        "GIBBLES" => 0x3D,
        "SINOW_BERILL" => 0x3E,
        "SINOW_SPIGELL" => 0x3F,
        "DOLMOLM" => 0x40,
        "DOLMDARL" => 0x41,
        "MORFOS" => 0x42,
        "RECOBOX" => 0x43,
        "RECON" => 0x44,
        "SINOW_ZOA" => 0x45,
        "SINOW_ZELE" => 0x46,
        "DELDEPTH" => 0x47,
        "DELBITER" => 0x48,
        "BARBA_RAY" | "BARBA_RAY_JOINT" => 0x49,
        "PIG_RAY" => 0x4A,
        "UL_RAY" => 0x4B,
        "GOL_DRAGON" => 0x4C,
        "GAL_GRYPHON" => 0x4D,
        "OLGA_FLOW_2" => 0x4E,
        "SAINT_RAPPY" => 0x4F,
        "HALLO_RAPPY" => 0x50,
        "EGG_RAPPY" => 0x51,
        "ILL_GILL" => 0x52,
        "DEL_LILY" => 0x53,
        "EPSILON" => 0x54,
        _ => return None,
    })
}

/// `SetDataTable*.rel`: file base names by `[area][layout][entities]`, (objects, enemies and events).
type SetTable = Vec<Vec<Vec<(String, String)>>>;

fn set_table(d: &[u8]) -> Option<SetTable> {
    let word = |at: usize| be32(d, at).map(|v| v as usize);
    let name = |at: usize| {
        let s = d.get(at..)?;
        let s = &s[..s.iter().position(|&b| b == 0)?];
        // These become file names inside the maps folder.
        let ok = s
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
        ok.then(|| String::from_utf8_lossy(s).into_owned())
    };
    let root_end = word(d.len().checked_sub(0x10)?)?;
    let root = word(root_end)?;
    let list = |at: usize, count: usize, len: usize| {
        let end = at.checked_add(count.checked_mul(len)?)?;
        (end <= d.len()).then(|| (at..end).step_by(len))
    };
    let mut table = Vec::new();
    for area in list(root, root_end.checked_sub(root)? / 8, 8)? {
        let mut layouts = Vec::new();
        for layout in list(word(area)?, word(area + 4)?, 8)? {
            let mut entities = Vec::new();
            for e in list(word(layout)?, word(layout + 4)?, 0x0C)? {
                entities.push((name(word(e)?)?, name(word(e + 4)?)?));
            }
            layouts.push(entities);
        }
        table.push(layouts);
    }
    Some(table)
}

/// The imported map files (`<content_dir>/maps/gc-v3`), kept in memory.
#[derive(Debug, Default)]
pub struct MapFiles {
    files: HashMap<String, Vec<u8>>,
    table: SetTable,
    /// Episode I on Ultimate has its own layouts.
    ultimate: SetTable,
}

impl MapFiles {
    /// None if no maps have been imported.
    pub fn load(content_dir: &Path) -> Result<Option<Self>, String> {
        let dir = content_dir.join("maps").join("gc-v3");
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        };
        let mut maps = Self::default();
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let data = std::fs::read(entry.path()).map_err(|e| format!("{name}: {e}"))?;
            maps.files.insert(name, data);
        }
        let table = |name: &str| {
            let data = maps
                .files
                .get(name)
                .ok_or_else(|| format!("{name} is missing"))?;
            set_table(data).ok_or_else(|| format!("{name} is not a set table"))
        };
        (maps.table, maps.ultimate) = (
            table("SetDataTableOn.rel")?,
            table("SetDataTableOnUlti.rel")?,
        );
        Ok(Some(maps))
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The free-play map of a game with these settings.
    pub fn free_play(
        &self,
        episode: u8,
        difficulty: u8,
        mode: crate::quests::Mode,
        variations: &[u32; 32],
    ) -> Result<RawMap, String> {
        use crate::quests::Mode;
        let table = if episode != 2 && difficulty == 3 {
            &self.ultimate
        } else {
            &self.table
        };
        let mut map = RawMap::empty(default_areas(episode));
        for floor in 0..FLOORS {
            let (layout, entities) = if floor < 0x10 {
                (variations[floor * 2], variations[floor * 2 + 1])
            } else {
                (0, 0)
            };
            let Some((object_base, enemy_base)) = table
                .get(usize::from(map.areas[floor]))
                .and_then(|a| a.get(layout as usize)?.get(entities as usize))
            else {
                return Err(format!(
                    "no map for floor {floor} variation {layout}/{entities}"
                ));
            };
            let suffix = match (floor, mode) {
                (0, Mode::Challenge) => "_c1",
                (0, Mode::Battle) => "_d",
                _ => "",
            };
            let file = |name: String| self.files.get(&name).map(Vec::as_slice);
            let f = &mut map.floors[floor];
            if let Some(d) = file(format!("{object_base}o{suffix}.dat")) {
                f.objects = objects(floor as u8, d)?;
            }
            if let Some(d) = file(format!("{enemy_base}e{suffix}.dat")) {
                f.enemies = enemies(d)?;
            }
            if let Some(d) = file(format!("{enemy_base}{suffix}.evt")) {
                f.events = events(floor as u8, d)?.0;
            }
        }
        Ok(map)
    }
}

/// Which area each floor of a quest shows: the episode's own, changed by the script's `map_designate` (C4) and
/// `map_designate_ex` (F80D). newserv follows the script's registers from its start; here the register loads directly
/// before such an opcode are read, which is how quests are compiled.
pub fn quest_areas(script: &[u8], episode: u8) -> [u8; FLOORS] {
    let mut areas = default_areas(episode);
    let mut at = 0;
    while at < script.len() {
        let mut regs: HashMap<u8, u32> = HashMap::new();
        let mut i = at;
        // leti (09 reg u32), letb (0A reg u8), letw (0B reg u16)
        loop {
            let value = match script.get(i) {
                Some(9) => le32(script, i + 2).map(|v| (v, 6)),
                Some(10) => script.get(i + 2).map(|&v| (u32::from(v), 3)),
                Some(11) => le16(script, i + 2).map(|v| (u32::from(v), 4)),
                _ => None,
            };
            let Some((v, len)) = value else { break };
            regs.insert(script[i + 1], v);
            i += len;
        }
        let (base, ex) = match script.get(i..) {
            Some([0xC4, r, ..]) => (*r, false),
            Some([0xF8, 0x0D, r, ..]) => (*r, true),
            _ => {
                at += 1;
                continue;
            }
        };
        let reg = |n: u8| base.checked_add(n).and_then(|r| regs.get(&r)).copied();
        if let (Some(floor), Some(second), Some(_)) = (reg(0), reg(1), reg(2))
            && (floor as usize) < FLOORS
        {
            // newserv: plain map_designate shows the area with the floor's own number.
            let area = if ex { second } else { floor };
            if area < 0x24 {
                areas[floor as usize] = area as u8;
            }
        }
        at = i + 2;
    }
    areas
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn params() -> Params {
        Params {
            episode: 1,
            difficulty: 0,
            event: 0,
            seed: 0x1234,
        }
    }

    /// A map with these enemy kinds (base type, param6) on floor 1, one set each in room 1 wave 1, two boxes and the
    /// event of that wave.
    pub(crate) fn small(kinds: &[(u16, i16)]) -> Layout {
        let mut raw = RawMap::empty(default_areas(1));
        raw.floors[1].enemies = kinds
            .iter()
            .map(|&(kind, param6)| EnemySet {
                kind,
                param6,
                room: 1,
                wave: 1,
                ..EnemySet::default()
            })
            .collect();
        let object = |param1| Object {
            floor: 1,
            kind: 0x92,
            group: 7,
            room: 1,
            param1,
            param3: 1.0,
            param4: 0,
            param5: 0,
            param6: 0,
        };
        raw.floors[1].objects = vec![object(1.0), object(0.0)];
        raw.floors[1].events = vec![Event {
            floor: 1,
            id: 0x65,
            room: 1,
            wave: 1,
            actions: vec![8, 1, 0, 7, 0, 1],
        }];
        raw.layout(params()).unwrap()
    }

    #[test]
    fn children_are_numbered_after_their_head() {
        let l = small(&[(0x44, 1), (0x42, 0), (0x65, 0), (0x64, 0)]);
        assert_eq!(l.enemies[0].kind, "GOBOOMA");
        assert_eq!(
            (l.enemies[1].kind, l.enemies[2].kind),
            ("MONEST", "MOTHMANT")
        );
        assert_eq!(l.sets, [0, 1, 32, 35]);
        assert_eq!(l.enemies[34].kind, "MIGIUM");
        assert_eq!(l.enemies.len(), 35 + 5);
        assert!(l.enemies[35].head && !l.enemies[36].head);
        let falz = small(&[(0xC8, 0)]);
        assert_eq!(falz.enemies.len(), 0x201);
        assert_eq!(falz.enemies[0x1FF].alias_of, Some(0));
        assert_eq!(
            falz.enemies[0].kind, "DARK_FALZ_2",
            "Normal ends at the second form"
        );
    }

    #[test]
    fn rare_roll_matches_the_cipher() {
        for seed in [0, 1, 0x1234_5678, u32::MAX] {
            assert_eq!(first_word(seed), V2Cipher::new(seed).next_word());
        }
        let blue = (0..200_000)
            .filter(|&i| decide_kind("HILDEBEAR", i, params()) == "HILDEBLUE")
            .count();
        assert!((300..500).contains(&blue), "about 1 in 500: {blue}");
    }

    #[test]
    fn quest_floors_follow_map_designate() {
        let mut s = vec![0x00];
        for (reg, v) in [(60u8, 1u32), (61, 0x1F), (62, 0), (63, 0), (64, 0)] {
            s.extend([9, reg]);
            s.extend(v.to_le_bytes());
        }
        s.extend([0xF8, 0x0D, 60, 0x01]);
        let areas = quest_areas(&s, 1);
        assert_eq!((areas[0], areas[1], areas[2]), (0, 0x1F, 2));
        assert_eq!(quest_areas(&[0xC4, 1, 2], 2), default_areas(2));
    }

    #[test]
    fn broken_files_are_errors_not_panics() {
        assert!(objects(0, &[0; 0x43]).is_err());
        assert!(events(0, &[0xFF; 0x20]).is_err());
        assert!(set_table(&[0xFF; 0x40]).is_none());
        assert!(set_table(&[]).is_none());
        assert!(RawMap::from_quest(&[2; 10], default_areas(1)).is_err());
    }

    /// The operator's own imported files, when this checkout has them (they are never committed).
    #[test]
    fn imported_maps_and_quests_load() {
        let content = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testing/server/content");
        let Some(maps) = MapFiles::load(&content).unwrap() else {
            return;
        };
        for episode in [1u8, 2] {
            for difficulty in 0..4 {
                let counts = &rappy_protocol::gc_game::VARIATION_COUNTS[usize::from(episode - 1)];
                for pick in 0..10u32 {
                    let variations = std::array::from_fn(|i| match counts.get(i) {
                        Some(&n) if n > 0 => pick % n,
                        _ => 0,
                    });
                    for mode in [crate::quests::Mode::Normal, crate::quests::Mode::Battle] {
                        let raw = maps
                            .free_play(episode, difficulty, mode, &variations)
                            .unwrap();
                        let l = raw
                            .layout(Params {
                                episode,
                                difficulty,
                                ..params()
                            })
                            .unwrap();
                        assert!(
                            l.enemies.len() > 500 && l.enemies.len() < 0xB50,
                            "{}",
                            l.enemies.len()
                        );
                        assert!(l.objects.len() > 500 && l.events.len() > 50);
                        // One Episode II file has an entry of type 0.
                        assert!(l.enemies.iter().filter(|e| e.kind == "UNKNOWN").count() <= 1);
                    }
                }
            }
        }
        let quests = crate::quests::QuestIndex::load(&content).unwrap();
        for q in quests
            .iter()
            .filter(|q| q.mode != crate::quests::Mode::Download)
        {
            let raw = q
                .map
                .as_ref()
                .unwrap_or_else(|| panic!("quest {} has no map", q.number));
            let l = raw
                .layout(Params {
                    episode: q.episode,
                    ..params()
                })
                .unwrap();
            assert!(l.enemies.len() < 0x1000, "quest {}", q.number);
        }
    }
}
