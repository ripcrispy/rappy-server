//! What the web admin console sees and does in the ship: players (room, team, floor, character), teams (settings,
//! running quest) and lobbies; warping a stuck player and messaging one.

use super::{Room, Ship};
use crate::catalog::{FLOOR_MAX, SPECIALS};
use crate::characters;
use crate::game_data::ItemNames;
use crate::growth::{self, Character, Mag};
use crate::items::Item;
use rappy_protocol::{gc_game, gc_lobby, header};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Snapshot {
    pub server: String,
    pub players: Vec<PlayerView>,
    pub teams: Vec<TeamView>,
    pub lobbies: Vec<LobbyView>,
    /// Failed item checks, newest first (the last 100).
    pub item_warnings: Vec<super::ItemWarning>,
    /// `[items] enforce`: failed checks are blocked, not only logged.
    pub item_enforce: bool,
    pub quests: usize,
    /// (drop rate, rare rate) when the server makes the drops; None = the team leader's game does, at its own rates.
    pub drop_rates: Option<(f64, f64)>,
    /// The next scheduled lobby event and its first day, "MM-DD".
    pub next_event: Option<(&'static str, String)>,
}

#[derive(Debug, Serialize)]
pub struct PlayerView {
    pub guild_card: u32,
    pub name: String,
    pub ip: String,
    /// "Main menu", "Lobby 3" or the team's name.
    pub place: String,
    pub team: Option<u32>,
    /// Floor name in a game (from the player's own 6x1F/6x21; a quest may lay floors out differently).
    pub floor: Option<String>,
    /// The wiki's article on it (`wiki`).
    pub floor_wiki: Option<&'static str>,
    pub level: Option<u32>,
    pub class: Option<String>,
    pub section_id: Option<String>,
    pub muted: bool,
    /// Meseta carried, as far as the server can tell (`items`); only in a team.
    pub meseta: Option<u32>,
    /// Item commands that did not add up this session (`items`).
    pub item_warnings: u32,
}

#[derive(Debug, Serialize)]
pub struct TeamView {
    pub id: u32,
    pub name: String,
    pub episode: u8,
    pub difficulty: &'static str,
    pub mode: crate::quests::Mode,
    pub section_id: String,
    pub event: &'static str,
    pub locked: bool,
    /// One-person game (`$solo`).
    pub solo: bool,
    /// Items lying on the floors.
    pub floor_items: usize,
    /// (defeated, all) enemies of the map; None without imported maps.
    pub enemies: Option<(usize, usize)>,
    /// The server rolls the drops here, not the leader's game.
    pub server_drops: bool,
    /// Guild cards, leader first.
    pub players: Vec<u32>,
    pub quest: Option<QuestView>,
    /// Milliseconds until an empty team closes; None while somebody is in it.
    pub closes_in: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuestView {
    pub number: u32,
    pub name: String,
    pub category: String,
    pub wiki: Option<&'static str>,
    /// Some members are still downloading or loading it.
    pub loading: bool,
}

#[derive(Debug, Serialize)]
pub struct ItemView {
    pub id: String,
    pub name: String,
    /// Which picture the console shows (`ItemNames::kind`).
    pub icon: &'static str,
    /// Type for people, e.g. "Handgun".
    pub kind: &'static str,
    /// Grind, attributes, slots or level.
    pub detail: String,
    /// For a stack of tools.
    pub count: Option<u8>,
    pub hex: String,
    pub wiki: Option<&'static str>,
}

/// A player's character and the mag it wears, for the Items tab.
#[derive(Debug, Serialize)]
pub struct CharacterView {
    pub level: u32,
    /// Name and value, without equipment.
    pub stats: Vec<(&'static str, u32)>,
    pub mag: Option<MagView>,
    /// Level-ups and feeding are followed (the game data is imported).
    pub live: bool,
}

#[derive(Debug, Serialize)]
pub struct MagView {
    pub name: String,
    pub wiki: Option<&'static str>,
    pub level: u16,
    /// DEF, POW, DEX and MIND in hundredths of a level.
    pub stats: [(&'static str, u16); 4],
    pub synchro: u8,
    pub iq: u8,
    pub color: &'static str,
    pub blasts: Vec<&'static str>,
    /// What it adds to its owner's stats, e.g. "+5 DFP".
    pub adds: Vec<String>,
}

impl CharacterView {
    pub fn new(c: &Character, mag: Option<&Item>, names: &ItemNames, live: bool) -> Self {
        let stat = |i: usize| u32::from(c.stats[i]);
        Self {
            level: c.level + 1,
            stats: vec![
                ("HP", c.max_hp()),
                ("TP", c.max_tp()),
                ("ATP", stat(growth::ATP)),
                ("DFP", stat(growth::DFP)),
                ("MST", stat(growth::MST)),
                ("ATA", stat(growth::ATA) / 10),
                ("EVP", stat(growth::EVP)),
                ("LCK", stat(growth::LCK)),
            ],
            mag: mag.map(|i| MagView::new(i, names)),
            live,
        }
    }
}

impl MagView {
    fn new(i: &Item, names: &ItemNames) -> Self {
        let mag = Mag::new(i);
        let name = names.name(i).unwrap_or("Mag");
        let [def, pow, dex, mind] = mag.stats;
        Self {
            name: name.to_string(),
            wiki: crate::wiki::item(name),
            level: mag.level(),
            stats: [("DEF", def), ("POW", pow), ("DEX", dex), ("MIND", mind)],
            synchro: mag.synchro,
            iq: mag.iq,
            color: growth::MAG_COLORS
                .get(usize::from(mag.color))
                .unwrap_or(&"?"),
            adds: mag
                .bonus()
                .into_iter()
                .filter(|&(_, n)| n > 0)
                .map(|(stat, n)| match stat {
                    "ATA" => format!("+{} ATA", f32::from(n) / 10.0),
                    _ => format!("+{n} {stat}"),
                })
                .collect(),
            blasts: mag.blasts,
        }
    }
}

impl ItemView {
    pub fn new(i: &Item, names: &ItemNames) -> Self {
        let (icon, kind) = names.kind(i);
        let name = names.name(i).unwrap_or(kind);
        Self {
            id: format!("{:08X}", crate::items::item_id(i)),
            name: name.to_string(),
            wiki: crate::wiki::item(name),
            icon,
            kind,
            detail: item_detail(i),
            count: (i[0] == 3 && i[5] > 1).then_some(i[5]),
            hex: i.iter().map(|b| format!("{b:02X}")).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LobbyView {
    pub number: usize,
    pub players: usize,
    pub event: &'static str,
}

const DIFFICULTIES: [&str; 4] = ["Normal", "Hard", "Very Hard", "Ultimate"];

/// Floor names by episode and floor number (newserv `StaticGameData.cc` `floor_defs` @e37f12ab, MIT).
const EP1_FLOORS: [&str; 18] = [
    "Pioneer 2",
    "Forest 1",
    "Forest 2",
    "Cave 1",
    "Cave 2",
    "Cave 3",
    "Mine 1",
    "Mine 2",
    "Ruins 1",
    "Ruins 2",
    "Ruins 3",
    "Dragon",
    "De Rol Le",
    "Vol Opt",
    "Dark Falz",
    "Lobby",
    "Spaceship (battle)",
    "Palace (battle)",
];
const EP2_FLOORS: [&str; 18] = [
    "Lab",
    "VR Temple Alpha",
    "VR Temple Beta",
    "VR Spaceship Alpha",
    "VR Spaceship Beta",
    "Central Control Area",
    "Jungle North",
    "Jungle East",
    "Mountain",
    "Seaside",
    "Seabed Upper",
    "Seabed Lower",
    "Gal Gryphon",
    "Olga Flow",
    "Barba Ray",
    "Gol Dragon",
    "Seaside (night)",
    "Control Tower",
];

pub fn floor_name(episode: u8, floor: u32) -> String {
    let table = if episode == 2 {
        &EP2_FLOORS
    } else {
        &EP1_FLOORS
    };
    usize::try_from(floor)
        .ok()
        .and_then(|f| table.get(f))
        .map_or_else(|| format!("Floor {floor}"), |n| (*n).to_string())
}

fn text(bytes: &[u8]) -> String {
    characters::display_name(bytes)
}

fn event_name(event: u8) -> &'static str {
    gc_lobby::EVENT_NAMES
        .get(usize::from(event))
        .copied()
        .unwrap_or("?")
}

/// What the item's own bytes add to its name (newserv `ItemData`): a weapon's grind and attributes, armour slots, a
/// mag's level, a technique disk's level.
fn item_detail(i: &Item) -> String {
    const ATTRIBUTES: [&str; 5] = ["Native", "A.Beast", "Machine", "Dark", "Hit"];
    let mut parts = Vec::new();
    match (i[0], i[1]) {
        (0, _) => {
            if i[3] > 0 {
                parts.push(format!("+{}", i[3]));
            }
            if i[4] & 0x80 != 0 {
                parts.push("untekked".into());
            }
            if let Some(name) = SPECIALS
                .get(usize::from(i[4] & 0x3F))
                .filter(|_| i[4] & 0x3F != 0)
            {
                parts.push((*name).into());
            }
            // S-rank weapons keep their name where others have attributes.
            if !matches!(i[1], 0x70..=0x88 | 0xA5..=0xA9) {
                for pair in [&i[6..8], &i[8..10], &i[10..12]] {
                    let name = usize::from(pair[0]).checked_sub(1);
                    if let Some(name) = name.and_then(|n| ATTRIBUTES.get(n))
                        && pair[1] != 0
                    {
                        parts.push(format!("{name} {}%", pair[1] as i8));
                    }
                }
            }
        }
        (1, 1 | 2) => {
            if i[5] > 0 {
                parts.push(format!("{} slots", i[5]));
            }
            for (at, stat) in [(6, "DFP"), (8, "EVP")] {
                let bonus = i16::from_le_bytes([i[at], i[at + 1]]);
                if bonus != 0 {
                    parts.push(format!("{bonus:+} {stat}"));
                }
            }
        }
        (2, _) => parts.push(format!("level {}", i[2])),
        (3, 2) => parts.push(format!("level {}", u16::from(i[2]) + 1)),
        (4, _) => parts.push(crate::items::meseta(i).to_string()),
        _ => {}
    }
    parts.join(" · ")
}

impl Ship {
    pub fn admin_snapshot(&self) -> Snapshot {
        let mut players: Vec<PlayerView> = self
            .online
            .iter()
            .map(|(&gc, o)| {
                let room = self.find(gc);
                let member = room.and_then(|r| self.slots(r)).and_then(|s| {
                    s.members()
                        .find(|(_, m)| m.guild_card == gc)
                        .map(|(_, m)| m)
                });
                let (place, team, floor) = match room {
                    None => ("Main menu".to_string(), None, None),
                    Some(Room::Lobby(i)) => (format!("Lobby {}", i + 1), None, None),
                    Some(Room::Game(id)) => {
                        let g = &self.games[&id];
                        (
                            text(&g.settings.name),
                            Some(id),
                            o.floor.map(|f| floor_name(g.settings.episode, f)),
                        )
                    }
                };
                PlayerView {
                    guild_card: gc,
                    name: text(&o.name),
                    ip: o.ip.to_string(),
                    place,
                    team,
                    floor_wiki: floor.as_deref().and_then(crate::wiki::area),
                    floor,
                    level: match room {
                        Some(Room::Game(id)) => {
                            let g = &self.games[&id];
                            let me = g.slots.members().find(|(_, m)| m.guild_card == gc);
                            me.and_then(|(cid, _)| g.items.character(cid))
                                .map(|c| c.level + 1)
                        }
                        _ => member.map(|m| characters::level(&m.char_data[..])),
                    },
                    class: member.map(|m| {
                        let c = characters::class(&m.char_data[..]);
                        characters::CLASS_NAMES
                            .get(usize::from(c))
                            .unwrap_or(&"?")
                            .to_string()
                    }),
                    section_id: member.map(|m| {
                        let s = gc_game::section_id(&m.char_data);
                        characters::SECTION_IDS
                            .get(usize::from(s))
                            .unwrap_or(&"?")
                            .to_string()
                    }),
                    muted: self.muted.contains(&gc),
                    meseta: match room {
                        Some(Room::Game(id)) => {
                            let g = &self.games[&id];
                            let me = g.slots.members().find(|(_, m)| m.guild_card == gc);
                            me.map(|(cid, _)| g.items.meseta(cid))
                        }
                        _ => None,
                    },
                    item_warnings: o.item_warnings,
                }
            })
            .collect();
        players.sort_by_key(|p| p.guild_card);
        let teams = self
            .games
            .iter()
            .map(|(&id, g)| {
                let mut members: Vec<(u8, u32)> =
                    g.slots.members().map(|(i, m)| (i, m.guild_card)).collect();
                members.sort_by_key(|&(i, _)| (i != g.slots.leader, i));
                TeamView {
                    id,
                    name: text(&g.settings.name),
                    episode: g.settings.episode,
                    difficulty: DIFFICULTIES
                        .get(usize::from(g.settings.difficulty))
                        .copied()
                        .unwrap_or("?"),
                    mode: g.settings.mode,
                    section_id: characters::SECTION_IDS
                        .get(usize::from(g.section_id))
                        .unwrap_or(&"?")
                        .to_string(),
                    event: event_name(g.event),
                    locked: !g.settings.password.is_empty(),
                    solo: g.solo,
                    floor_items: g.items.floor_items(),
                    enemies: g.map.as_ref().map(|m| m.progress()),
                    server_drops: self.makes_drops(g),
                    closes_in: g.closes_in().map(|d| d.as_millis() as u64),
                    players: members.into_iter().map(|(_, gc)| gc).collect(),
                    quest: g.quest.quest.as_ref().map(|q| QuestView {
                        number: q.number,
                        name: q.name.clone(),
                        category: q.category.clone(),
                        wiki: crate::wiki::quest(&q.name, q.mode),
                        loading: g.quest.loading.iter().any(|&l| l),
                    }),
                }
            })
            .collect();
        let lobbies = self
            .lobbies
            .iter()
            .enumerate()
            .map(|(i, l)| LobbyView {
                number: i + 1,
                players: l.count(),
                event: event_name(self.lobby_events[i]),
            })
            .collect();
        Snapshot {
            server: String::from_utf8_lossy(&self.name).into_owned(),
            players,
            teams,
            lobbies,
            item_warnings: self.item_log.iter().rev().take(100).cloned().collect(),
            item_enforce: self.item_enforce,
            quests: self.quests.len(),
            drop_rates: (self.drops.server && self.drop_tables.is_some() && self.maps.is_some())
                .then_some((self.drops.drop_rate, self.drops.rare_rate)),
            next_event: self.event_schedule.as_ref().and_then(|s| {
                let (_, month, day, ..) = crate::clock::utc(crate::clock::now());
                let (event, (m, d)) = s.next(month as u8, day as u8)?;
                Some((event_name(event), format!("{m:02}-{d:02}")))
            }),
        }
    }

    /// Move a player in a game to `floor` (0 = Pioneer 2 / the Lab), for someone stuck: a 6x94 sent privately to
    /// their own client, which warps itself (newserv `send_warp`).
    pub fn warp_player(&self, guild_card: u32, floor: u16) -> Result<String, String> {
        let Some(Room::Game(id)) = self.find(guild_card) else {
            return Err("that player is not in a team".into());
        };
        let g = &self.games[&id];
        let (cid, m) = g
            .slots
            .members()
            .find(|(_, m)| m.guild_card == guild_card)
            .ok_or("that player is not in a team")?;
        let [lo, hi] = floor.to_le_bytes();
        m.out
            .send(header::packet(0x62, cid, &[0x94, 2, 0, 0, lo, hi, 0, 0]));
        Ok(format!(
            "warped to {}",
            floor_name(g.settings.episode, u32::from(floor))
        ))
    }

    /// Put new items at the feet of a player in a team, as if dropped there (6x5D, newserv `$item`). Like any drop,
    /// everyone in the team sees them and can take them. `set` is their name together.
    pub fn give_items(
        &mut self,
        guild_card: u32,
        items: &[Item],
        set: Option<&str>,
    ) -> Result<String, String> {
        let not_in_team = "that player is not in a team";
        let Some(Room::Game(id)) = self.find(guild_card) else {
            return Err(not_in_team.into());
        };
        let o = self.online.get(&guild_card).ok_or(not_in_team)?;
        let g = self.games.get_mut(&id).ok_or(not_in_team)?;
        if g.loading.iter().chain(&g.quest.loading).any(|&l| l) || g.quest.someone_joining() {
            return Err("someone in that team is still loading; try again in a moment".into());
        }
        let (Some(floor), Some((x, z))) = (o.floor, o.position) else {
            return Err("they have not moved since they arrived; ask them to take a step".into());
        };
        let lying = g.items.on_floors().filter(|f| f.floor == floor).count();
        if lying + items.len() > FLOOR_MAX {
            return Err(format!(
                "{lying} items already lie on that floor, and the game deletes the oldest beyond {FLOOR_MAX}; pick some up first"
            ));
        }
        let (_, m) = g
            .slots
            .members()
            .find(|(_, m)| m.guild_card == guild_card)
            .ok_or(not_in_team)?;
        let mut given = Vec::new();
        for (i, item) in items.iter().enumerate() {
            // A small spiral, so that a set does not lie in one pile.
            let (sin, cos) = (i as f32 * 2.4).sin_cos();
            let far = 4.0 * (i as f32).sqrt();
            let (x, z) = (x + far * cos, z + far * sin);
            let item = g.items.server_drop(floor, x, z, *item);
            let mut p = vec![0x5D, 0x0A, 0, 0];
            p.extend_from_slice(&floor.to_le_bytes()); // u16 floor, u16 room
            p.extend_from_slice(&x.to_le_bytes());
            p.extend_from_slice(&z.to_le_bytes());
            p.extend_from_slice(&item);
            p.extend_from_slice(&[0; 4]);
            let packet = header::packet(0x60, 0, &p);
            for (_, m) in g.slots.members() {
                m.out.send(packet.clone());
            }
            given.push(item);
        }
        let describe = |item: &Item| {
            let view = ItemView::new(item, &self.item_names);
            match (crate::items::meseta(item), view.count) {
                (0, None) => view.name,
                (0, Some(n)) => format!("{} x{n}", view.name),
                (n, _) => format!("{n} Meseta"),
            }
        };
        let what = match (set, given.first()) {
            (Some(name), _) => name.to_string(),
            (None, Some(item)) => describe(item),
            (None, None) => return Err("nothing to give".into()),
        };
        let player = crate::characters::display_name(gc_lobby::char_name(&m.char_data));
        m.out.send(gc_game::text_message(
            format!("\tEA gift for you:\n{what}").as_bytes(),
        ));
        self.item_moves.push(crate::item_moves::Row {
            at: crate::clock::now(),
            guild_card,
            player: player.clone(),
            team: crate::characters::display_name(&g.settings.name),
            place: floor_name(g.settings.episode, floor),
            what: "Given by admin".into(),
            item: given.first().copied().filter(|_| set.is_none()),
            note: set.unwrap_or_default().into(),
        });
        tracing::info!(guild_card, item = %what, "item given from the console");
        Ok(format!("{what} is at {player}'s feet"))
    }

    /// The tracked character of a player in a team, for the item picker's warnings.
    pub fn tracked_character(&self, guild_card: u32) -> Option<&Character> {
        let Some(Room::Game(id)) = self.find(guild_card) else {
            return None;
        };
        let g = &self.games[&id];
        let (cid, _) = g
            .slots
            .members()
            .find(|(_, m)| m.guild_card == guild_card)?;
        g.items.character(cid)
    }

    /// The stats of a player in a team, and of the mag it wears.
    pub fn player_character(&self, guild_card: u32) -> Option<CharacterView> {
        let Some(Room::Game(id)) = self.find(guild_card) else {
            return None;
        };
        let g = &self.games[&id];
        let mut members = g.slots.members();
        let (cid, _) = members.find(|(_, m)| m.guild_card == guild_card)?;
        let live = g.items.growth.is_some();
        let (c, mag) = (g.items.character(cid)?, g.items.mag(cid));
        Some(CharacterView::new(c, mag, &self.item_names, live))
    }

    /// A player's tracked inventory (names from the imported item names, when there).
    pub fn player_inventory(&self, guild_card: u32) -> Result<Vec<ItemView>, String> {
        let Some(Room::Game(id)) = self.find(guild_card) else {
            return Err("items are tracked in teams; that player is not in one".into());
        };
        let g = &self.games[&id];
        let (cid, _) = g
            .slots
            .members()
            .find(|(_, m)| m.guild_card == guild_card)
            .ok_or("that player is not in a team")?;
        let inv = g.items.inventory(cid).ok_or("no tracked inventory")?;
        Ok(inv
            .iter()
            .map(|i| ItemView::new(i, &self.item_names))
            .collect())
    }

    /// The same as text, one line per item, for the console's `items` command.
    pub fn player_items(&self, guild_card: u32) -> Result<String, String> {
        let items = self.player_inventory(guild_card)?;
        if items.is_empty() {
            return Ok("empty inventory".into());
        }
        Ok(items
            .iter()
            .map(|i| {
                let count = i.count.map(|c| format!(" x{c}")).unwrap_or_default();
                format!("{}  {}{count}  {}", i.id, i.name, i.hex)
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }

    /// A text message (0xB0) to one online player.
    pub fn message_player(&self, guild_card: u32, message: &str) -> bool {
        self.online.get(&guild_card).is_some_and(|o| {
            o.out
                .send(gc_game::text_message(format!("\tE{message}").as_bytes()));
            true
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_details() {
        let item = |b: &[u8]| {
            let mut i = [0u8; 0x14];
            i[..b.len()].copy_from_slice(b);
            item_detail(&i)
        };
        assert_eq!(
            item(&[0, 1, 0, 9, 0, 0, 1, 20, 5, 35]),
            "+9 · Native 20% · Hit 35%"
        );
        assert_eq!(item(&[0, 1, 0, 0, 0x80]), "untekked");
        assert_eq!(item(&[1, 1, 3, 0, 0, 4]), "4 slots");
        assert_eq!(item(&[1, 2, 3, 0, 0, 0, 5, 0, 12]), "+5 DFP · +12 EVP");
        assert_eq!(item(&[0, 1, 0, 0, 5]), "Heart");
        assert_eq!(item(&[3, 2, 14, 0, 0]), "level 15");
        assert_eq!(item(&[3, 0, 0, 0, 0, 5]), "");
    }

    #[test]
    fn floors_by_episode() {
        assert_eq!(floor_name(1, 0), "Pioneer 2");
        assert_eq!(floor_name(1, 11), "Dragon");
        assert_eq!(floor_name(2, 0), "Lab");
        assert_eq!(floor_name(2, 17), "Control Tower");
        assert_eq!(floor_name(1, 40), "Floor 40");
    }
}
