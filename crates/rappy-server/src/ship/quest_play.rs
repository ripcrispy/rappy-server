//! Online quests in a game (newserv `on_A2`, `on_10_quest_menu`, `set_lobby_quest`, `on_13_A7_V3_V4`, `on_AC_V3_BB`,
//! `on_A9`): category menu → quest menu → every member downloads the files (4 chunks in flight, one more per 0x13
//! acknowledgement) → each sends 0xAC when ready → the server sends 0xAC to all and the quest starts together.
//! Nobody may join while the menu is open or a quest is loaded, except a quest marked joinable (`join_quest`).

use super::{Place, Room, Ship};
use crate::quest_condition::Env;
use crate::quests::{Mode, Quest};
use rappy_protocol::gc_game;
use rappy_protocol::gc_quest::{self, MenuEntry};
use std::sync::Arc;

/// Quest state of one game.
#[derive(Default)]
pub(super) struct GameQuest {
    /// A member has the quest menu open (cleared by the leader's 0xA9 or a chosen quest).
    pub selecting: bool,
    pub quest: Option<Arc<Quest>>,
    /// Members still downloading/parsing the quest (no 0xAC yet).
    pub loading: [bool; gc_game::MAX_GAME_PLAYERS],
    /// Players entering while the quest runs.
    pub joining: [Joining; gc_game::MAX_GAME_PLAYERS],
}

/// How far a player joining a running quest is (`join_quest`), or entering an empty team (only `Ready`, `open_teams`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Joining {
    #[default]
    No,
    /// Loading the game itself.
    Entering,
    /// Downloading and loading the quest.
    Files,
    /// Loaded; gets the game's state when it answers the ping.
    Ready,
}

impl GameQuest {
    pub fn someone_joining(&self) -> bool {
        self.joining.iter().any(|&j| j != Joining::No)
    }

    /// Entering while the quest runs, and not in it yet.
    pub fn is_joining(&self, client: u8) -> bool {
        self.joining[usize::from(client)] != Joining::No
    }

    /// No quest is being chosen or started, and one that runs allows joining.
    pub fn can_join(&self) -> bool {
        let open = self.quest.as_ref().is_none_or(|q| q.joinable);
        open && !self.selecting && !self.loading.iter().any(|&l| l)
    }

    fn receiving_files(&self, id: u8) -> bool {
        self.loading[usize::from(id)] || self.joining[usize::from(id)] == Joining::Files
    }
}

fn lobby_box(text: &[u8]) -> Vec<u8> {
    gc_game::message_box(text)
}

/// What a game's players may do with a quest, from its unlock conditions (newserv `quest_include_condition`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// `available_if` fails for some player: not listed.
    Hidden,
    /// `enabled_if` fails for some player: listed, but cannot be started.
    Locked,
    Open,
}

impl Ship {
    /// 0xA2 from a member: the category menu for the game's mode and episode, or a message box.
    pub fn quest_menu_open(&mut self, (room, _): Place) -> Vec<u8> {
        let Room::Game(gid) = room else {
            return lobby_box(b"\tEQuests are not available\nin lobbies.");
        };
        let Some(g) = self.games.get(&gid) else {
            return lobby_box(b"\tEQuests are not available\nin lobbies.");
        };
        if g.quest.quest.is_some() {
            return lobby_box(b"\tEA quest is already\nin progress.");
        }
        let (episode, mode) = (g.settings.episode, g.settings.mode);
        let cats = self.visible_categories(gid, mode, episode);
        if cats.is_empty() {
            return lobby_box(b"\tENo quests are available.");
        }
        self.games
            .get_mut(&gid)
            .expect("checked above")
            .quest
            .selecting = true;
        let menu_id = if episode == 2 {
            gc_quest::CATEGORIES_EP2
        } else {
            gc_quest::CATEGORIES_EP1
        };
        let entries: Vec<MenuEntry<'_>> = (0u32..)
            .zip(&cats)
            .map(|(i, c)| MenuEntry {
                menu_id,
                item_id: i,
                name: c.as_bytes(),
                summary: b"",
            })
            .collect();
        gc_quest::quest_menu(&entries)
    }

    /// (game id, episode, mode) of a game room.
    fn game_kind(&self, room: Room) -> Option<(u32, u8, Mode)> {
        let Room::Game(gid) = room else { return None };
        self.games
            .get(&gid)
            .map(|g| (gid, g.settings.episode, g.settings.mode))
    }

    /// Whether every player in the game passes the quest's conditions.
    fn access(&self, gid: u32, q: &Quest) -> Access {
        let Some(g) = self.games.get(&gid) else {
            return Access::Hidden;
        };
        let num_players = g.slots.count();
        let mut access = Access::Open;
        for (_, m) in g.slots.members() {
            let (ep1_cleared, ep2_cleared) = self
                .online
                .get(&m.guild_card)
                .map_or((0, 0), |o| o.challenge_cleared);
            let env = Env {
                num_players,
                event: g.event,
                section_id: gc_game::section_id(&m.char_data),
                ep1_cleared,
                ep2_cleared,
            };
            if q.available_if.as_ref().is_some_and(|c| !c.holds(&env)) {
                return Access::Hidden;
            }
            if q.enabled_if.as_ref().is_some_and(|c| !c.holds(&env)) {
                access = Access::Locked;
            }
        }
        access
    }

    /// The game's quests in a category, without the hidden ones.
    fn visible_quests(&self, gid: u32, mode: Mode, episode: u8, category: &str) -> Vec<Arc<Quest>> {
        self.quests
            .in_category(mode, episode, category)
            .into_iter()
            .filter(|q| self.access(gid, q) != Access::Hidden)
            .cloned()
            .collect()
    }

    /// Categories with at least one quest this game can see; menu item ids index this list.
    fn visible_categories(&self, gid: u32, mode: Mode, episode: u8) -> Vec<String> {
        self.quests
            .categories(mode, episode)
            .into_iter()
            .filter(|c| !self.visible_quests(gid, mode, episode, c).is_empty())
            .map(str::to_string)
            .collect()
    }

    fn category_name(&self, gid: u32, episode: u8, mode: Mode, item: u32) -> Option<String> {
        let cats = self.visible_categories(gid, mode, episode);
        cats.into_iter().nth(usize::try_from(item).ok()?)
    }

    /// The quest the menu ids point at, if it fits this game: same episode and same mode (a battle game loads only
    /// battle quests and a normal game none, as newserv `set_lobby_quest`).
    /// Hidden quests do not exist for this game.
    fn menu_quest(
        &self,
        gid: u32,
        episode: u8,
        mode: Mode,
        menu: u32,
        item: u32,
    ) -> Option<Arc<Quest>> {
        let want = if episode == 2 {
            gc_quest::QUESTS_EP2
        } else {
            gc_quest::QUESTS_EP1
        };
        let q = self.quests.get(item)?;
        (menu == want
            && q.episode == episode
            && q.mode == mode
            && self.access(gid, q) != Access::Hidden)
            .then(|| q.clone())
    }

    /// 0x09 on a quest-menu entry: 0xA3 with the category name or the quest description.
    pub fn quest_menu_info(&self, (room, _): Place, menu: u32, item: u32) -> Option<Vec<u8>> {
        let (gid, episode, mode) = self.game_kind(room)?;
        let (text, stage) = if matches!(menu, gc_quest::CATEGORIES_EP1 | gc_quest::CATEGORIES_EP2) {
            (self.category_name(gid, episode, mode, item)?, 0)
        } else {
            let q = self.menu_quest(gid, episode, mode, menu, item)?;
            (q.description.clone(), q.stage.unwrap_or(0))
        };
        Some(gc_quest::quest_info(format!("\tE{text}").as_bytes(), stage))
    }

    /// 0x10 in a game: a category opens its quest list (returned); a quest starts loading for every member.
    pub fn quest_menu_select(&mut self, (room, _): Place, menu: u32, item: u32) -> Option<Vec<u8>> {
        let (gid, episode, mode) = self.game_kind(room)?;
        if matches!(menu, gc_quest::CATEGORIES_EP1 | gc_quest::CATEGORIES_EP2) {
            let cat = self.category_name(gid, episode, mode, item)?;
            let quests = self.visible_quests(gid, mode, episode, &cat);
            let menu_id = if episode == 2 {
                gc_quest::QUESTS_EP2
            } else {
                gc_quest::QUESTS_EP1
            };
            let entries: Vec<MenuEntry<'_>> = quests
                .iter()
                .map(|q| MenuEntry {
                    menu_id,
                    item_id: q.number,
                    name: q.name.as_bytes(),
                    summary: q.summary.as_bytes(),
                })
                .collect();
            return Some(gc_quest::quest_menu(&entries));
        }
        let Some(q) = self.menu_quest(gid, episode, mode, menu, item) else {
            return Some(lobby_box(b"\tEThat quest does not exist."));
        };
        if self.access(gid, &q) == Access::Locked {
            return Some(lobby_box(
                b"\tEThis quest has not\nbeen unlocked for\nall players in this\ngame.",
            ));
        }
        let g = self.games.get_mut(&gid)?;
        if g.quest.quest.is_some() {
            return Some(lobby_box(b"\tEA quest is already\nin progress."));
        }
        if g.loading.iter().any(|&l| l) {
            return Some(lobby_box(
                b"\tEA player is still joining.\nPlease try again in a moment.",
            ));
        }
        g.quest.selecting = false;
        g.quest.quest = Some(q.clone());
        for (id, m) in g.slots.members() {
            g.quest.loading[usize::from(id)] = true;
            let language = self.online.get(&m.guild_card).map_or(1, |o| o.language);
            send_files(&q, language, &m.out);
        }
        None
    }

    /// 0x13 from a member: chunk `index` of `filename` arrived; send the one 4 places further on, if any.
    pub fn quest_chunk_ack(&self, (room, me): Place, filename: &[u8], index: u8) {
        let Room::Game(gid) = room else { return };
        let Some(g) = self.games.get(&gid) else {
            return;
        };
        let (Some(q), true) = (&g.quest.quest, g.quest.receiving_files(me)) else {
            return;
        };
        let Some(Some(member)) = g.slots.slots.get(usize::from(me)) else {
            return;
        };
        let language = self
            .online
            .get(&member.guild_card)
            .map_or(1, |o| o.language);
        let data = if filename == q.bin_name().as_bytes() {
            q.bin_for(language)
        } else if filename == q.dat_name().as_bytes() {
            &q.dat
        } else {
            return;
        };
        let next = usize::from(index) + gc_quest::CHUNKS_IN_FLIGHT;
        if let (Some(chunk), Some(Some(m))) = (
            data.chunks(gc_quest::CHUNK_LEN).nth(next),
            g.slots.slots.get(usize::from(me)),
        ) {
            m.out
                .send(gc_quest::file_chunk(filename, next as u8, chunk));
        }
    }

    /// 0xAC from a member: it is ready; when every member is, all get 0xAC and the quest starts.
    pub fn quest_ready(&mut self, (room, me): Place) {
        let Room::Game(gid) = room else { return };
        if self.joined_quest_loaded(gid, me) {
            return;
        }
        if let Some(g) = self.games.get_mut(&gid)
            && g.quest.quest.is_some()
            && g.quest.loading[usize::from(me)]
        {
            g.quest.loading[usize::from(me)] = false;
            self.quest_barrier(gid);
        }
    }

    /// Send 0xAC to everyone once nobody is loading the quest (also checked when a loading member leaves).
    pub(super) fn quest_barrier(&mut self, gid: u32) {
        let Some(g) = self.games.get(&gid) else {
            return;
        };
        if g.quest.quest.is_none() || g.quest.loading.iter().any(|&l| l) || g.slots.count() == 0 {
            return;
        }
        let start = gc_quest::quest_barrier();
        for (_, m) in g.slots.members() {
            m.out.send(start.clone());
        }
        self.quest_map_started(gid);
    }

    /// A quest is loaded in the player's game.
    pub fn quest_loaded(&self, (room, _): Place) -> bool {
        matches!(room, Room::Game(gid) if self.games.get(&gid).is_some_and(|g| g.quest.quest.is_some()))
    }

    /// 0xA9 (quest menu closed without a choice): the leader's unlocks joining again (newserv `on_A9`).
    pub fn quest_menu_closed(&mut self, (room, me): Place) {
        if let Room::Game(gid) = room
            && let Some(g) = self.games.get_mut(&gid)
            && g.slots.leader == me
        {
            g.quest.selecting = false;
        }
    }

    /// 0xA4 download menu: the download categories (from the main menu, newserv `send_quest_categories_menu` with
    /// `QuestMenuType::DOWNLOAD`; the same menu ids as online quests, told apart by not being in a game).
    pub fn download_menu(&self) -> Vec<u8> {
        let cats = self.quests.download_categories();
        let entries: Vec<MenuEntry<'_>> = (0u32..)
            .zip(&cats)
            .map(|(i, c)| MenuEntry {
                menu_id: gc_quest::CATEGORIES_EP1,
                item_id: i,
                name: c.as_bytes(),
                summary: b"",
            })
            .collect();
        gc_quest::download_menu(&entries)
    }

    /// 0x10 in the download menus: a category's quest list (0xA4), or the quest to send.
    pub fn download_select(&self, menu: u32, item: u32) -> Download {
        if menu == gc_quest::CATEGORIES_EP1 {
            let cats = self.quests.download_categories();
            let Some(cat) = usize::try_from(item).ok().and_then(|i| cats.get(i)) else {
                return Download::Nothing;
            };
            let quests = self.quests.download_quests(cat);
            let entries: Vec<MenuEntry<'_>> = quests
                .iter()
                .map(|q| MenuEntry {
                    menu_id: download_menu_id(q),
                    item_id: q.number,
                    name: q.name.as_bytes(),
                    summary: q.summary.as_bytes(),
                })
                .collect();
            return Download::Menu(gc_quest::download_menu(&entries));
        }
        match self.quests.get(item) {
            Some(q) if q.mode == Mode::Download && download_menu_id(q) == menu => {
                Download::Quest(q.clone())
            }
            _ => Download::Nothing,
        }
    }

    /// 0x09 in the download menus: 0xA5 with the category name or the quest description.
    pub fn download_info(&self, menu: u32, item: u32) -> Option<Vec<u8>> {
        let text = if menu == gc_quest::CATEGORIES_EP1 {
            self.quests
                .download_categories()
                .get(usize::try_from(item).ok()?)?
                .to_string()
        } else {
            let q = self.quests.get(item)?;
            (q.mode == Mode::Download && download_menu_id(q) == menu)
                .then(|| q.description.clone())?
        };
        Some(gc_quest::download_info(format!("\tE{text}").as_bytes()))
    }
}

/// 0x44 and the first chunks of a quest's two files; the rest follow the client's 0x13 (`quest_chunk_ack`).
pub(super) fn send_files(q: &Quest, language: u8, out: &super::Outbox) {
    let (bin, dat) = (q.bin_name(), q.dat_name());
    for (name, data) in [(&bin, q.bin_for(language)), (&dat, &q.dat[..])] {
        out.send(gc_quest::open_file(
            q.name.as_bytes(),
            name.as_bytes(),
            data.len() as u32,
        ));
        let chunks = data.chunks(gc_quest::CHUNK_LEN);
        for (i, chunk) in chunks.take(gc_quest::CHUNKS_IN_FLIGHT).enumerate() {
            out.send(gc_quest::file_chunk(name.as_bytes(), i as u8, chunk));
        }
    }
}

/// What a choice in the download menus leads to.
pub enum Download {
    Menu(Vec<u8>),
    Quest(Arc<Quest>),
    Nothing,
}

fn download_menu_id(q: &Quest) -> u32 {
    if q.episode == 2 {
        gc_quest::QUESTS_EP2
    } else {
        gc_quest::QUESTS_EP1
    }
}

/// 0xA6 + the first chunks (0xA7) of a download quest's two files; the rest follow the client's 0xA7 acknowledgements
/// (`download_chunk`).
pub fn start_download(q: &Quest) -> Vec<Vec<u8>> {
    let Some((bin, dat)) = &q.download else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, data) in [(q.bin_name(), bin), (q.dat_name(), dat)] {
        out.push(gc_quest::open_download(
            q.name.as_bytes(),
            name.as_bytes(),
            data.len() as u32,
        ));
        for (i, chunk) in data
            .chunks(gc_quest::CHUNK_LEN)
            .take(gc_quest::CHUNKS_IN_FLIGHT)
            .enumerate()
        {
            out.push(gc_quest::download_chunk(name.as_bytes(), i as u8, chunk));
        }
    }
    out
}

/// The chunk an 0xA7 acknowledgement of `index` releases (4 places further on), if any.
pub fn download_chunk(q: &Quest, filename: &[u8], index: u8) -> Option<Vec<u8>> {
    let (bin, dat) = q.download.as_ref()?;
    let data = if filename == q.bin_name().as_bytes() {
        bin
    } else if filename == q.dat_name().as_bytes() {
        dat
    } else {
        return None;
    };
    let next = usize::from(index) + gc_quest::CHUNKS_IN_FLIGHT;
    let chunk = data.chunks(gc_quest::CHUNK_LEN).nth(next)?;
    Some(gc_quest::download_chunk(filename, next as u8, chunk))
}
