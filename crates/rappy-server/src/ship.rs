//! Ship state: who is online, who is in which lobby or game. One block: 15 lobbies of 12, any number of 4-player games.
//!
//! Guarded by a std mutex held only for short, non-async sections; packets to other players are queued with
//! `try_send`, never awaited, so one slow client cannot stall a room.

pub(crate) mod admin_view;
pub mod chat_commands;
mod choice_search;
mod drops;
mod join_quest;
pub mod open_teams;
mod quest_play;
pub use admin_view::{
    CharacterView, ItemView, LobbyView, PlayerView, QuestView, Snapshot, TeamView, floor_name,
};
pub use quest_play::{Download, download_chunk, start_download};
mod trade;

use crate::config::InformationEntry;
use crate::moderation::IpNet;
use crate::quests::QuestIndex;
use crate::word_filter::WordFilter;
use rappy_protocol::gc;
use rappy_protocol::gc_card;
use rappy_protocol::gc_char;
use rappy_protocol::gc_game::{self, GameListEntry, GamePlayer, JoinGame, MAX_GAME_PLAYERS};
use rappy_protocol::gc_lobby::{self, CharData, LOBBY_COUNT, LobbyPlayer, MAX_LOBBY_PLAYERS};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};

/// The single block this ship has for now.
pub const BLOCK: u8 = 1;

pub type ShipHandle = Arc<Mutex<Ship>>;

/// A client's outgoing queue (plaintext packets; the connection's writer task encrypts them).
#[derive(Clone)]
pub struct Outbox {
    pub tx: mpsc::Sender<Vec<u8>>,
    /// Disconnect the session now (its queue overflowed, or moderation kicked it).
    pub kill: Arc<Notify>,
}

impl Outbox {
    /// Queue a packet. A client whose queue is full is disconnected rather than allowed to fall behind,
    /// because dropping room packets would desync it.
    pub fn send(&self, p: Vec<u8>) {
        if self.tx.try_send(p).is_err() {
            self.kill.notify_one();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Room {
    /// Lobby index 0..15.
    Lobby(usize),
    /// Game id.
    Game(u32),
}

/// Where a client is: room and client id within it.
pub type Place = (Room, u8);

struct Member {
    guild_card: u32,
    char_data: Box<CharData>,
    out: Outbox,
}

struct Slots {
    slots: Vec<Option<Member>>,
    leader: u8,
}

impl Slots {
    fn new(capacity: usize) -> Self {
        Self {
            slots: (0..capacity).map(|_| None).collect(),
            leader: 0,
        }
    }

    fn count(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    /// 0 for an empty slot.
    fn guild_card(&self, id: u8) -> u32 {
        let slot = self.slots.get(usize::from(id)).and_then(Option::as_ref);
        slot.map_or(0, |m| m.guild_card)
    }

    fn is_full(&self) -> bool {
        self.count() == self.slots.len()
    }

    /// Put a member in the lowest free slot; the first member becomes leader.
    fn insert(&mut self, m: Member) -> u8 {
        let id = self
            .slots
            .iter()
            .position(Option::is_none)
            .expect("caller checked for room") as u8;
        if self.count() == 0 {
            self.leader = id;
        }
        self.slots[id as usize] = Some(m);
        id
    }

    fn members(&self) -> impl Iterator<Item = (u8, &Member)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.as_ref().map(|m| (i as u8, m)))
    }

    fn lobby_players(&self, online: &HashMap<u32, Online>) -> Vec<LobbyPlayer<'_>> {
        self.members()
            .map(|(id, m)| LobbyPlayer {
                client_id: id,
                guild_card: m.guild_card,
                char_data: &m.char_data,
                name_color: gc_char::shown_name_color(
                    &m.char_data,
                    online.get(&m.guild_card).is_some_and(Online::is_marked),
                ),
            })
            .collect()
    }
}

/// What the creator chose (validated by the caller) plus server-generated randomness.
pub struct GameSettings {
    pub name: Vec<u8>,
    pub password: Vec<u8>,
    pub difficulty: u8,
    pub episode: u8,
    pub variations: [u32; 32],
    pub random_seed: u32,
    /// Normal, battle or challenge.
    pub mode: crate::quests::Mode,
}

struct Game {
    slots: Slots,
    settings: GameSettings,
    section_id: u8,
    /// Members that have not sent 0x6F yet; nobody may join while any are loading.
    loading: [bool; MAX_GAME_PLAYERS],
    quest: quest_play::GameQuest,
    /// Each member's side of an item trade in progress.
    trades: [Option<trade::Pending>; MAX_GAME_PLAYERS],
    /// Holiday event, from the lobby it was made in; quests read it as `V_Event`.
    event: u8,
    /// Floor items and inventories (`items`).
    items: crate::items::Tracker,
    /// Enemies and boxes of the running map (`map_state`); None without imported maps.
    map: Option<crate::map_state::MapState>,
    /// When the running Challenge stage began, until its time is reported.
    stage_started: Option<std::time::Instant>,
    /// Quest flags (difficulty, flag) changed in this game, for players joining a running quest.
    quest_flags: BTreeMap<(u8, u16), bool>,
    /// Each member's latest 6x70, for the same.
    player_syncs: [Option<Vec<u8>>; MAX_GAME_PLAYERS],
    /// One-person game (`$solo`): nobody else may join. The GC client has no such play mode (Blue Burst's "One
    /// Person" mode is a client option), so the server keeps it.
    solo: bool,
    /// Lowest and highest level that may join (`$minlevel`, `$maxlevel`).
    levels: (u32, u32),
    /// Whose team stays open when everyone has left: its creator's, until `$persist` turns that off.
    kept_by: Option<u32>,
    empty_since: Option<std::time::Instant>,
    /// One switch opens a door that needs several (`$swa`).
    door_help: bool,
}

impl Game {
    /// Put a member in a slot with its inventory and Meseta.
    fn enter(&mut self, m: Member, creator: bool) -> u8 {
        let inventory = gc_char::inventory_items(&m.char_data);
        let meseta = gc_char::meseta(&m.char_data);
        let character = crate::growth::Character::new(&m.char_data);
        let mut worn = gc_char::equipped(&m.char_data).into_iter();
        let mag = worn.find(|&at| inventory[at][0] == 2);
        let id = self.slots.insert(m);
        self.items.join(id, inventory, creator);
        self.items.set_meseta(id, meseta);
        self.items.set_character(id, character, mag);
        id
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinGameError {
    NotFound,
    Full,
    Loading,
    WrongPassword,
    Quest,
    Solo,
    /// The game's lowest and highest level.
    Level(u32, u32),
}

impl JoinGameError {
    /// Message-box text shown to the player (`\tE` = English text marker).
    pub fn message(self) -> Vec<u8> {
        let text: &[u8] = match self {
            Self::NotFound => b"\tEThat game no longer exists.",
            Self::Full => b"\tEThat game is full.",
            Self::Loading => b"\tEA player is joining that game.\nPlease try again in a moment.",
            Self::WrongPassword => b"\tEIncorrect password.",
            Self::Quest => b"\tEThat game is playing\na quest.",
            Self::Solo => b"\tEThat is a one-person\ngame.",
            Self::Level(min, max) => {
                let levels = chat_commands::level_range(min, max);
                return format!("\tEThat game is for\nlevel {levels}.").into_bytes();
            }
        };
        text.to_vec()
    }
}

/// A logged-in session, reachable by guild card for moderation, mail and search.
struct Online {
    out: Outbox,
    ip: IpAddr,
    /// From the latest 0x61/0x98: the character's name, the senders it blocks and its mail auto-reply. Empty until
    /// the first 0x61.
    name: Vec<u8>,
    blocked: Vec<u32>,
    auto_reply: Option<Vec<u8>>,
    /// Shown to the room through 0xD8; from 0x61/0x98, changed by 0xD9.
    info_board: Vec<u8>,
    /// Lobby arrow colour (0x89 / `$arrow`); 0 = none.
    arrow: u32,
    /// Has the moderator role (read at login and by `moderation::enforce`).
    moderator: bool,
    /// `$gm hide`: a moderator playing unnoticed, for this session.
    hide_marker: bool,
    /// The floor the player last reported in a game (6x1F/6x21); None outside games. For the admin console.
    floor: Option<u32>,
    /// Where on that floor (x, z), once the player has moved there.
    position: Option<(f32, f32)>,
    /// Item commands from this player that did not add up (`items`), this session.
    item_warnings: u32,
    /// Client language from the login (0 Japanese, 1 English, 2 German, 3 French, 4 Spanish), for quest files.
    language: u8,
    /// Online challenge stages cleared (Ep I, Ep II bit sets), for quest unlock conditions; from 0x61/0x98.
    challenge_cleared: (u16, u8),
    /// Choice-search settings (0x61/0x98, 0xC2); None = the player opted out of choice search.
    choice: Option<gc_card::ChoiceConfig>,
}

impl Online {
    /// Shown as a moderator: orange arrow and name.
    fn is_marked(&self) -> bool {
        self.moderator && !self.hide_marker
    }

    /// The arrow others see. Orange is for moderators.
    fn shown_arrow(&self) -> u32 {
        match self.arrow {
            _ if self.is_marked() => gc_lobby::ARROW_ORANGE,
            gc_lobby::ARROW_ORANGE => 0,
            other => other,
        }
    }
}

/// What became of a simple mail.
#[derive(Debug, PartialEq, Eq)]
pub enum Mail {
    Delivered,
    Offline,
    /// The recipient blocks the sender; nobody is told (as newserv).
    Blocked,
}

/// One failed item check, for the admin console's suspicious-activity list.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ItemWarning {
    pub at: i64,
    pub guild_card: u32,
    pub player: String,
    pub team: String,
    pub reason: String,
    /// Blocked (`[items] enforce`) rather than only logged.
    pub blocked: bool,
}

const ITEM_LOG_KEEP: usize = 200;

/// Count a failed item check for the player and keep it in the log (fields, not `&mut self`: callers hold a game).
fn record_item_warning(
    online: &mut HashMap<u32, Online>,
    log: &mut std::collections::VecDeque<ItemWarning>,
    guild_card: u32,
    team: &[u8],
    reason: String,
    blocked: bool,
) {
    let player = online.get_mut(&guild_card).map_or_else(String::new, |o| {
        o.item_warnings += 1;
        let n = o
            .name
            .strip_prefix(b"\tE")
            .or(o.name.strip_prefix(b"\tJ"))
            .unwrap_or(&o.name);
        String::from_utf8_lossy(n).into_owned()
    });
    let t = team
        .strip_prefix(b"\tE")
        .or(team.strip_prefix(b"\tJ"))
        .unwrap_or(team);
    if log.len() == ITEM_LOG_KEEP {
        log.pop_front();
    }
    log.push_back(ItemWarning {
        at: crate::clock::now(),
        guild_card,
        player,
        team: String::from_utf8_lossy(t).into_owned(),
        reason,
        blocked,
    });
}

/// Turn what a game's item tracker saw into history rows. `left` is a member already taken out of its slot.
fn note_moves(
    rows: &mut Vec<crate::item_moves::Row>,
    online: &HashMap<u32, Online>,
    g: &mut Game,
    left: Option<(u8, &Member)>,
) {
    use crate::characters::display_name;
    use crate::items::What;
    for m in g.items.take_moves() {
        let gone = left.filter(|&(id, _)| id == m.client).map(|(_, m)| m);
        let Some(who) = gone.or(g
            .slots
            .slots
            .get(usize::from(m.client))
            .and_then(Option::as_ref))
        else {
            continue;
        };
        let floor = online.get(&who.guild_card).and_then(|o| o.floor);
        let what = match m.what {
            What::Joined => "Joined team",
            What::Left => "Left team",
            What::PickedUp => "Picked up",
            What::Dropped => "Dropped",
            What::Bought => "Bought",
            What::Received => "Received",
            What::Removed if g.trades[usize::from(m.client)].is_some() => "Traded",
            // Selling and banking look the same from here, and both are done on floor 0.
            What::Removed if floor == Some(0) => "Sold or banked",
            What::Removed => "Used up",
            What::Used => "Used",
            What::Fed => "Fed to mag",
        };
        let place = floor.filter(|_| m.item.is_some());
        rows.push(crate::item_moves::Row {
            at: m.at,
            guild_card: who.guild_card,
            player: display_name(gc_lobby::char_name(&who.char_data)),
            team: display_name(&g.settings.name),
            place: place.map_or_else(String::new, |f| {
                admin_view::floor_name(g.settings.episode, f)
            }),
            what: what.into(),
            item: m.item,
            note: match (m.item, m.carried) {
                (Some(_), _) => String::new(),
                (None, 1) => "with 1 item".into(),
                (None, n) => format!("with {n} items"),
            },
        });
    }
}

pub struct Ship {
    /// Shown in the HUD (header entry of the game list).
    pub name: Vec<u8>,
    lobbies: Vec<Slots>,
    games: BTreeMap<u32, Game>,
    next_game_id: u32,
    /// Logged-in sessions by guild card (= account id).
    online: HashMap<u32, Online>,
    muted: HashSet<u32>,
    /// IP/network bans in force, refreshed by `moderation::enforce`; checked by the accept loop.
    pub ip_bans: Vec<IpNet>,
    /// Information submenu entries from the config (already validated).
    pub information: Vec<InformationEntry>,
    /// For `$si` uptime.
    started: std::time::Instant,
    /// `gc_login.public_address`: the IP address "Meet" sends players to; None = the one each searcher connected to.
    pub public_address: Option<std::net::SocketAddrV4>,
    /// The ship listener (`gc_login.ship_bind`), whose port "Meet" needs. Set when it starts, not on a reload.
    pub ship_address: Option<std::net::SocketAddr>,
    /// `chat.filtered_words`, applied to room chat, mail and game names.
    pub word_filter: WordFilter,
    /// Operator-supplied online quests (content dir).
    pub quests: Arc<QuestIndex>,
    /// Item names (`game_data`, once imported); empty otherwise.
    pub item_names: Arc<crate::game_data::ItemNames>,
    /// What an operator can give players, and `[[items.sets]]`.
    pub catalog: Arc<crate::catalog::Catalog>,
    pub item_sets: Arc<Vec<crate::config::ItemSet>>,
    /// Level and mag tables (`growth`), once imported.
    pub growth: Option<Arc<crate::growth::Growth>>,
    /// `[items] enforce`: drop item commands that do not add up instead of only logging them.
    pub item_enforce: bool,
    /// `[items] keep_unequipped`: send the `keep_items` quest at login.
    pub keep_unequipped: bool,
    /// How long a game may take to accept that quest, before the login goes on without it.
    pub keep_items_wait: Duration,
    /// Guild cards whose game did not finish that quest: their next login goes without it.
    pub keep_items_failed: HashSet<u32>,
    /// Imported map files and drop tables (`map`, `loot`).
    pub maps: Option<crate::map::MapFiles>,
    pub drop_tables: Option<crate::loot::DropTables>,
    /// `[drops]`.
    pub drops: crate::config::DropsConfig,
    /// What is wrong or missing in the loaded content, for the console's dashboard (`reload::apply`).
    pub content_problems: Vec<String>,
    /// Why the last reload failed; None once one works.
    pub reload_problem: Option<String>,
    dice: crate::loot::Dice,
    /// Challenge stages finished since the connection task last saved them (`take_finished_stages`).
    finished_stages: Vec<crate::challenge::Run>,
    /// Item history rows since they were last saved (`take_item_moves`).
    item_moves: Vec<crate::item_moves::Row>,
    /// The last item checks that failed (newest last), for the admin console.
    item_log: std::collections::VecDeque<ItemWarning>,
    /// Holiday event of each lobby (newserv `Lobby::event`; names in `gc_lobby::EVENT_NAMES`).
    lobby_events: [u8; LOBBY_COUNT],
    /// `[events]` from the config, applied by `events::run`; None = events change only by `$event`.
    pub event_schedule: Option<crate::events::Schedule>,
}

impl Default for Ship {
    fn default() -> Self {
        Self::new(b"Rappy")
    }
}

impl Ship {
    pub fn new(name: &[u8]) -> Self {
        Self {
            content_problems: Vec::new(),
            reload_problem: None,
            name: name.to_vec(),
            lobbies: (0..LOBBY_COUNT)
                .map(|_| Slots::new(MAX_LOBBY_PLAYERS))
                .collect(),
            games: BTreeMap::new(),
            next_game_id: 1,
            online: HashMap::new(),
            muted: HashSet::new(),
            ip_bans: Vec::new(),
            information: Vec::new(),
            started: std::time::Instant::now(),
            public_address: None,
            ship_address: None,
            word_filter: WordFilter::default(),
            quests: Arc::default(),
            lobby_events: [0; LOBBY_COUNT],
            event_schedule: None,
            item_enforce: false,
            keep_unequipped: false,
            keep_items_wait: Duration::from_secs(10),
            keep_items_failed: HashSet::new(),
            finished_stages: Vec::new(),
            maps: None,
            drop_tables: None,
            drops: Default::default(),
            // Without OS randomness the drops are predictable, but the game goes on.
            dice: crate::loot::Dice::new(getrandom::u64().unwrap_or_default()),
            item_names: Arc::default(),
            catalog: Arc::default(),
            item_sets: Arc::default(),
            growth: None,
            item_log: std::collections::VecDeque::new(),
            item_moves: Vec::new(),
        }
    }

    /// Set one lobby's holiday event; its players see the change at once (0xDA). Games keep the event they were
    /// made with.
    pub fn set_lobby_event(&mut self, lobby: usize, event: u8) {
        let Some(slots) = self.lobbies.get(lobby) else {
            return;
        };
        self.lobby_events[lobby] = event;
        for (_, m) in slots.members() {
            m.out.send(gc_lobby::change_event(event));
        }
    }

    /// Set every lobby's holiday event (`$allevent`, the event schedule).
    pub fn set_all_lobby_events(&mut self, event: u8) {
        for lobby in 0..LOBBY_COUNT {
            self.set_lobby_event(lobby, event);
        }
    }

    /// Item history since the last call; the caller saves it (`item_moves`).
    pub fn take_item_moves(&mut self) -> Vec<crate::item_moves::Row> {
        std::mem::take(&mut self.item_moves)
    }

    /// Entering a room: games start on floor 0 (Pioneer 2 / the Lab); lobbies have none.
    fn set_room_floor(&mut self, guild_card: u32, floor: Option<u32>) {
        if let Some(o) = self.online.get_mut(&guild_card) {
            o.floor = floor;
            o.position = None;
        }
    }

    /// A floor a player reported (6x1F/6x21), for the admin console.
    pub fn set_floor(&mut self, guild_card: u32, floor: u32) {
        if let Some(o) = self.online.get_mut(&guild_card) {
            if o.floor != Some(floor) {
                o.position = None;
            }
            o.floor = Some(floor);
        }
    }

    pub fn set_position(&mut self, guild_card: u32, at: (f32, f32)) {
        if let Some(o) = self.online.get_mut(&guild_card) {
            o.position = Some(at);
        }
    }

    /// Players logged in (lobby, game or menus), for status displays.
    pub fn players_online(&self) -> usize {
        self.online.len()
    }

    pub fn lobby_event(&self, lobby: usize) -> u8 {
        self.lobby_events.get(lobby).copied().unwrap_or(0)
    }

    /// Mark a guild card online. False if it already is (one session per licence).
    pub fn login(&mut self, guild_card: u32, ip: IpAddr, out: Outbox) -> bool {
        if self.online.contains_key(&guild_card) {
            return false;
        }
        self.online.insert(
            guild_card,
            Online {
                out,
                ip,
                name: Vec::new(),
                blocked: Vec::new(),
                auto_reply: None,
                info_board: Vec::new(),
                arrow: 0,
                moderator: false,
                hide_marker: false,
                floor: None,
                position: None,
                item_warnings: 0,
                language: 1,
                challenge_cleared: (0, 0),
                choice: None,
            },
        );
        true
    }

    /// Record what a 0x61/0x98 (payload already checked by `decode_player_data`) says about the player: name,
    /// blocked senders, auto-reply, info board and choice-search settings.
    pub fn set_profile(&mut self, guild_card: u32, name: &[u8], payload: &[u8]) {
        if let Some(o) = self.online.get_mut(&guild_card) {
            o.name = name.to_vec();
            o.blocked = gc_card::blocked_senders(payload);
            o.auto_reply = gc_card::auto_reply(payload).map(<[u8]>::to_vec);
            o.info_board = gc_card::info_board_text(payload).to_vec();
            o.choice = gc_card::choice_settings(payload);
            o.challenge_cleared = gc_card::challenge_cleared(payload);
        }
    }

    /// The language the client logged in with (0x9E/0x9D), for choosing quest files.
    pub fn set_language(&mut self, guild_card: u32, language: u8) {
        if let Some(o) = self.online.get_mut(&guild_card) {
            o.language = language;
        }
    }

    /// 0xC6: replace the blocked-senders list.
    pub fn set_blocked(&mut self, guild_card: u32, blocked: Vec<u32>) {
        if let Some(o) = self.online.get_mut(&guild_card) {
            o.blocked = blocked;
        }
    }

    /// 0xC7/0xC8: change the auto-reply mid-session. Returns the character name, for storing it.
    pub fn set_auto_reply(&mut self, guild_card: u32, auto_reply: Option<&[u8]>) -> Vec<u8> {
        self.online.get_mut(&guild_card).map_or_else(Vec::new, |o| {
            o.auto_reply = auto_reply.map(<[u8]>::to_vec);
            o.name.clone()
        })
    }

    /// Whether the account has the moderator role now. Lobbies see the arrow at once, the name at the next join.
    pub fn set_moderator(&mut self, guild_card: u32, moderator: bool) {
        self.change_marker(guild_card, |o| o.moderator = moderator);
    }

    /// `$gm hide` / `$gm show`.
    pub fn hide_marker(&mut self, guild_card: u32, hide: bool) {
        self.change_marker(guild_card, |o| o.hide_marker = hide);
    }

    fn change_marker(&mut self, guild_card: u32, change: impl FnOnce(&mut Online)) {
        let Some(o) = self.online.get_mut(&guild_card) else {
            return;
        };
        let before = o.is_marked();
        change(o);
        if o.is_marked() != before
            && let Some(room) = self.find(guild_card)
        {
            self.send_arrows(room);
        }
    }

    pub fn is_marked(&self, guild_card: u32) -> bool {
        self.online.get(&guild_card).is_some_and(Online::is_marked)
    }

    /// `$gm`: tell everyone online that this player is a moderator.
    pub fn announce_moderator(&self, guild_card: u32) {
        let Some(o) = self.online.get(&guild_card) else {
            return;
        };
        let name = o.name.strip_prefix(b"\tE").or(o.name.strip_prefix(b"\tJ"));
        let text = [b"\tE", name.unwrap_or(&o.name), b" is a GM"].concat();
        self.announce(&gc_game::text_message(&text));
    }

    /// 0x89 / `$arrow`: set one's arrow colour; everyone in the lobby gets the new 0x88 (newserv `on_89`).
    pub fn set_arrow(&mut self, (room, _): Place, guild_card: u32, color: u32) {
        if let Some(o) = self.online.get_mut(&guild_card) {
            o.arrow = color;
        }
        self.send_arrows(room);
    }

    /// 0x88 to everyone in a lobby (arrows exist only in lobbies).
    pub fn send_arrows(&self, room: Room) {
        let Room::Lobby(_) = room else { return };
        let Some(slots) = self.slots(room) else {
            return;
        };
        let entries: Vec<(u32, u32)> = slots
            .members()
            .map(|(_, m)| {
                (
                    m.guild_card,
                    self.online
                        .get(&m.guild_card)
                        .map_or(0, Online::shown_arrow),
                )
            })
            .collect();
        let p = gc_lobby::arrows(&entries);
        for (_, m) in slots.members() {
            m.out.send(p.clone());
        }
    }

    /// 0xD9: change one's own info board.
    pub fn set_info_board(&mut self, guild_card: u32, text: &[u8]) {
        if let Some(o) = self.online.get_mut(&guild_card) {
            o.info_board = text.to_vec();
        }
    }

    /// 0xD8: the info boards of everyone in the requester's room (word filter applied).
    pub fn info_board(&self, (room, _): Place) -> Vec<u8> {
        let Some(slots) = self.slots(room) else {
            return gc_card::info_board(&[]);
        };
        let boards: Vec<(Vec<u8>, Vec<u8>)> = slots
            .members()
            .map(|(_, m)| {
                let board = self
                    .online
                    .get(&m.guild_card)
                    .map_or(&[][..], |o| &o.info_board);
                (
                    gc_lobby::char_name(&m.char_data).to_vec(),
                    self.word_filter.apply(board).into_owned(),
                )
            })
            .collect();
        let entries: Vec<(&[u8], &[u8])> = boards.iter().map(|(n, b)| (&n[..], &b[..])).collect();
        gc_card::info_board(&entries)
    }

    /// The auto-reply from `from` (name, text) to `to` as a 0x81, unless `to` blocks `from` (newserv `on_81`).
    pub fn auto_reply_mail(&self, from: u32, name: &[u8], to: u32, text: &[u8]) -> Option<Vec<u8>> {
        let o = self.online.get(&to)?;
        if o.blocked.contains(&from) {
            return None;
        }
        Some(gc_card::simple_mail(
            from,
            name,
            to,
            &self.word_filter.apply(text),
        ))
    }

    /// Online guild cards whose character is called `name` (ASCII case-insensitive, language marker ignored).
    pub fn online_by_name(&self, name: &[u8]) -> Vec<u32> {
        let bare = |n: &[u8]| -> Vec<u8> {
            let n = n
                .strip_prefix(b"\tE")
                .or(n.strip_prefix(b"\tJ"))
                .unwrap_or(n);
            n.to_ascii_lowercase()
        };
        let want = bare(name);
        self.online
            .iter()
            .filter(|(_, o)| bare(&o.name) == want)
            .map(|(&id, _)| id)
            .collect()
    }

    /// Send a packet to every logged-in player.
    pub fn announce(&self, packet: &[u8]) {
        for o in self.online.values() {
            o.out.send(packet.to_vec());
        }
    }

    /// Where an online player is: lobby or game. None at the main menu or between rooms.
    pub fn find(&self, guild_card: u32) -> Option<Room> {
        let lobby = self
            .lobbies
            .iter()
            .position(|l| l.members().any(|(_, m)| m.guild_card == guild_card));
        lobby.map(Room::Lobby).or_else(|| {
            self.games
                .iter()
                .find(|(_, g)| g.slots.members().any(|(_, m)| m.guild_card == guild_card))
                .map(|(&id, _)| Room::Game(id))
        })
    }

    /// 0x41 for a guild card search, or None when the server stays silent: target offline, not in a room, or
    /// blocking the searcher (newserv `on_40`). `reconnect` is this server as the searcher reached it.
    pub fn card_search(
        &self,
        searcher: u32,
        target: u32,
        reconnect: std::net::SocketAddrV4,
    ) -> Option<Vec<u8>> {
        let t = self.online.get(&target)?;
        if t.blocked.contains(&searcher) {
            return None;
        }
        let room = self.find(target)?;
        let ship = String::from_utf8_lossy(&self.name);
        let (location, lobby_ref) = match room {
            Room::Lobby(i) => (
                format!("BLOCK01-{:02},,BLOCK01,{ship}", i + 1).into_bytes(),
                Some((gc_lobby::LOBBY_MENU_ID, i as u32 + 1)),
            ),
            Room::Game(id) => {
                let name = self.games.get(&id).map_or(&[][..], |g| &g.settings.name);
                // Game names keep the client's language marker; it does not belong inside the location text.
                let name = name
                    .strip_prefix(b"\tE")
                    .or(name.strip_prefix(b"\tJ"))
                    .unwrap_or(name);
                let mut l = name.to_vec();
                l.extend_from_slice(format!(",,BLOCK01,{ship}").as_bytes());
                // newserv refers to games like lobbies (one id space); here the game menu id tells them apart.
                // The client only hands the reference back in its 0x9E after reconnecting.
                (l, Some((gc_game::GAME_MENU_ID, id)))
            }
        };
        Some(gc_card::card_search_result(&gc_card::SearchResult {
            searcher,
            result: target,
            reconnect,
            location: &location,
            lobby_ref,
            name: &t.name,
        }))
    }

    /// An offline player's mail as it will be stored: the sender's name and the filtered text.
    pub fn mail_for_storage(&self, from: u32, text: &[u8]) -> crate::mailbox::Stored {
        crate::mailbox::Stored {
            sender: from,
            sender_name: self
                .online
                .get(&from)
                .map_or_else(Vec::new, |o| o.name.clone()),
            text: self.word_filter.apply(text).into_owned(),
        }
    }

    /// Hand stored mail to a player who just came online, skipping senders it now blocks.
    pub fn deliver_stored_mail(&self, to: u32, mails: &[crate::mailbox::Stored]) {
        let Some(t) = self.online.get(&to) else {
            return;
        };
        for m in mails.iter().filter(|m| !t.blocked.contains(&m.sender)) {
            t.out
                .send(gc_card::simple_mail(m.sender, &m.sender_name, to, &m.text));
        }
    }

    /// Forward a simple mail, rebuilt with the sender's real guild card and name.
    pub fn mail(&self, from: u32, to: u32, text: &[u8]) -> Mail {
        let Some(t) = self.online.get(&to) else {
            return Mail::Offline;
        };
        if t.blocked.contains(&from) {
            return Mail::Blocked;
        }
        let name = self.online.get(&from).map_or(&[][..], |o| &o.name);
        let text = self.word_filter.apply(text);
        t.out.send(gc_card::simple_mail(from, name, to, &text));
        // The recipient's auto-reply goes back to the sender; the mail is delivered either way (as newserv).
        if let Some(reply) = &t.auto_reply
            && let Some(p) = self.auto_reply_mail(to, &t.name, from, reply)
            && let Some(sender) = self.online.get(&from)
        {
            sender.out.send(p);
        }
        Mail::Delivered
    }

    pub fn is_ip_banned(&self, ip: IpAddr) -> bool {
        self.ip_bans.iter().any(|n| n.contains(ip))
    }

    /// Online guild cards whose address is covered by an IP ban.
    pub fn ip_banned_online(&self) -> Vec<u32> {
        self.online
            .iter()
            .filter(|(_, o)| self.is_ip_banned(o.ip))
            .map(|(&id, _)| id)
            .collect()
    }

    pub fn logout(&mut self, guild_card: u32) {
        self.online.remove(&guild_card);
        self.muted.remove(&guild_card);
    }

    pub fn online_ids(&self) -> Vec<u32> {
        self.online.keys().copied().collect()
    }

    pub fn set_muted(&mut self, guild_card: u32, muted: bool) {
        if muted && self.online.contains_key(&guild_card) {
            self.muted.insert(guild_card);
        } else {
            self.muted.remove(&guild_card);
        }
    }

    pub fn is_muted(&self, guild_card: u32) -> bool {
        self.muted.contains(&guild_card)
    }

    /// Send `notice` (a message box) and disconnect the session. False if the guild card is not online.
    /// The writer task flushes queued packets before the socket closes, so the notice is delivered.
    pub fn kick(&mut self, guild_card: u32, notice: Vec<u8>) -> bool {
        let Some(o) = self.online.get(&guild_card) else {
            return false;
        };
        o.out.send(notice);
        o.out.kill.notify_one();
        true
    }

    fn slots(&self, room: Room) -> Option<&Slots> {
        match room {
            Room::Lobby(i) => self.lobbies.get(i),
            Room::Game(id) => self.games.get(&id).map(|g| &g.slots),
        }
    }

    fn slots_mut(&mut self, room: Room) -> Option<&mut Slots> {
        match room {
            Room::Lobby(i) => self.lobbies.get_mut(i),
            Room::Game(id) => self.games.get_mut(&id).map(|g| &mut g.slots),
        }
    }

    /// Put a client into lobby `want` (or the first with room, if `want` is None or full). Sends 0x83 (first join
    /// only) and 0x67 to the joiner, 0x68 to everyone already there. None if every lobby is full.
    pub fn join_lobby(
        &mut self,
        want: Option<usize>,
        guild_card: u32,
        char_data: Box<CharData>,
        out: Outbox,
        first_join: bool,
    ) -> Option<Place> {
        let li = want
            .filter(|&i| self.lobbies.get(i).is_some_and(|l| !l.is_full()))
            .or_else(|| (0..LOBBY_COUNT).find(|&i| !self.lobbies[i].is_full()))?;
        self.set_room_floor(guild_card, None);
        if first_join {
            let mut counts: [u32; LOBBY_COUNT] =
                std::array::from_fn(|i| self.lobbies[i].count() as u32);
            counts[li] += 1;
            out.send(gc_lobby::lobby_list(&counts));
        }
        let lobby = &mut self.lobbies[li];
        let id = lobby.insert(Member {
            guild_card,
            char_data,
            out,
        });
        let (leader, li8) = (lobby.leader, li as u8);
        let all = lobby.lobby_players(&self.online);
        let me = all
            .iter()
            .find(|p| p.client_id == id)
            .expect("just inserted");
        let event = self.lobby_events[li];
        let joined = gc_lobby::join_lobby(
            gc_lobby::CMD_ADD_PLAYER,
            0,
            leader,
            li8,
            BLOCK,
            event,
            std::slice::from_ref(me),
        );
        for (i, m) in lobby.members() {
            if i == id {
                m.out.send(gc_lobby::join_lobby(
                    gc_lobby::CMD_JOIN_LOBBY,
                    id,
                    leader,
                    li8,
                    BLOCK,
                    event,
                    &all,
                ));
            } else {
                m.out.send(with_receiver(&joined, i));
            }
        }
        Some((Room::Lobby(li), id))
    }

    /// Remove a client from its room; the rest get 0x69 (lobby) or 0x66 (game), with a new leader if needed.
    /// An empty game is deleted, unless it stays open (`open_teams`).
    fn take(&mut self, (room, id): Place) -> Option<Member> {
        let slots = self.slots_mut(room)?;
        let m = slots.slots.get_mut(id as usize)?.take()?;
        if slots.leader == id {
            slots.leader = slots.slots.iter().position(Option::is_some).unwrap_or(0) as u8;
        }
        let p = match room {
            Room::Lobby(_) => gc_lobby::remove_player(id, slots.leader),
            Room::Game(_) => gc_game::remove_game_player(id, slots.leader),
        };
        for (_, other) in slots.members() {
            other.out.send(p.clone());
        }
        if let Room::Game(gid) = room {
            let g = self.games.get_mut(&gid).expect("room exists");
            g.loading[id as usize] = false;
            // A partner still waiting gets its cancel when it next sends 0xD2 or 0xD4.
            g.trades[id as usize] = None;
            g.items.leave(id);
            note_moves(&mut self.item_moves, &self.online, g, Some((id, &m)));
            g.player_syncs[id as usize] = None;
            g.quest.joining[id as usize] = quest_play::Joining::No;
            let was_loading_quest = std::mem::take(&mut g.quest.loading[id as usize]);
            if g.slots.count() == 0 {
                if g.stays_open() {
                    self.close_older_empty_team(gid);
                } else {
                    self.games.remove(&gid);
                }
            } else if was_loading_quest {
                self.quest_barrier(gid); // the others may have been waiting only for this member
            }
        }
        Some(m)
    }

    pub fn leave(&mut self, place: Place) {
        self.take(place);
    }

    /// 0x84 from a lobby: move to another lobby. Unchanged if the target is invalid, the same or full.
    pub fn change_lobby(&mut self, place: Place, to: usize) -> Place {
        let Room::Lobby(from) = place.0 else {
            return place;
        };
        if to == from || self.lobbies.get(to).is_none_or(Slots::is_full) {
            return place;
        }
        let Some(m) = self.take(place) else {
            return place;
        };
        self.join_lobby(Some(to), m.guild_card, m.char_data, m.out, false)
            .expect("target checked to have room")
    }

    pub fn update_char_data(&mut self, (room, id): Place, data: Box<CharData>) {
        if let Some(Some(m)) = self
            .slots_mut(room)
            .and_then(|s| s.slots.get_mut(id as usize))
        {
            m.char_data = data;
        }
    }

    /// Forward a client's game command to the rest of its room, or to one member (`target`). A private command
    /// goes to its target even when that is the sender, as newserv: a leader's own kills send the drop request
    /// (6x60/6xA2) to the leader, and its game only rolls the item when the request comes back.
    pub fn relay(&self, (room, id): Place, packet: &[u8], target: Option<u8>) {
        let Some(slots) = self.slots(room) else {
            return;
        };
        for (i, m) in slots.members() {
            if target.map_or(i != id, |t| t == i) {
                m.out.send(packet.to_vec());
            }
        }
    }

    /// Chat: everyone in the room, the speaker included (clients show their own line only when it comes back).
    pub fn chat(&self, (room, id): Place, message: &[u8]) {
        let Some(slots) = self.slots(room) else {
            return;
        };
        let Some(Some(from)) = slots.slots.get(id as usize) else {
            return;
        };
        let p = gc_lobby::chat(
            from.guild_card,
            gc_lobby::char_name(&from.char_data),
            &self.word_filter.apply(message),
        );
        for (_, m) in slots.members() {
            m.out.send(p.clone());
        }
    }

    /// newserv's description of "Clear license".
    const CLEAR_LICENSE_INFO: &str = "Disconnect with an\ninvalid license error\nso you can enter a\ndifferent serial\nnumber, access key,\nor password";

    /// 0x07 main menu, shown after the first 0x61 (newserv `send_main_menu`, reduced to what exists here).
    /// Information appears only when the operator configured entries.
    pub fn main_menu(&self) -> Vec<u8> {
        let mut items: Vec<(u32, &[u8])> = vec![(gc_game::MAIN_GO_TO_LOBBY, b"Go to lobby")];
        if !self.information.is_empty() {
            items.push((gc_game::MAIN_INFORMATION, b"Information"));
        }
        if !self.quests.download_categories().is_empty() {
            items.push((gc_game::MAIN_DOWNLOAD_QUESTS, b"Download quests"));
        }
        items.push((gc_game::MAIN_DISCONNECT, b"Disconnect"));
        items.push((gc_game::MAIN_CLEAR_LICENSE, b"Clear license"));
        gc_game::menu(&self.name, gc_game::MAIN_MENU_ID, &items)
    }

    /// 0x07 asking to confirm "Clear license" (newserv `on_10_main_menu` CLEAR_LICENSE).
    pub fn clear_license_menu(&self) -> Vec<u8> {
        gc_game::menu(
            &self.name,
            gc_game::CLEAR_LICENSE_MENU_ID,
            &[
                (gc_game::CLEAR_LICENSE_CANCEL, b"Go back"),
                (gc_game::CLEAR_LICENSE_CONFIRM, b"Clear license"),
            ],
        )
    }

    /// 0x07 Information submenu: "Go back", then the configured entries with item ids 0, 1, 2, … (as newserv).
    pub fn information_menu(&self) -> Vec<u8> {
        let mut items: Vec<(u32, &[u8])> = vec![(gc_game::INFO_GO_BACK, b"Go back")];
        items.extend((0u32..).zip(self.information.iter().map(|e| e.title.as_bytes())));
        gc_game::menu(b"Information", gc_game::INFO_MENU_ID, &items)
    }

    /// 0xD5 text of an Information entry; None for an unknown item.
    pub fn information_text(&self, item: u32) -> Option<Vec<u8>> {
        let e = self.information.get(usize::try_from(item).ok()?)?;
        Some(gc_game::large_message_box(
            format!("\tE{}", e.text).as_bytes(),
        ))
    }

    /// 0x11 text for the menu item the cursor is on (0x09); None for unknown menus or items.
    pub fn menu_info(&self, menu: u32, item: u32) -> Option<Vec<u8>> {
        let text = match (menu, item) {
            (gc_game::MAIN_MENU_ID, gc_game::MAIN_GO_TO_LOBBY) => format!(
                "{} players online\n{} games",
                self.online.len(),
                self.games.len()
            ),
            (gc_game::MAIN_MENU_ID, gc_game::MAIN_INFORMATION) if !self.information.is_empty() => {
                "View server\ninformation".into()
            }
            (gc_game::MAIN_MENU_ID, gc_game::MAIN_DISCONNECT) => "Disconnect".into(),
            (gc_game::MAIN_MENU_ID, gc_game::MAIN_DOWNLOAD_QUESTS) => {
                "Download quests\nto your Memory Card".into()
            }
            (gc_game::MAIN_MENU_ID, gc_game::MAIN_CLEAR_LICENSE)
            | (gc_game::CLEAR_LICENSE_MENU_ID, gc_game::CLEAR_LICENSE_CONFIRM) => {
                Self::CLEAR_LICENSE_INFO.into()
            }
            (gc_game::CLEAR_LICENSE_MENU_ID, gc_game::CLEAR_LICENSE_CANCEL) => {
                "Go back to the\nmain menu".into()
            }
            (gc_game::INFO_MENU_ID, gc_game::INFO_GO_BACK) => "Return to the\nmain menu".into(),
            (gc_game::INFO_MENU_ID, i) => self
                .information
                .get(usize::try_from(i).ok()?)?
                .summary
                .clone(),
            _ => return None,
        };
        Some(gc_game::ship_info(format!("\tE{text}").as_bytes()))
    }

    /// 0x08 game list (the client asks from a lobby).
    pub fn game_list(&self) -> Vec<u8> {
        // The list has 64 places: teams with players come first.
        let mut games: Vec<_> = self.games.iter().collect();
        games.sort_by_key(|(_, g)| g.slots.count() == 0);
        let entries: Vec<GameListEntry<'_>> = games
            .iter()
            .map(|(game_id, g)| GameListEntry {
                game_id: **game_id,
                name: &g.settings.name,
                difficulty: g.settings.difficulty,
                players: g.slots.count() as u8,
                episode: g.settings.episode,
                locked: !g.settings.password.is_empty() || g.solo,
                battle: g.settings.mode == crate::quests::Mode::Battle,
                challenge: g.settings.mode == crate::quests::Mode::Challenge,
            })
            .collect();
        gc_game::game_list(&self.name, &entries)
    }

    /// 0x8A answer: the game name, or `LOBBYnn` like the original servers (newserv `CommandFormats.hh` 8A).
    pub fn room_name(&self, (room, _): Place) -> Vec<u8> {
        match room {
            Room::Lobby(i) => gc_game::room_name(format!("LOBBY{:02}", i + 1).as_bytes()),
            Room::Game(id) => {
                gc_game::room_name(self.games.get(&id).map_or(&[][..], |g| &g.settings.name))
            }
        }
    }

    /// 0xC1 from a lobby: leave it, create a game with the client as leader (id 0), send it 0x64.
    pub fn create_game(&mut self, place: Place, mut settings: GameSettings) -> Option<Place> {
        let Room::Lobby(lobby) = place.0 else {
            return None;
        };
        // A game keeps the holiday event of the lobby it was made in (newserv `create_game_generic`).
        let event = self.lobby_events[lobby];
        settings.name = self.word_filter.apply(&settings.name).into_owned();
        let m = self.take(place)?;
        let guild_card = m.guild_card;
        self.set_room_floor(guild_card, Some(0));
        let gid = self.next_game_id;
        self.next_game_id = self.next_game_id.wrapping_add(1).max(1);
        let section_id = gc_game::section_id(&m.char_data);
        let mut game = Game {
            slots: Slots::new(MAX_GAME_PLAYERS),
            settings,
            section_id,
            loading: [false; 4],
            quest: Default::default(),
            trades: Default::default(),
            event,
            solo: false,
            levels: (1, chat_commands::MAX_LEVEL),
            kept_by: Some(guild_card),
            empty_since: None,
            door_help: false,
            items: Default::default(),
            map: None,
            stage_started: None,
            quest_flags: BTreeMap::new(),
            player_syncs: Default::default(),
        };
        game.items.growth = self.growth.clone();
        game.map = self.free_play_map(&game);
        let id = game.enter(m, true);
        game.loading[id as usize] = true;
        self.games.insert(gid, game);
        self.send_join_game(gid, id);
        Some((Room::Game(gid), id))
    }

    /// 0x10 on a game list entry, from a lobby: 0x64 to the joiner, 0x65 to the others.
    pub fn join_game(
        &mut self,
        place: Place,
        gid: u32,
        password: &[u8],
    ) -> Result<Place, JoinGameError> {
        let Room::Lobby(_) = place.0 else {
            return Err(JoinGameError::NotFound);
        };
        let level = self
            .slots(place.0)
            .and_then(|s| s.slots.get(usize::from(place.1))?.as_ref())
            .map(|m| crate::characters::level(&m.char_data[..]))
            .ok_or(JoinGameError::NotFound)?;
        self.can_join_game(gid, password, level)?;
        let m = self.take(place).ok_or(JoinGameError::NotFound)?;
        Ok(self.admit_to_game(gid, m))
    }

    /// "Meet" into a game straight after logging in (newserv `add_client_to_available_lobby` with the game's id):
    /// the same rules as joining from a lobby, with no password, so a locked game refuses.
    pub fn meet_into_game(
        &mut self,
        gid: u32,
        guild_card: u32,
        char_data: Box<CharData>,
        out: Outbox,
    ) -> Result<Place, JoinGameError> {
        self.can_join_game(gid, b"", crate::characters::level(&char_data[..]))?;
        Ok(self.admit_to_game(
            gid,
            Member {
                guild_card,
                char_data,
                out,
            },
        ))
    }

    fn can_join_game(&self, gid: u32, password: &[u8], level: u32) -> Result<(), JoinGameError> {
        let g = self.games.get(&gid).ok_or(JoinGameError::NotFound)?;
        if g.slots.is_full() {
            return Err(JoinGameError::Full);
        }
        if g.loading.iter().any(|&l| l) || g.quest.someone_joining() {
            return Err(JoinGameError::Loading);
        }
        // Empty, it is open to one player again: the server cannot tell whose it was once they have left.
        if g.solo && g.slots.count() > 0 {
            return Err(JoinGameError::Solo);
        }
        if !(g.levels.0..=g.levels.1).contains(&level) {
            return Err(JoinGameError::Level(g.levels.0, g.levels.1));
        }
        if !g.quest.can_join() {
            return Err(JoinGameError::Quest);
        }
        if g.settings.password != password {
            return Err(JoinGameError::WrongPassword);
        }
        Ok(())
    }

    /// Put a member into a game `can_join_game` accepted: 0x64 to it, 0x65 to the others.
    fn admit_to_game(&mut self, gid: u32, m: Member) -> Place {
        self.set_room_floor(m.guild_card, Some(0));
        let g = self
            .games
            .get_mut(&gid)
            .expect("checked above; leaving a lobby cannot remove a game");
        let reopened = g.empty_since.take().is_some();
        if reopened {
            g.items.reopened();
        }
        let id = g.enter(m, reopened);
        g.loading[id as usize] = true;
        if reopened {
            g.quest.joining[id as usize] = quest_play::Joining::Ready;
        } else if g.quest.quest.is_some() {
            g.quest.joining[id as usize] = quest_play::Joining::Entering;
        }
        self.send_join_game(gid, id);

        let g = &self.games[&gid];
        if reopened && let Some(Some(m)) = g.slots.slots.get(id as usize) {
            // Its answer, sent while it still loads, brings the team's state (`sync_joiner`).
            m.out.send(gc::header_only(gc::CMD_PING, 0).to_vec());
        }
        let me = g
            .slots
            .lobby_players(&self.online)
            .into_iter()
            .find(|p| p.client_id == id)
            .expect("just inserted");
        let added = gc_lobby::join_lobby(
            gc_game::CMD_ADD_GAME_PLAYER,
            0,
            g.slots.leader,
            0,
            0,
            g.event,
            &[me],
        );
        for (i, m) in g.slots.members().filter(|&(i, _)| i != id) {
            m.out.send(with_receiver(&added, i));
        }
        (Room::Game(gid), id)
    }

    fn send_join_game(&self, gid: u32, id: u8) {
        let g = &self.games[&gid];
        let players: Vec<GamePlayer<'_>> = g
            .slots
            .members()
            .map(|(i, m)| GamePlayer {
                client_id: i,
                guild_card: m.guild_card,
                char_data: &m.char_data,
            })
            .collect();
        let p = gc_game::join_game(&JoinGame {
            variations: &g.settings.variations,
            players: &players,
            client_id: id,
            leader_id: g.slots.leader,
            difficulty: g.settings.difficulty,
            section_id: g.section_id,
            random_seed: g.settings.random_seed,
            episode: g.settings.episode,
            battle: g.settings.mode == crate::quests::Mode::Battle,
            challenge: g.settings.mode == crate::quests::Mode::Challenge,
            event: g.event,
        });
        if let Some(Some(m)) = g.slots.slots.get(id as usize) {
            m.out.send(p);
        }
    }

    /// 0x6F: the client finished loading; others may join once nobody is loading. True if it now has to load the
    /// quest its team is playing (`join_quest`): it needs a 0xB1 first.
    pub fn done_loading(&mut self, (room, id): Place) -> bool {
        let Room::Game(gid) = room else { return false };
        let Some(g) = self.games.get_mut(&gid) else {
            return false;
        };
        if std::mem::take(&mut g.loading[id as usize]) {
            g.items.loaded(id);
        }
        g.quest.joining[id as usize] == quest_play::Joining::Entering
    }
}

/// 0x65/0x68 carry the receiver's own client id in the first payload byte.
fn with_receiver(packet: &[u8], receiver: u8) -> Vec<u8> {
    let mut p = packet.to_vec();
    p[4] = receiver;
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outbox() -> (Outbox, mpsc::Receiver<Vec<u8>>) {
        let (tx, rx) = mpsc::channel(64);
        (
            Outbox {
                tx,
                kill: Arc::new(Notify::new()),
            },
            rx,
        )
    }

    fn drain(rx: &mut mpsc::Receiver<Vec<u8>>) -> Vec<u8> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .map(|p| p[0])
            .collect()
    }

    fn settings(password: &[u8]) -> GameSettings {
        GameSettings {
            name: b"hunt".to_vec(),
            password: password.to_vec(),
            difficulty: 0,
            episode: 1,
            variations: [0; 32],
            random_seed: 1,
            mode: crate::quests::Mode::Normal,
        }
    }

    #[test]
    fn join_leave_change_and_leader() {
        let mut ship = Ship::default();
        let (a, mut ra) = outbox();
        let (b, mut rb) = outbox();
        let ip = std::net::Ipv4Addr::LOCALHOST.into();
        assert!(ship.login(1, ip, a.clone()) && !ship.login(1, ip, a.clone()));
        ship.set_muted(1, true);
        ship.set_muted(9, true); // not online: ignored
        assert!(ship.is_muted(1) && !ship.is_muted(9));
        assert!(ship.kick(1, vec![0x01, 0, 4, 0]) && !ship.kick(9, vec![]));
        assert_eq!(drain(&mut ra), [0x01]);
        ship.logout(1);
        assert!(!ship.is_muted(1));
        let pa = ship
            .join_lobby(None, 1, Box::new([0; 0x41C]), a, true)
            .unwrap();
        let pb = ship
            .join_lobby(None, 2, Box::new([0; 0x41C]), b, true)
            .unwrap();
        assert_eq!((pa, pb), ((Room::Lobby(0), 0), (Room::Lobby(0), 1)));
        assert_eq!(drain(&mut ra), [0x83, 0x67, 0x68]);
        assert_eq!(drain(&mut rb), [0x83, 0x67]);

        ship.relay(pa, &[0x60, 0, 8, 0, 1, 2, 3, 4], None);
        assert_eq!(drain(&mut rb), [0x60]);
        assert!(drain(&mut ra).is_empty(), "no echo to sender");
        ship.relay(pa, &[0x62, 0, 8, 0, 1, 2, 3, 4], Some(0));
        assert_eq!(drain(&mut ra), [0x62], "private to oneself comes back");
        assert!(drain(&mut rb).is_empty());

        let pa = ship.change_lobby(pa, 3);
        assert_eq!(pa, (Room::Lobby(3), 0));
        assert_eq!(drain(&mut rb), [0x69]);
        assert_eq!(drain(&mut ra), [0x67]);
        assert_eq!(ship.lobbies[0].leader, 1, "b inherits leadership");
        assert_eq!(ship.change_lobby(pa, 99), pa);

        ship.leave(pb);
        assert_eq!(ship.lobbies[0].count(), 0);
    }

    #[test]
    fn game_lifecycle() {
        let mut ship = Ship::default();
        let (a, mut ra) = outbox();
        let (b, mut rb) = outbox();
        let pa = ship
            .join_lobby(None, 1, Box::new([0; 0x41C]), a, true)
            .unwrap();
        let pb = ship
            .join_lobby(None, 2, Box::new([0; 0x41C]), b, true)
            .unwrap();
        drain(&mut ra);
        drain(&mut rb);

        let ga = ship.create_game(pa, settings(b"pw")).unwrap();
        assert_eq!(ga.1, 0);
        assert_eq!(drain(&mut ra), [0x64]);
        assert_eq!(drain(&mut rb), [0x69], "lobby sees the creator leave");

        assert_eq!(ship.join_game(pb, 1, b"pw"), Err(JoinGameError::Loading));
        ship.done_loading(ga);
        assert_eq!(
            ship.join_game(pb, 1, b"nope"),
            Err(JoinGameError::WrongPassword)
        );
        assert_eq!(ship.join_game(pb, 2, b"pw"), Err(JoinGameError::NotFound));
        let gb = ship.join_game(pb, 1, b"pw").unwrap();
        assert_eq!(gb.1, 1);
        assert_eq!(drain(&mut rb), [0x64]);
        assert_eq!(drain(&mut ra), [0x65]);

        ship.leave(ga);
        assert_eq!(drain(&mut rb), [0x66]);
        assert_eq!(ship.games[&1].slots.leader, 1);
        ship.run_command(gb, b"persist", b"");
        ship.leave(gb);
        assert!(ship.games.is_empty(), "empty game deleted");
    }

    #[test]
    fn a_kept_team_waits_for_players_and_then_closes() {
        let mut ship = Ship::default();
        let (a, mut ra) = outbox();
        // Create a team and leave it: once per round.
        let mut round = |ship: &mut Ship, solo: bool| {
            let lobby = ship
                .join_lobby(None, 1, Box::new([0; 0x41C]), a.clone(), true)
                .unwrap();
            let place = ship.create_game(lobby, settings(b"")).unwrap();
            ship.done_loading(place);
            if solo {
                ship.run_command(place, b"solo", b"");
            }
            ship.leave(place);
            drain(&mut ra);
        };
        round(&mut ship, false);
        assert_eq!(ship.close_empty_team(1).as_deref(), Ok("hunt"));
        assert!(ship.games.is_empty());
        round(&mut ship, false);
        round(&mut ship, true);
        assert!(ship.close_empty_team(9).unwrap_err().contains("3 (hunt)"));
        assert_eq!(ship.games.len(), 1, "one empty team for each player");

        let (b, mut rb) = outbox();
        let lobby = ship
            .join_lobby(None, 2, Box::new([0; 0x41C]), b, true)
            .unwrap();
        drain(&mut rb);
        let place = ship.join_game(lobby, 3, b"").unwrap();
        assert_eq!(drain(&mut rb), [0x64, 0x1D]);
        assert_eq!(ship.can_join_game(3, b"", 1), Err(JoinGameError::Loading));
        ship.done_loading(place);
        ship.sync_joiner(place);
        assert_eq!(ship.can_join_game(3, b"", 1), Err(JoinGameError::Solo));
        ship.close_empty_teams(Duration::ZERO);
        assert!(ship.close_empty_team(3).is_err());
        assert_eq!(ship.games.len(), 1, "somebody is in it");

        ship.leave(place);
        ship.close_empty_teams(open_teams::EMPTY_MAX);
        assert_eq!(ship.games.len(), 1);
        ship.close_empty_teams(Duration::ZERO);
        assert!(ship.games.is_empty());
    }

    #[test]
    fn one_switch_opens_doors_when_the_leader_wants_it() {
        let mut ship = Ship::default();
        let (a, mut ra) = outbox();
        let lobby = ship
            .join_lobby(None, 1, Box::new([0; 0x41C]), a, true)
            .unwrap();
        let place = ship.create_game(lobby, settings(b"")).unwrap();
        ship.done_loading(place);
        ship.run_command(place, b"swa", b""); // no map data yet
        let mut layout = crate::map::tests::small(&[]);
        (layout.objects[1].kind, layout.objects[1].param4) = (0x014B, 8);
        ship.games.get_mut(&1).unwrap().map = Some(crate::map_state::MapState::new(layout, 0));
        let step = [5, 3, 0, 0x40, 0, 0, 0, 0, 9, 0, 1, 1];
        drain(&mut ra);
        ship.observe(place, 1, &step, false);
        assert!(drain(&mut ra).is_empty(), "off");
        ship.run_command(place, b"swa", b"");
        ship.observe(place, 1, &step, false);
        let door = [0x0B, 3, 1, 0x40, 1, 0, 0, 0, 1, 0, 0, 0];
        assert_eq!(ra.try_recv().unwrap()[4..], door);
    }

    #[test]
    fn full_queue_kills_the_slow_client() {
        let (tx, _rx) = mpsc::channel(1);
        let out = Outbox {
            tx,
            kill: Arc::new(Notify::new()),
        };
        out.send(vec![1]);
        out.send(vec![2]);
        let kill = out.kill.clone();
        let fired = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(std::time::Duration::from_millis(50), kill.notified()).await
            });
        assert!(fired.is_ok());
    }
}
