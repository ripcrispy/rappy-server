//! Item tracking for one game (slice 1 of map and item tracking, TD-35): every floor item and every player's
//! inventory, followed from the item subcommands the clients relay, as newserv does (`ReceiveSubcommands.cc` item
//! handlers and `Lobby` item IDs @e37f12ab, MIT, see `LICENSES/newserv-MIT.txt`).
//!
//! Item IDs: each client numbers items from `0x00010000 + (client id << 21)`; a player entering gets IDs for its
//! inventory from its slot's counter (consumed only for the game's creator, as newserv), and every ID a client creates
//! later (drops, purchases, rewards) raises that counter.
//!
//! Meseta: what a player carries is an estimate, because a GameCube client reports neither bank withdrawals nor what
//! a shop paid. Certain is only that nobody carries more than 999,999; handing out more than the player brought,
//! received and could have had in a full bank is reported but never blocked.
//!
//! What level-ups, materials and mag feeding change is followed too, for the console (`growth`).
//!
//! shortcut: not tracked is what other used items do to item data (only that they are consumed), and nothing is in
//! Challenge and battle quests, which hand out their own equipment (newserv has it from templates).
//! Stack limits are newserv's GC defaults.

use crate::growth::{Character, Growth};
use std::collections::HashMap;
use std::sync::Arc;

pub type Item = [u8; 0x14];

const MAG: u8 = 2;
const TOOL: u8 = 3;
const MESETA: u8 = 4;
/// Stands for the player's Meseta in a 6x29.
const MESETA_ID: u32 = 0xFFFF_FFFF;
/// Most Meseta a player can carry, and a bank can hold.
pub const MESETA_MAX: u32 = 999_999;
/// First ID of items the server creates (newserv `next_game_item_id`), clear of the clients' ranges.
const SERVER_IDS: u32 = 0xCC00_0000;
const INVENTORY_MAX: usize = 30;
/// newserv `ItemStackLimits` for GC (`ToolLimits`): the stack size of each tool type (item byte 1); 1 = not stackable.
const TOOL_LIMITS: [u8; 18] = [
    10, 10, 1, 10, 10, 10, 10, 10, 10, 1, 1, 1, 1, 1, 1, 1, 99, 1,
];
/// The client's ID range for items it creates (newserv `on_item_id_generated_externally`).
const CLIENT_IDS: std::ops::Range<u32> = 0x0001_0001..0x0081_0000;

pub fn item_id(item: &Item) -> u32 {
    u32::from_le_bytes([item[12], item[13], item[14], item[15]])
}

/// Meseta an item stands for (0 for anything else).
pub fn meseta(item: &Item) -> u32 {
    if item[0] == MESETA {
        u32::from_le_bytes([item[16], item[17], item[18], item[19]])
    } else {
        0
    }
}

/// Make a tool a single one: stackable tools carry their number, others 0.
pub fn set_single(item: &mut Item) {
    if item[0] == TOOL {
        item[5] = u8::from(max_stack(item) > 1);
    }
}

/// A new item of this kind, as an ordinary drop has it: no grind, attributes or slots; a mag is newborn (newserv
/// `ItemMagStats`). `count` is the stack size or the amount of Meseta.
pub fn create(kind: [u8; 3], count: u32) -> Result<Item, String> {
    let mut item = [0; 0x14];
    item[..3].copy_from_slice(&kind);
    match kind[0] {
        MESETA => item[16..].copy_from_slice(&count.to_le_bytes()),
        MAG => {
            item[2] = 5; // level
            item[4..6].copy_from_slice(&500u16.to_le_bytes()); // DEF, in hundredths
            item[16..].copy_from_slice(&[14, 0, 0, 40]); // color, flags, IQ, synchro
        }
        _ if max_stack(&item) > 1 => item[5] = u8::try_from(count).unwrap_or(u8::MAX),
        _ if count != 1 => return Err("give these one at a time".into()),
        _ => {}
    }
    check_count(&item)?;
    Ok(item)
}

/// Most of a kind in one stack.
pub fn max_count(kind: [u8; 3]) -> u32 {
    let mut item = [0; 0x14];
    item[..3].copy_from_slice(&kind);
    if kind[0] == MESETA {
        MESETA_MAX
    } else {
        max_stack(&item).into()
    }
}

/// The quantity in the item is one the game allows.
pub fn check_count(item: &Item) -> Result<(), String> {
    let (count, max) = match item[0] {
        MESETA => (meseta(item), MESETA_MAX),
        _ => (stack(item), u32::from(max_stack(item))),
    };
    if (1..=max).contains(&count) {
        Ok(())
    } else {
        Err(format!("the number must be 1-{max}"))
    }
}

/// Split a 0x60/0x62/0x6C/0x6D payload into its subcommands (size byte 0 = extended, u32 size at 4).
pub fn subcommands(payload: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = payload;
    std::iter::from_fn(move || {
        if rest.len() < 4 {
            return None;
        }
        let len = match rest[1] {
            0 => u32_at(rest, 4).map_or(rest.len(), |n| n as usize),
            words => usize::from(words) * 4,
        }
        .clamp(4, rest.len());
        let (sub, tail) = rest.split_at(len);
        rest = tail;
        Some(sub)
    })
}

fn max_stack(item: &Item) -> u8 {
    if item[0] == TOOL {
        TOOL_LIMITS.get(usize::from(item[1])).copied().unwrap_or(1)
    } else {
        1
    }
}

fn stack(item: &Item) -> u32 {
    if max_stack(item) > 1 {
        u32::from(item[5])
    } else {
        1
    }
}

/// Same kind of item (newserv `primary_identifier`: the first three bytes), for stacking.
fn same_kind(a: &Item, b: &Item) -> bool {
    a[..3] == b[..3]
}

/// Why a command did not fit the tracked items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub reason: String,
    /// A race newserv drops quietly (two players picking up one item); false = the item was never there.
    pub race: bool,
}

pub fn suspicious(reason: impl Into<String>) -> Problem {
    Problem {
        reason: reason.into(),
        race: false,
    }
}

pub fn race(reason: impl Into<String>) -> Problem {
    Problem {
        reason: reason.into(),
        race: true,
    }
}

/// An item lying in a game.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloorItem {
    pub floor: u32,
    pub x: f32,
    pub z: f32,
    pub item: Item,
}

/// A player's Meseta in this game.
#[derive(Debug, Clone, Copy, Default)]
struct Purse {
    /// What the player probably carries.
    have: u32,
    /// Brought into the game and received since.
    income: u64,
    given: u64,
    reported: bool,
}

/// What happened to an item, or to the player's whole inventory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Joined,
    Left,
    PickedUp,
    Dropped,
    Bought,
    /// A quest reward, a bank withdrawal, a tekked weapon or the other side of a trade.
    Received,
    /// Deleted by the player's own game: sold, banked, traded away or taken by a quest.
    Removed,
    Used,
    Fed,
}

/// One entry of the item history (`item_moves`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Move {
    pub at: i64,
    pub client: u8,
    pub what: What,
    /// With the quantity that moved; None for `Joined` and `Left`.
    pub item: Option<Item>,
    /// Items in the inventory afterwards (`Left`: until then).
    pub carried: usize,
}

/// The 6x29 a client sends right after a 6x28 (feeding) or 6x5D (dropping part of a stack or Meseta) to take the item
/// out of its inventory: part of that move, not one of its own.
#[derive(Debug, Clone, Copy)]
struct Follow {
    /// None: some stack, whose ID the 6x5D does not tell.
    id: Option<u32>,
    amount: u32,
}

#[derive(Debug)]
pub struct Tracker {
    moves: Vec<Move>,
    follows: [Option<Follow>; 4],
    /// Floor items by ID.
    floor: HashMap<u32, FloorItem>,
    inventories: [Option<Vec<Item>>; 4],
    purses: [Purse; 4],
    characters: [Option<Character>; 4],
    /// What level-ups and feeding do; None without the imported tables.
    pub growth: Option<Arc<Growth>>,
    next_id: [u32; 4],
    next_server_id: u32,
    /// The running quest hands out its own equipment: nothing is tracked.
    paused: bool,
    /// Something unlikely but not provable; taken by the caller with `take_notice`.
    notice: Option<String>,
}

impl Default for Tracker {
    fn default() -> Self {
        Self {
            moves: Vec::new(),
            follows: Default::default(),
            floor: HashMap::new(),
            inventories: Default::default(),
            purses: Default::default(),
            characters: Default::default(),
            growth: None,
            next_id: std::array::from_fn(|c| 0x0001_0000 + ((c as u32) << 21)),
            next_server_id: SERVER_IDS,
            paused: false,
            notice: None,
        }
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(
        b.get(at..at + 2)?.try_into().ok()?,
    )))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn f32_at(b: &[u8], at: usize) -> Option<f32> {
    u32_at(b, at).map(f32::from_bits)
}

fn item_at(b: &[u8], at: usize) -> Option<Item> {
    b.get(at..at + 0x14)?.try_into().ok()
}

impl Tracker {
    /// A player entered slot `client`: its inventory, numbered as its client numbers it.
    pub fn join(&mut self, client: u8, items: Vec<Item>, creator: bool) {
        let c = usize::from(client);
        let Some(next) = self.next_id.get_mut(c) else {
            return;
        };
        let mut id = *next;
        let items = items
            .into_iter()
            .map(|mut item| {
                item[12..16].copy_from_slice(&id.to_le_bytes());
                id += 1;
                item
            })
            .collect();
        if creator {
            *next = id;
        }
        self.inventories[c] = Some(items);
        self.moved(client, What::Joined, None);
    }

    fn moved(&mut self, client: u8, what: What, item: Option<Item>) {
        self.moves.push(Move {
            at: crate::clock::now(),
            client,
            what,
            item,
            carried: self.inventory(client).map_or(0, <[Item]>::len),
        });
    }

    /// What happened since the last call.
    pub fn take_moves(&mut self) -> Vec<Move> {
        std::mem::take(&mut self.moves)
    }

    /// The character a player entered with; `mag` is the place of its equipped mag in the inventory.
    pub fn set_character(&mut self, client: u8, mut character: Character, mag: Option<usize>) {
        let inventory = self.inventory(client).unwrap_or_default();
        character.mag = mag.and_then(|at| inventory.get(at)).map(item_id);
        if let Some(c) = self.characters.get_mut(usize::from(client)) {
            *c = Some(character);
        }
    }

    pub fn character(&self, client: u8) -> Option<&Character> {
        self.characters.get(usize::from(client))?.as_ref()
    }

    /// The mag a player wears.
    pub fn mag(&self, client: u8) -> Option<&Item> {
        let id = self.character(client)?.mag?;
        self.inventory(client)?.iter().find(|i| item_id(i) == id)
    }

    fn character_mut(&mut self, client: u8) -> Option<&mut Character> {
        self.characters.get_mut(usize::from(client))?.as_mut()
    }

    /// The Meseta a player entered with.
    pub fn set_meseta(&mut self, client: u8, amount: u32) {
        if let Some(p) = self.purses.get_mut(usize::from(client)) {
            *p = Purse {
                have: amount,
                income: amount.into(),
                ..Purse::default()
            };
        }
    }

    /// The Meseta a player probably carries (see the module comment).
    pub fn meseta(&self, client: u8) -> u32 {
        self.purses.get(usize::from(client)).map_or(0, |p| p.have)
    }

    /// A joiner's client has numbered its inventory and goes on from there (newserv `on_6F`).
    pub fn loaded(&mut self, client: u8) {
        let ids = self.inventory(client).unwrap_or_default().iter();
        for id in ids.map(item_id).collect::<Vec<_>>() {
            self.seen(id);
        }
    }

    pub fn leave(&mut self, client: u8) {
        if self.inventory(client).is_some() {
            self.moved(client, What::Left, None);
        }
        if let Some(f) = self.follows.get_mut(usize::from(client)) {
            *f = None;
        }
        if let Some(inv) = self.inventories.get_mut(usize::from(client)) {
            *inv = None;
        }
        if let Some(c) = self.characters.get_mut(usize::from(client)) {
            *c = None;
        }
    }

    /// Someone enters after everyone had left: item IDs start over, those on the floors with the server's (newserv
    /// `Lobby::add_client`).
    pub fn reopened(&mut self) {
        let fresh = Self::default();
        (self.next_id, self.next_server_id) = (fresh.next_id, fresh.next_server_id);
        let mut left: Vec<FloorItem> = self.floor.drain().map(|(_, f)| f).collect();
        left.sort_by_key(|f| item_id(&f.item));
        for f in left {
            self.server_drop(f.floor, f.x, f.z, f.item);
        }
    }

    /// A quest starts, or a Challenge stage is tried again: the floors are cleared. `own_equipment`: it is a
    /// Challenge or battle quest.
    pub fn quest_started(&mut self, own_equipment: bool) {
        self.floor.clear();
        self.paused = own_equipment;
    }

    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    pub fn next_ids(&self) -> [u32; 4] {
        self.next_id
    }

    pub fn on_floors(&self) -> impl Iterator<Item = &FloorItem> {
        self.floor.values()
    }

    /// Put an item the server rolled on a floor; returns it with its ID.
    pub fn server_drop(&mut self, floor: u32, x: f32, z: f32, mut item: Item) -> Item {
        item[12..16].copy_from_slice(&self.next_server_id.to_le_bytes());
        self.next_server_id += 1;
        self.put(FloorItem { floor, x, z, item });
        item
    }

    fn put(&mut self, f: FloorItem) {
        self.floor.insert(item_id(&f.item), f);
    }

    fn earn(&mut self, client: u8, amount: u32) {
        if let Some(p) = self.purses.get_mut(usize::from(client)) {
            p.have = p.have.saturating_add(amount).min(MESETA_MAX);
            p.income += u64::from(amount);
        }
    }

    /// Meseta passed on to others (dropped or traded away).
    pub fn hand_out(&mut self, client: u8, amount: u32) {
        let Some(p) = self.purses.get_mut(usize::from(client)) else {
            return;
        };
        p.given += u64::from(amount);
        if p.given > p.income + u64::from(MESETA_MAX) && !p.reported {
            p.reported = true;
            self.notice = Some(format!(
                "handed out {} Meseta after bringing and receiving {} (more than a full bank on top; shop sales are \
                 not visible)",
                p.given, p.income
            ));
        }
    }

    pub fn inventory(&self, client: u8) -> Option<&[Item]> {
        self.inventories.get(usize::from(client))?.as_deref()
    }

    pub fn floor_items(&self) -> usize {
        self.floor.len()
    }

    /// Whether `client` has `item` (matched by its data, not its ID: on GC trade lists carry no IDs) in at least
    /// that quantity. Meseta passes up to what anyone can carry.
    pub fn owns(&self, client: u8, item: &Item) -> bool {
        if self.paused {
            return true;
        }
        if item[0] == MESETA {
            return meseta(item) <= MESETA_MAX;
        }
        self.inventory(client).is_some_and(|inv| {
            inv.iter().any(|have| {
                if max_stack(item) > 1 {
                    same_kind(have, item) && stack(have) >= stack(item)
                } else {
                    have[..12] == item[..12] && have[16..] == item[16..]
                }
            })
        })
    }

    /// An ID a client created: later IDs from that client come after it.
    fn seen(&mut self, id: u32) {
        if CLIENT_IDS.contains(&id) {
            let c = ((id >> 21) & 0x7FF) as usize;
            if let Some(next) = self.next_id.get_mut(c) {
                *next = (*next).max(id + 1);
            }
        }
    }

    fn follow_up(&mut self, client: u8, id: Option<u32>, amount: u32) {
        if let Some(f) = self.follows.get_mut(usize::from(client)) {
            *f = Some(Follow { id, amount });
        }
    }

    fn inv(&mut self, client: u8) -> Result<&mut Vec<Item>, Problem> {
        self.inventories
            .get_mut(usize::from(client))
            .and_then(Option::as_mut)
            .ok_or_else(|| suspicious("the player has no tracked inventory"))
    }

    fn position(&mut self, client: u8, id: u32) -> Result<usize, Problem> {
        self.inv(client)?
            .iter()
            .position(|i| item_id(i) == id)
            .ok_or_else(|| suspicious(format!("item {id:08X} is not in the player's inventory")))
    }

    /// Remove `amount` of item `id` (0 = all of it) from an inventory; returns what was taken.
    fn take(&mut self, client: u8, id: u32, amount: u32) -> Result<Item, Problem> {
        let at = self.position(client, id)?;
        let inv = self.inv(client)?;
        let have = stack(&inv[at]);
        if amount == 0 || amount == have || max_stack(&inv[at]) <= 1 {
            return Ok(inv.remove(at));
        }
        if amount > have {
            return Err(suspicious(format!(
                "item {id:08X}: {amount} taken from a stack of {have}"
            )));
        }
        inv[at][5] -= amount as u8;
        let mut taken = inv[at];
        taken[5] = amount as u8;
        Ok(taken)
    }

    /// Add an item to an inventory, onto a stack of the same kind if it stacks (newserv `add_item`).
    fn give(&mut self, client: u8, item: Item) -> Result<(), Problem> {
        if item[0] == MESETA {
            self.earn(client, meseta(&item));
            return Ok(());
        }
        let inv = self.inv(client)?;
        if max_stack(&item) > 1
            && let Some(have) = inv.iter_mut().find(|h| same_kind(h, &item))
        {
            let total = u32::from(have[5]) + stack(&item);
            if total > u32::from(max_stack(&item)) {
                return Err(suspicious(format!("stack of {total} is over the limit")));
            }
            have[5] = total as u8;
            return Ok(());
        }
        if inv.len() >= INVENTORY_MAX {
            return Err(race("the inventory is full"));
        }
        inv.push(item);
        Ok(())
    }

    /// Apply every subcommand of a 0x60/0x62/0x6C/0x6D payload from `sender` (already checked by `gc_subcmd`).
    /// On a problem the rest is not applied.
    pub fn apply(&mut self, sender: u8, leader: bool, payload: &[u8]) -> Result<(), Problem> {
        for sub in subcommands(payload) {
            self.apply_one(sender, leader, sub)?;
        }
        Ok(())
    }

    pub fn apply_one(&mut self, sender: u8, leader: bool, sub: &[u8]) -> Result<(), Problem> {
        if self.paused {
            return Ok(());
        }
        let short = || suspicious(format!("6x{:02X} is too short", sub[0]));
        match sub[0] {
            // Equip, unequip: the item must be the player's.
            0x25 | 0x26 => {
                let id = u32_at(sub, 4).ok_or_else(short)?;
                let at = self.position(sender, id)?;
                if self.inv(sender)?[at][0] == MAG
                    && let Some(c) = self.character_mut(sender)
                {
                    if sub[0] == 0x25 {
                        c.mag = Some(id);
                    } else if c.mag == Some(id) {
                        c.mag = None;
                    }
                }
            }
            // Use: a tool is used up (one of a stack); other items stay (their changed data is not tracked).
            0x27 => {
                let id = u32_at(sub, 4).ok_or_else(short)?;
                let at = self.position(sender, id)?;
                if self.inv(sender)?[at][0] == TOOL {
                    let used = self.take(sender, id, 1)?;
                    if let Some(c) = self.character_mut(sender) {
                        c.use_material(&used);
                    }
                    self.moved(sender, What::Used, Some(used));
                }
            }
            // Feed a mag: both must be there. The client takes the fed item out with a 6x29 (newserv `on_feed_mag`).
            0x28 => {
                let mag = u32_at(sub, 4).ok_or_else(short)?;
                self.position(sender, mag)?;
                let id = u32_at(sub, 8).ok_or_else(short)?;
                let at = self.position(sender, id)?;
                let mut fed = self.inv(sender)?[at];
                set_single(&mut fed);
                self.follow_up(sender, Some(id), 1);
                self.moved(sender, What::Fed, Some(fed));
                if let Some(growth) = self.growth.clone()
                    && let Some((class, section_id)) =
                        self.character(sender).map(|c| (c.class, c.section_id))
                {
                    let at = self.position(sender, mag)?;
                    let mag = &mut self.inv(sender)?[at];
                    if mag[0] == MAG {
                        growth.feed(mag, &fed, class, section_id);
                    }
                }
            }
            // Level up.
            0x30 => {
                let level = u16_at(sub, 0x10).ok_or_else(short)?;
                if let (Some(growth), Some(c)) = (self.growth.clone(), self.character_mut(sender)) {
                    growth.level_up(c, level);
                }
            }
            // Delete (sold, traded away, split off): 0xFFFFFFFF is Meseta.
            0x29 => {
                let id = u32_at(sub, 4).ok_or_else(short)?;
                let amount = u32_at(sub, 8).ok_or_else(short)?;
                let follow = self
                    .follows
                    .get_mut(usize::from(sender))
                    .and_then(Option::take)
                    .is_some_and(|f| {
                        f.amount == amount && f.id.map_or(id != MESETA_ID, |of| of == id)
                    });
                let gone = if id != MESETA_ID {
                    self.take(sender, id, amount)?
                } else {
                    if let Some(p) = self.purses.get_mut(usize::from(sender)) {
                        p.have = p.have.saturating_sub(amount);
                    }
                    let mut money = [0; 0x14];
                    money[0] = MESETA;
                    money[16..].copy_from_slice(&amount.to_le_bytes());
                    money
                };
                if !follow {
                    self.moved(sender, What::Removed, Some(gone));
                }
            }
            // Drop a whole item on the floor.
            0x2A => {
                let floor = u16_at(sub, 6).ok_or_else(short)?;
                let (x, z) = f32_at(sub, 0x0C).zip(f32_at(sub, 0x14)).ok_or_else(short)?;
                let item = self.take(sender, u32_at(sub, 8).ok_or_else(short)?, 0)?;
                self.put(FloorItem { floor, x, z, item });
                self.moved(sender, What::Dropped, Some(item));
            }
            // Create an inventory item (quest rewards, a received trade).
            0x2B => {
                let item = item_at(sub, 4).ok_or_else(short)?;
                self.seen(item_id(&item));
                self.give(sender, item)?;
                self.moved(sender, What::Received, Some(item));
            }
            // Picked up by the player named at byte 4: the leader's client sends it in answer to that player's 6x5A,
            // or a player for itself.
            0x59 => {
                let picker = u16_at(sub, 4).ok_or_else(short)? as u8;
                if picker != sender && !leader {
                    return Err(suspicious(
                        "a pick-up for another player from someone who is not the leader",
                    ));
                }
                let (floor_no, id) = (
                    u16_at(sub, 6).ok_or_else(short)?,
                    u32_at(sub, 8).ok_or_else(short)?,
                );
                let Some(found) = self.floor.remove(&id) else {
                    return Err(race(format!(
                        "item {id:08X} is not on floor {floor_no} (picked up already?)"
                    )));
                };
                if let Err(e) = self.give(picker, found.item) {
                    self.put(found);
                    return Err(e);
                }
                self.moved(picker, What::PickedUp, Some(found.item));
            }
            // Destroyed floor item (the leader, when a floor holds too many).
            0x5C | 0x63 => {
                self.floor.remove(&u32_at(sub, 4).ok_or_else(short)?);
            }
            // Part of a stack (or some Meseta) dropped; the client deletes it from its inventory with a 6x29.
            0x5D => {
                let floor = u16_at(sub, 4).ok_or_else(short)?;
                let item = item_at(sub, 16).ok_or_else(short)?;
                let (x, z) = f32_at(sub, 8).zip(f32_at(sub, 12)).ok_or_else(short)?;
                let amount = meseta(&item);
                if amount > MESETA_MAX {
                    return Err(suspicious(format!(
                        "dropped {amount} Meseta, more than anyone can carry"
                    )));
                }
                self.hand_out(sender, amount);
                self.seen(item_id(&item));
                self.put(FloorItem { floor, x, z, item });
                let id = (item[0] == MESETA).then_some(MESETA_ID);
                self.follow_up(sender, id, if id.is_some() { amount } else { stack(&item) });
                self.moved(sender, What::Dropped, Some(item));
            }
            // Bought from a shop.
            0x5E => {
                let item = item_at(sub, 4).ok_or_else(short)?;
                self.seen(item_id(&item));
                self.give(sender, item)?;
                self.moved(sender, What::Bought, Some(item));
            }
            // An enemy or box drop: the leader's client rolls drops.
            0x5F => {
                if !leader {
                    return Err(suspicious(
                        "an enemy or box drop from a player who is not the leader",
                    ));
                }
                let floor = u32::from(*sub.get(4).ok_or_else(short)?);
                let item = item_at(sub, 20).ok_or_else(short)?;
                let (x, z) = f32_at(sub, 8).zip(f32_at(sub, 12)).ok_or_else(short)?;
                self.seen(item_id(&item));
                self.put(FloorItem { floor, x, z, item });
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(kind: u8, count: u8) -> Item {
        let mut i = [0u8; 0x14];
        (i[0], i[1], i[5]) = (TOOL, kind, count);
        i
    }

    fn weapon(n: u8) -> Item {
        let mut i = [0u8; 0x14];
        (i[1], i[2]) = (1, n);
        i
    }

    fn with_id(mut i: Item, id: u32) -> Item {
        i[12..16].copy_from_slice(&id.to_le_bytes());
        i
    }

    fn sub(id: u8, words: u8, client: u8, fields: &[(usize, &[u8])]) -> Vec<u8> {
        let mut v = vec![0u8; usize::from(words) * 4];
        (v[0], v[1], v[2]) = (id, words, client);
        for &(at, bytes) in fields {
            v[at..at + bytes.len()].copy_from_slice(bytes);
        }
        v
    }

    const A: u32 = 0x0001_0000; // client 0's first ID
    const B: u32 = 0x0021_0000; // client 1's first ID

    #[test]
    fn ids_follow_the_client_numbering() {
        let mut t = Tracker::default();
        t.join(0, vec![weapon(1), tool(0, 3)], true);
        t.join(1, vec![weapon(2)], false);
        assert_eq!(item_id(&t.inventory(0).unwrap()[1]), A + 1);
        assert_eq!(item_id(&t.inventory(1).unwrap()[0]), B);
        assert_eq!(t.next_id[0], A + 2, "the creator's IDs are used up");
        assert_eq!(t.next_id[1], B, "a joiner's are not (newserv)");
        t.seen(B + 7);
        assert_eq!(t.next_id[1], B + 8);
    }

    #[test]
    fn a_character_and_its_mag_are_followed() {
        use crate::growth::{ATP, tests as g};
        let mut t = Tracker {
            growth: Some(Arc::new(g::growth())),
            ..Tracker::default()
        };
        // Monomates before the mag, so feeding the last one moves the mag.
        let mag = g::mag(0, [500, 0, 0, 0]);
        t.join(0, vec![tool(0, 1), mag, mag], true);
        t.set_character(0, g::character(), Some(1));
        let mag_id = A + 1;
        t.apply(
            0,
            true,
            &sub(
                0x28,
                3,
                0,
                &[(4, &mag_id.to_le_bytes()), (8, &A.to_le_bytes())],
            ),
        )
        .unwrap();
        let worn = t.mag(0).unwrap();
        assert_eq!((item_id(worn), &worn[4..8]), (mag_id, &[249, 1, 40, 0][..]));
        // Another mag on, then off.
        let other = (A + 2).to_le_bytes();
        t.apply(0, true, &sub(0x25, 3, 0, &[(4, &other)])).unwrap();
        assert_eq!(t.mag(0).map(item_id), Some(A + 2));
        t.apply(0, true, &sub(0x26, 3, 0, &[(4, &mag_id.to_le_bytes())]))
            .unwrap();
        assert!(t.mag(0).is_some(), "that was the other one");
        t.apply(0, true, &sub(0x26, 3, 0, &[(4, &other)])).unwrap();
        assert!(t.mag(0).is_none());
        // Level 2 (1 on the wire).
        t.apply(0, true, &sub(0x30, 5, 0, &[(0x10, &[1, 0])]))
            .unwrap();
        let c = t.character(0).unwrap();
        assert_eq!((c.level, c.stats[ATP]), (1, 42));
        t.leave(0);
        assert!(t.character(0).is_none());
    }

    /// Feeding and dropping part of a stack end with a 6x29 of their own, which is not a second move.
    #[test]
    fn moves_are_noted_once() {
        let mut t = Tracker::default();
        let mut mag = [0u8; 0x14];
        mag[0] = MAG;
        t.join(0, vec![mag, tool(0, 5), weapon(1)], true);
        let ids = [A, A + 1, A + 2].map(u32::to_le_bytes);
        let delete = |id: &[u8; 4], n: u32| sub(0x29, 3, 0, &[(4, id), (8, &n.to_le_bytes())]);
        let steps = [
            sub(0x28, 3, 0, &[(4, &ids[0]), (8, &ids[1])]),
            delete(&ids[1], 1),
            sub(
                0x5D,
                10,
                0,
                &[(4, &[1, 0]), (16, &with_id(tool(0, 2), A + 9))],
            ),
            delete(&ids[1], 2),
            sub(0x27, 2, 0, &[(4, &ids[1])]),
            delete(&ids[1], 1), // sold
            sub(0x2A, 6, 0, &[(6, &[1, 0]), (8, &ids[2])]),
        ];
        for s in &steps {
            t.apply(0, true, s).unwrap();
        }
        t.leave(0);
        t.leave(0);
        let seen: Vec<_> = t
            .take_moves()
            .iter()
            .map(|m| (m.what, m.item.map(|i| stack(&i)), m.carried))
            .collect();
        assert_eq!(
            seen,
            [
                (What::Joined, None, 3),
                (What::Fed, Some(1), 3),
                (What::Dropped, Some(2), 3),
                (What::Used, Some(1), 2 + 1),
                (What::Removed, Some(1), 1 + 1),
                (What::Dropped, Some(1), 1),
                (What::Left, None, 1),
            ]
        );
        assert!(t.take_moves().is_empty());
    }

    #[test]
    fn drops_pickups_stacks_and_shops() {
        let mut t = Tracker::default();
        t.join(0, vec![weapon(1), tool(0, 3)], true);
        t.join(1, vec![tool(0, 9)], false);
        // A drops its weapon; B picks it up.
        t.apply(
            0,
            true,
            &sub(0x2A, 6, 0, &[(6, &[2, 0]), (8, &A.to_le_bytes())]),
        )
        .unwrap();
        assert_eq!((t.floor_items(), t.inventory(0).unwrap().len()), (1, 1));
        t.apply(
            1,
            false,
            &sub(
                0x59,
                3,
                1,
                &[(4, &[1, 0]), (6, &[2, 0]), (8, &A.to_le_bytes())],
            ),
        )
        .unwrap();
        assert_eq!((t.floor_items(), t.inventory(1).unwrap().len()), (0, 2));
        // Picking it up again: a race, dropped quietly.
        let again = t
            .apply(
                0,
                true,
                &sub(0x59, 3, 0, &[(4, &[1, 0]), (8, &A.to_le_bytes())]),
            )
            .unwrap_err();
        assert!(again.race);
        // A splits 2 of its 3 monomates off (6x5D, then 6x29); B picks them up onto its stack of 9: 11 > 10.
        let split = with_id(tool(0, 2), A + 5);
        t.apply(0, true, &sub(0x5D, 10, 0, &[(4, &[2, 0]), (16, &split)]))
            .unwrap();
        t.apply(
            0,
            true,
            &sub(
                0x29,
                3,
                0,
                &[(4, &(A + 1).to_le_bytes()), (8, &2u32.to_le_bytes())],
            ),
        )
        .unwrap();
        assert_eq!(t.inventory(0).unwrap()[0][5], 1, "one monomate left");
        let over = t
            .apply(
                0,
                true,
                &sub(0x59, 3, 0, &[(4, &[1, 0]), (8, &(A + 5).to_le_bytes())]),
            )
            .unwrap_err();
        assert!(
            !over.race && over.reason.contains("over the limit"),
            "{over:?}"
        );
        assert_eq!(t.floor_items(), 1, "put back");
        // A buys a weapon and uses its last monomate.
        let bought = with_id(weapon(9), A + 6);
        t.apply(0, true, &sub(0x5E, 6, 0, &[(4, &bought)])).unwrap();
        t.apply(0, true, &sub(0x27, 2, 0, &[(4, &(A + 1).to_le_bytes())]))
            .unwrap();
        assert_eq!(
            t.inventory(0).unwrap().len(),
            1,
            "monomate used up, weapon bought"
        );
        assert_eq!(t.next_id[0], A + 7);
    }

    #[test]
    fn items_that_were_never_there_are_suspicious() {
        let mut t = Tracker::default();
        t.join(0, vec![weapon(1)], true);
        t.join(1, vec![], false);
        let e = t
            .apply(1, false, &sub(0x2A, 6, 1, &[(8, &0x1234u32.to_le_bytes())]))
            .unwrap_err();
        assert!(!e.race && e.reason.contains("not in the player's inventory"));
        let for_a = sub(0x59, 3, 1, &[(4, &[0, 0]), (8, &A.to_le_bytes())]);
        assert!(
            !t.apply(1, false, &for_a).unwrap_err().race,
            "picking up for someone else: leader only"
        );
        let drop = sub(0x5F, 11, 0, &[(4, &[1]), (20, &with_id(weapon(5), A + 9))]);
        assert!(
            !t.apply(1, false, &drop).unwrap_err().race,
            "only the leader rolls drops"
        );
        t.apply(0, true, &drop).unwrap();
        assert_eq!(t.floor_items(), 1);
        assert!(
            t.apply(
                0,
                true,
                &sub(
                    0x29,
                    3,
                    0,
                    &[(4, &A.to_le_bytes()), (8, &3u32.to_le_bytes())]
                )
            )
            .is_ok(),
            "a non-stackable item is deleted whole"
        );
    }

    fn money(amount: u32, id: u32) -> Item {
        let mut m = [0u8; 0x14];
        m[0] = MESETA;
        m[16..20].copy_from_slice(&amount.to_le_bytes());
        with_id(m, id)
    }

    #[test]
    fn meseta_is_followed_and_impossible_amounts_stand_out() {
        let mut t = Tracker::default();
        t.join(0, vec![], true);
        t.join(1, vec![], false);
        t.set_meseta(0, 5000);
        let drop = |amount, id| sub(0x5D, 10, 0, &[(4, &[2, 0]), (16, &money(amount, id))]);
        t.apply(0, true, &drop(3000, A)).unwrap();
        let spent = sub(0x29, 3, 0, &[(4, &[0xFF; 4]), (8, &3000u32.to_le_bytes())]);
        t.apply(0, true, &spent).unwrap();
        let pick = sub(0x59, 3, 1, &[(4, &[1, 0]), (8, &A.to_le_bytes())]);
        t.apply(1, false, &pick).unwrap();
        assert_eq!((t.meseta(0), t.meseta(1)), (2000, 3000));
        assert!(t.apply(1, false, &pick).unwrap_err().race, "only once");
        assert!(!t.apply(0, true, &drop(1_000_000, A + 1)).unwrap_err().race);
        assert!(t.owns(0, &money(999_999, 0)) && !t.owns(0, &money(1_000_000, 0)));
        // A full bank could explain this much, but not more.
        t.apply(0, true, &drop(999_999, A + 1)).unwrap();
        assert_eq!(t.take_notice(), None);
        t.apply(0, true, &drop(5000, A + 2)).unwrap();
        assert!(t.take_notice().unwrap().contains("handed out 1007999"));
    }

    #[test]
    fn quests_with_their_own_equipment_are_not_tracked() {
        let mut t = Tracker::default();
        t.join(0, vec![], true);
        t.server_drop(1, 0.0, 0.0, weapon(1));
        t.quest_started(true);
        assert_eq!(t.floor_items(), 0);
        t.apply(0, true, &sub(0x2A, 6, 0, &[(8, &[9])])).unwrap();
        assert!(t.owns(0, &weapon(3)));
        t.quest_started(false);
        assert_eq!(
            item_id(&t.server_drop(1, 0.0, 0.0, weapon(1))),
            SERVER_IDS + 1
        );
        assert!(t.apply(0, true, &sub(0x2A, 6, 0, &[(8, &[9])])).is_err());
    }

    #[test]
    fn created_items() {
        assert_eq!(create([0, 1, 0], 1).unwrap()[..4], [0, 1, 0, 0]);
        assert!(create([0, 1, 0], 2).is_err(), "weapons do not stack");
        assert_eq!(create([3, 0, 0], 10).unwrap()[5], 10);
        assert!(create([3, 0, 0], 11).is_err() && create([3, 0, 0], 0).is_err());
        assert!(create([3, 0, 0], 256 + 5).is_err());
        assert_eq!(meseta(&create([4, 0, 0], 500).unwrap()), 500);
        assert!(create([4, 0, 0], MESETA_MAX + 1).is_err());
        let mag = crate::growth::Mag::new(&create([2, 0, 0], 1).unwrap());
        assert_eq!((mag.stats, mag.synchro, mag.iq), ([500, 0, 0, 0], 40, 0));
        assert_eq!(mag.level(), 5);
    }

    #[test]
    fn trades_need_the_items() {
        let mut t = Tracker::default();
        t.join(0, vec![weapon(1), tool(0, 3)], true);
        let mut offered = weapon(1);
        offered[12..16].fill(0xFF); // GC trade lists carry no IDs
        assert!(t.owns(0, &offered));
        assert!(t.owns(0, &tool(0, 3)) && !t.owns(0, &tool(0, 4)));
        assert!(!t.owns(0, &weapon(2)));
    }
}
