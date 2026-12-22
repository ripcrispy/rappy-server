//! Item tracking for one game (slice 1 of map and item tracking, TD-35): every floor item and every player's
//! inventory, followed from the item subcommands the clients relay, as newserv does (`ReceiveSubcommands.cc` item
//! handlers and `Lobby` item IDs @e37f12ab, MIT, see `LICENSES/newserv-MIT.txt`).
//!
//! Item IDs: each client numbers items from `0x00010000 + (client id << 21)`; a player entering gets IDs for its
//! inventory from its slot's counter (consumed only for the game's creator, as newserv), and every ID a client creates
//! later (drops, purchases, rewards) raises that counter.
//!
//! shortcut: not tracked are Meseta and what using items or feeding mags does to item data (only that they are
//! consumed); stack limits are newserv's GC defaults. Upgrade with the item tables (server-side drops, slice 3).

use std::collections::HashMap;

pub type Item = [u8; 0x14];

const TOOL: u8 = 3;
const MESETA: u8 = 4;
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

fn suspicious(reason: impl Into<String>) -> Problem {
    Problem {
        reason: reason.into(),
        race: false,
    }
}

#[derive(Debug)]
pub struct Tracker {
    /// Floor items by ID: (floor, item).
    floor: HashMap<u32, (u32, Item)>,
    inventories: [Option<Vec<Item>>; 4],
    next_id: [u32; 4],
}

impl Default for Tracker {
    fn default() -> Self {
        Self {
            floor: HashMap::new(),
            inventories: Default::default(),
            next_id: std::array::from_fn(|c| 0x0001_0000 + ((c as u32) << 21)),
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
    }

    pub fn leave(&mut self, client: u8) {
        if let Some(inv) = self.inventories.get_mut(usize::from(client)) {
            *inv = None;
        }
    }

    pub fn inventory(&self, client: u8) -> Option<&[Item]> {
        self.inventories.get(usize::from(client))?.as_deref()
    }

    pub fn floor_items(&self) -> usize {
        self.floor.len()
    }

    /// Whether `client` has `item` (matched by its data, not its ID: on GC trade lists carry no IDs) in at least
    /// that quantity. Meseta is not tracked, so it always passes.
    pub fn owns(&self, client: u8, item: &Item) -> bool {
        if item[0] == MESETA {
            return true;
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
            return Err(Problem {
                reason: "the inventory is full".into(),
                race: true,
            });
        }
        inv.push(item);
        Ok(())
    }

    /// Apply every subcommand of a 0x60/0x62/0x6C/0x6D payload from `sender` (already checked by `gc_subcmd`).
    /// On a problem the rest is not applied.
    pub fn apply(&mut self, sender: u8, leader: bool, payload: &[u8]) -> Result<(), Problem> {
        let mut rest = payload;
        while rest.len() >= 4 {
            let len = match rest[1] {
                0 => u32_at(rest, 4).map_or(rest.len(), |n| n as usize),
                words => usize::from(words) * 4,
            }
            .clamp(4, rest.len());
            let (sub, tail) = rest.split_at(len);
            self.apply_one(sender, leader, sub)?;
            rest = tail;
        }
        Ok(())
    }

    fn apply_one(&mut self, sender: u8, leader: bool, sub: &[u8]) -> Result<(), Problem> {
        let short = || suspicious(format!("6x{:02X} is too short", sub[0]));
        match sub[0] {
            // Equip, unequip: the item must be the player's.
            0x25 | 0x26 => {
                self.position(sender, u32_at(sub, 4).ok_or_else(short)?)?;
            }
            // Use: a tool is used up (one of a stack); other items stay (their changed data is not tracked).
            0x27 => {
                let id = u32_at(sub, 4).ok_or_else(short)?;
                let at = self.position(sender, id)?;
                if self.inv(sender)?[at][0] == TOOL {
                    self.take(sender, id, 1)?;
                }
            }
            // Feed a mag: the mag must be there; one of the fed item is used up.
            0x28 => {
                self.position(sender, u32_at(sub, 4).ok_or_else(short)?)?;
                self.take(sender, u32_at(sub, 8).ok_or_else(short)?, 1)?;
            }
            // Delete (sold, traded away, split off): 0xFFFFFFFF is Meseta.
            0x29 => {
                let id = u32_at(sub, 4).ok_or_else(short)?;
                if id != 0xFFFF_FFFF {
                    self.take(sender, id, u32_at(sub, 8).ok_or_else(short)?)?;
                }
            }
            // Drop a whole item on the floor.
            0x2A => {
                let floor = u16_at(sub, 6).ok_or_else(short)?;
                let item = self.take(sender, u32_at(sub, 8).ok_or_else(short)?, 0)?;
                self.floor.insert(item_id(&item), (floor, item));
            }
            // Create an inventory item (quest rewards, a received trade).
            0x2B => {
                let item = item_at(sub, 4).ok_or_else(short)?;
                self.seen(item_id(&item));
                self.give(sender, item)?;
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
                let Some((_, item)) = self.floor.remove(&id) else {
                    return Err(Problem {
                        reason: format!(
                            "item {id:08X} is not on floor {floor_no} (picked up already?)"
                        ),
                        race: true,
                    });
                };
                if let Err(e) = self.give(picker, item) {
                    self.floor.insert(id, (floor_no, item));
                    return Err(e);
                }
            }
            // Destroyed floor item (the leader, when a floor holds too many).
            0x5C | 0x63 => {
                self.floor.remove(&u32_at(sub, 4).ok_or_else(short)?);
            }
            // Part of a stack (or some Meseta) dropped; the client deletes it from its inventory with a 6x29.
            0x5D => {
                let floor = u16_at(sub, 4).ok_or_else(short)?;
                let item = item_at(sub, 16).ok_or_else(short)?;
                self.seen(item_id(&item));
                self.floor.insert(item_id(&item), (floor, item));
            }
            // Bought from a shop.
            0x5E => {
                let item = item_at(sub, 4).ok_or_else(short)?;
                self.seen(item_id(&item));
                self.give(sender, item)?;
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
                self.seen(item_id(&item));
                self.floor.insert(item_id(&item), (floor, item));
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
        assert!(
            t.owns(1, &{
                let mut m = [0u8; 0x14];
                m[0] = MESETA;
                m
            }),
            "Meseta is not tracked"
        );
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
