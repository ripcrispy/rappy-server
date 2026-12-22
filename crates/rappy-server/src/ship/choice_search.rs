//! Choice search (0xC0 options, 0xC2 own settings, 0xC3 search → 0xC4): find online players by level, class and
//! preferred game mode. Categories and matching rules are newserv's (`ChoiceSearch.cc`), minus "Platform" (every
//! player here is on GC Ep I&II). Players who disabled choice search, or who block the searcher, are never listed.

use super::{Room, Ship};
use crate::characters;
use rappy_protocol::gc_card::{self, ChoiceConfig, ChoiceResult};
use rappy_protocol::gc_lobby;
use std::net::SocketAddrV4;

const LEVEL: u16 = 0x0001;
const CLASS: u16 = 0x0002;
/// High byte set: the player may change this one at any time (newserv `CommandFormats.hh` C0).
const GAME_MODE: u16 = 0x0204;

/// (category id, name, [(choice id, name)]).
type Category = (u16, &'static str, &'static [(u16, &'static str)]);

const OPTIONS: &[Category] = &[
    (
        LEVEL,
        "Level",
        &[
            (0x00, "Any"),
            (0x01, "Own level +/- 5"),
            (0x02, "Level 1-10"),
            (0x03, "Level 11-20"),
            (0x04, "Level 21-40"),
            (0x05, "Level 41-60"),
            (0x06, "Level 61-80"),
            (0x07, "Level 81-100"),
            (0x08, "Level 101-120"),
            (0x09, "Level 121-160"),
            (0x0A, "Level 161-200"),
        ],
    ),
    (
        CLASS,
        "Class",
        &[
            (0x00, "Any"),
            (0x10, "Hunter"),
            (0x01, "HUmar"),
            (0x02, "HUnewearl"),
            (0x03, "HUcast"),
            (0x0A, "HUcaseal"),
            (0x11, "Ranger"),
            (0x04, "RAmar"),
            (0x0C, "RAmarl"),
            (0x05, "RAcast"),
            (0x06, "RAcaseal"),
            (0x12, "Force"),
            (0x0B, "FOmar"),
            (0x07, "FOmarl"),
            (0x08, "FOnewm"),
            (0x09, "FOnewearl"),
        ],
    ),
    (
        GAME_MODE,
        "Game mode",
        &[
            (0x00, "Any"),
            (0x01, "Normal"),
            (0x02, "Hard"),
            (0x03, "Very Hard"),
            (0x04, "Ultimate"),
            (0x05, "Battle"),
            (0x06, "Challenge"),
        ],
    ),
];

fn setting(config: &ChoiceConfig, category: u16) -> Option<u16> {
    config
        .iter()
        .find(|&&(c, _)| c == category)
        .map(|&(_, v)| v)
}

/// newserv's per-category match. `searcher_level` is None if the searcher is in no room (then "own level" fails).
fn matches(
    category: u16,
    choice: u16,
    data: &[u8],
    searcher_level: Option<u32>,
    target: Option<&ChoiceConfig>,
) -> bool {
    if choice == 0 {
        return true;
    }
    match category {
        LEVEL => {
            let l = characters::level(data);
            match choice {
                0x01 => searcher_level.is_some_and(|s| l.abs_diff(s) <= 5),
                0x02 => l <= 10,
                0x03 => (11..=20).contains(&l),
                0x04 => (21..=40).contains(&l),
                0x05 => (41..=60).contains(&l),
                0x06 => (61..=80).contains(&l),
                0x07 => (81..=100).contains(&l),
                0x08 => (101..=120).contains(&l),
                0x09 => (121..=160).contains(&l),
                0x0A => (161..=200).contains(&l),
                _ => false,
            }
        }
        CLASS => {
            let flags = characters::class_flags(data);
            match choice {
                0x10 => flags & 0x20 != 0,
                0x11 => flags & 0x40 != 0,
                0x12 => flags & 0x80 != 0,
                c => u16::from(characters::class(data)) + 1 == c,
            }
        }
        GAME_MODE => target
            .and_then(|t| setting(t, GAME_MODE))
            .is_none_or(|t| t == 0 || t == choice),
        // Categories we do not offer (e.g. newserv's "Platform"): everyone here matches.
        _ => true,
    }
}

impl Ship {
    /// 0xC0: the categories, each followed by its choices.
    pub fn choice_options(&self) -> Vec<u8> {
        let mut options: Vec<(u16, u16, &[u8])> = Vec::new();
        for &(id, name, choices) in OPTIONS {
            options.push((0, id, name.as_bytes()));
            options.extend(choices.iter().map(|&(c, n)| (id, c, n.as_bytes())));
        }
        gc_card::choice_options(&options)
    }

    /// 0xC2: the player's own settings (None = choice search disabled for them).
    pub fn set_choice(&mut self, guild_card: u32, config: Option<ChoiceConfig>) {
        if let Some(o) = self.online.get_mut(&guild_card) {
            o.choice = config;
        }
    }

    /// 0xC3 → 0xC4: everyone in a lobby or game who matches `config`, at most 32.
    pub fn choice_search(
        &self,
        searcher: u32,
        config: &ChoiceConfig,
        reconnect: SocketAddrV4,
    ) -> Vec<u8> {
        let rooms = self
            .lobbies
            .iter()
            .enumerate()
            .map(|(i, l)| (Room::Lobby(i), l))
            .chain(self.games.iter().map(|(&id, g)| (Room::Game(id), &g.slots)));
        let members: Vec<_> = rooms
            .flat_map(|(room, slots)| slots.members().map(move |(_, m)| (room, m)))
            .collect();
        let searcher_level = members
            .iter()
            .find(|(_, m)| m.guild_card == searcher)
            .map(|(_, m)| characters::level(&m.char_data[..]));
        let ship = String::from_utf8_lossy(&self.name);
        let mut found = Vec::new();
        for (room, m) in &members {
            let Some(o) = self.online.get(&m.guild_card) else {
                continue;
            };
            let Some(target_config) = &o.choice else {
                continue;
            }; // disabled
            if m.guild_card == searcher || o.blocked.contains(&searcher) {
                continue;
            }
            let data = &m.char_data[..];
            if !config.iter().all(|&(cat, choice)| {
                cat == 0 || matches(cat, choice, data, searcher_level, Some(target_config))
            }) {
                continue;
            }
            let info = format!(
                "{} Lv{}\n{}\n",
                characters::CLASS_NAMES
                    .get(usize::from(characters::class(data)))
                    .unwrap_or(&"?"),
                characters::level(data),
                characters::SECTION_IDS
                    .get(usize::from(gc_card_section(data)))
                    .unwrap_or(&"?"),
            );
            let (location, lobby_ref) = match room {
                Room::Lobby(i) => (
                    format!("BLOCK01-{:02},,BLOCK01,{ship}", i + 1).into_bytes(),
                    Some((gc_lobby::LOBBY_MENU_ID, *i as u32 + 1)),
                ),
                Room::Game(id) => {
                    let name = self.games.get(id).map_or(&[][..], |g| &g.settings.name);
                    let name = name
                        .strip_prefix(b"\t")
                        .map_or(name, |n| n.get(1..).unwrap_or(n));
                    let mut l = name.to_vec();
                    l.extend_from_slice(format!(",,BLOCK01,{ship}").as_bytes());
                    (l, None)
                }
            };
            found.push((
                m.guild_card,
                gc_lobby::char_name(&m.char_data).to_vec(),
                info,
                location,
                lobby_ref,
            ));
            if found.len() == gc_card::CHOICE_RESULTS_MAX {
                break;
            }
        }
        let results: Vec<ChoiceResult<'_>> = found
            .iter()
            .map(|(gc, name, info, location, lobby_ref)| ChoiceResult {
                guild_card: *gc,
                name,
                info: info.as_bytes(),
                location,
                reconnect,
                lobby_ref: *lobby_ref,
            })
            .collect();
        gc_card::choice_results(&results)
    }
}

fn gc_card_section(data: &[u8]) -> u8 {
    data[0x3A0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_match_like_newserv() {
        let mut d = vec![0u8; 0x41C];
        d[0x364] = 11; // stored level 11 = level 12
        d[0x3A1] = 0; // HUmar
        d[0x380 + 0x24] = 0x20 | 0x01; // hunter flag
        assert!(matches(LEVEL, 0x03, &d, None, None), "11-20");
        assert!(!matches(LEVEL, 0x02, &d, None, None));
        assert!(
            matches(LEVEL, 0x01, &d, Some(17), None) && !matches(LEVEL, 0x01, &d, Some(18), None)
        );
        assert!(!matches(LEVEL, 0x01, &d, None, None), "own level unknown");
        assert!(matches(CLASS, 0x10, &d, None, None) && !matches(CLASS, 0x11, &d, None, None));
        assert!(matches(CLASS, 0x01, &d, None, None) && !matches(CLASS, 0x02, &d, None, None));
        let wants_battle: ChoiceConfig = [(GAME_MODE, 5), (0, 0), (0, 0), (0, 0), (0, 0)];
        let no_pref: ChoiceConfig = [(0, 0); 5];
        assert!(matches(GAME_MODE, 5, &d, None, Some(&wants_battle)));
        assert!(!matches(GAME_MODE, 4, &d, None, Some(&wants_battle)));
        assert!(
            matches(GAME_MODE, 4, &d, None, Some(&no_pref)),
            "no preference matches anything"
        );
        assert!(
            matches(0x0003, 4, &d, None, None),
            "unoffered category ignored"
        );
    }
}
