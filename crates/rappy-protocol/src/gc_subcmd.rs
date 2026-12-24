//! Validation of GameCube Ep I&II game subcommands carried by 0x60/0x62/0x6C/0x6D before the server relays them.
//!
//! Framing rules follow newserv `ReceiveSubcommands.cc` `on_subcommand_multi` (@e37f12ab). The per-subcommand table is
//! derived from newserv's `subcommand_definitions` and the checks inside each handler, reviewed by hand:
//! - **invalid** = newserv `on_invalid`, plus Blue Burst / Episode III / Xbox / newserv-debug subcommands (not sent by
//!   GC Ep I&II clients), and 6x94 (warp), which newserv refuses from clients (`on_warp`): it moves other players;
//! - **game-only** = newserv drops it outside games, plus item, warp and joining-player-sync subcommands that only make
//!   sense in a game (our call where newserv's handler does not gate explicitly);
//! - **lobby-only** = newserv `on_forward_check_lobby*`;
//! - **sender id** = newserv drops it unless the `G_ClientIDHeader` client id (u16 at byte 2) is the sender's; symbol
//!   chat (6x07, u32) and challenge records (6x7C, u16) have an unused header and the id at byte 4 instead;
//!   6x70 (player data for a joiner) has it at byte 8, and the game deletes the player who had that id before;
//! - **private-only** = joining-player sync data, only valid as 0x62/0x6D to one client (newserv `get_sync_target`).
//!
//! Beyond structure and identity, `in_range` checks only the numbers a retail client uses as an array index unchecked
//! and the unpacked size of join data (found by the Rappy project, confirmed in pso-decomp @5a79d15c). Item contents,
//! positions, damage and the states in join data are not checked.

use crate::gc_sync::{PLAYER_LEN, bc0_decompress};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Where {
    Never,
    Lobby,
    Game,
    Both,
}

#[derive(Debug, Clone, Copy)]
struct Rule {
    place: Where,
    sender_id: bool,
    private_only: bool,
}

const fn rule(place: Where, sender_id: bool) -> Rule {
    Rule {
        place,
        sender_id,
        private_only: false,
    }
}

const INVALID: &[u8] = &[
    0x00, 0x01, 0x02, 0x03, 0x08, 0x09, 0x0F, 0x1A, 0x1D, 0x1E, 0x35, 0x3D, 0x51, 0x94, 0xAC, 0xB6,
    0xB9, 0xD3, 0xDB, 0xDD,
];
const LOBBY_SENDER: &[u8] = &[0xAF, 0xB0];
const LOBBY: &[u8] = &[0x79];
const BOTH_SENDER: &[u8] = &[
    0x07, 0x20, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2A, 0x2C, 0x2D, 0x2E, 0x3E, 0x3F, 0x40,
    0x41, 0x42, 0x52, 0x55, 0x56, 0x57, 0x58, 0x7C, 0xAE,
];
const BOTH: &[u8] = &[
    0x04, 0x06, 0x1F, 0x21, 0x3B, 0x3C, 0x54, 0x5B, 0x74, 0x78, 0x7B, 0x7E, 0x9E, 0xA7, 0xAB, 0xB1,
    0xB2,
];
const GAME_SENDER: &[u8] = &[
    0x0C, 0x29, 0x2F, 0x43, 0x44, 0x45, 0x48, 0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x50, 0x5E, 0x7A, 0x8D,
    0x9A,
];
const SYNC_PRIVATE: &[u8] = &[0x6B, 0x6C, 0x6D, 0x6E, 0x6F, 0x70];

const fn contains(list: &[u8], x: u8) -> bool {
    let mut i = 0;
    while i < list.len() {
        if list[i] == x {
            return true;
        }
        i += 1;
    }
    false
}

/// 0x00–0xB2 not listed above are game-only; 0xB3 and up are BB/Ep3/Xbox/debug, so invalid for GC Ep I&II.
const TABLE: [Rule; 256] = {
    let mut t = [rule(Where::Never, false); 256];
    let mut i = 0;
    while i < 256 {
        let s = i as u8;
        t[i] = if contains(INVALID, s) || s >= 0xB3 {
            rule(Where::Never, false)
        } else if contains(LOBBY_SENDER, s) {
            rule(Where::Lobby, true)
        } else if contains(LOBBY, s) {
            rule(Where::Lobby, false)
        } else if contains(BOTH_SENDER, s) {
            rule(Where::Both, true)
        } else if contains(BOTH, s) {
            rule(Where::Both, false)
        } else if contains(GAME_SENDER, s) {
            rule(Where::Game, true)
        } else if contains(SYNC_PRIVATE, s) {
            Rule {
                place: Where::Game,
                sender_id: s == 0x70,
                private_only: true,
            }
        } else {
            rule(Where::Game, false)
        };
        i += 1;
    }
    t
};

/// Why a command was not relayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    /// Framing is broken (sizes do not add up). Reference servers disconnect the client for this.
    Malformed,
    /// Subcommand not valid for GC Ep I&II.
    Unknown(u8),
    /// Valid subcommand, wrong room type (e.g. an item drop in a lobby).
    WrongPlace(u8),
    /// Claims to act for another player.
    WrongSender(u8),
    /// Sync data sent to everyone instead of one client.
    NotPrivate(u8),
    /// An index or unpacked data that does not fit the receiving game's tables.
    OutOfRange(u8),
}

/// Floors of the game's per-floor tables (pso-decomp `FLOOR_COUNT`).
const FLOORS: u32 = 0x12;
/// Characters 6x69 can create (pso-decomp `NPC_PLAYER_TEMPLATE_COUNT`).
const NPC_TYPES: u16 = 64;

/// Bytes the game has for an unpacked 6x6B-6x6E (pso-decomp `ENEMY_STATE_RECORD_COUNT` * 12, `SET_OBJECT_ROW_COUNT` * 4,
/// `SYNC_BUFFER_SIZE`, `GameStateSyncScratch`).
const JOIN_DATA_ROOM: [usize; 4] = [0x87C0, 0x2E80, 0x8000, 0x4008];

/// Unpacked 6x6D: the game copies as many items per floor as it counts, into 192 places (pso-decomp
/// `G_SyncItemState_6x6D_Decompressed::apply`).
fn floor_items_fit(data: &[u8]) -> bool {
    let Some(counts) = data.get(0x50..0x8C) else {
        return false;
    };
    let mut items = 0;
    for n in counts.as_chunks().0 {
        let n = u32::from_le_bytes(*n);
        if n > 192 {
            return false;
        }
        items += n as usize;
    }
    data.len() >= 0x8C + items * 0x24
}

/// Unpacked 6x6E: three sizes, then set flags (with their own positions and counts), event flags and switches. The game
/// follows the positions and copies the switches into 0x240 bytes whatever their size (pso-decomp
/// `handle_6x6E_sync_game_state`).
fn set_flags_fit(data: &[u8]) -> bool {
    let u16_at = |at: usize| {
        Some(usize::from(u16::from_le_bytes(
            *data.get(at..)?.first_chunk()?,
        )))
    };
    let u32_at = |at: usize| {
        Some(u64::from(u32::from_le_bytes(
            *data.get(at..)?.first_chunk()?,
        )))
    };
    let fits = || {
        let (sets, events, switches) = (u16_at(2)?, u16_at(4)?, u16_at(6)?);
        let flags_end = (u32_at(8)? + 2 * u32_at(0x0C)?).max(u32_at(0x10)? + 2 * u32_at(0x14)?);
        // The game forgets the 8 bytes of sizes when it packs this, so the last 8 are missing (newserv).
        let sent = data.len() + 8;
        // Not against `sets`: the game works that size out separately.
        Some(
            8 + flags_end <= sent as u64
                && switches <= 0x240
                && 8 + sets + events + switches <= sent,
        )
    };
    fits().unwrap_or(false)
}

/// The player slot a 6x69 creates an NPC in (commands 0 and 3), if `sub` is one.
pub fn created_npc_slot(sub: &[u8]) -> Option<u8> {
    match *sub {
        [0x69, _, _, _, _, _, slot, 0, 0 | 3, 0, ..] => Some(slot),
        _ => None,
    }
}

/// The indexes in a subcommand fit the receiving game's tables; a command too short to hold them does not pass. The
/// numbers are signed in the game; read as unsigned here, so negative ones are too large.
fn in_range(sub: &[u8]) -> bool {
    let u16_at = |at: usize| Some(u16::from_le_bytes(sub.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(sub.get(at..at + 4)?.try_into().ok()?));
    match sub[0] {
        // Destroyed floor item: floor.
        0x5C | 0x63 => u32_at(8).is_some_and(|floor| floor < FLOORS),
        // Wave started: floor.
        0x67 => u32_at(4).is_some_and(|floor| floor < FLOORS),
        // NPC control: 0 and 3 create a character of a type in a player slot; the others use neither number.
        0x69 => match u16_at(8) {
            Some(0 | 3) => {
                u16_at(6).is_some_and(|slot| slot < 4)
                    && u16_at(0x0A).is_some_and(|t| t < NPC_TYPES)
            }
            command => command.is_some(),
        },
        // State for a joiner: the game unpacks as many bytes as the u32 at 0x0C says, even past the end of the command,
        // and does not limit the result.
        id @ 0x6B..=0x6E => u32_at(0x0C)
            .and_then(|coded| sub[0x10..].get(..coded as usize))
            .and_then(|coded| bc0_decompress(coded, JOIN_DATA_ROOM[usize::from(id - 0x6B)]))
            .is_some_and(|data| match id {
                0x6D => floor_items_fit(&data),
                0x6E => set_flags_fit(&data),
                _ => true,
            }),
        // Player data for a joiner: the game reads all of it whatever the size, then as many items as it counts.
        0x70 => sub.len() == PLAYER_LEN && u32_at(0x144).is_some_and(|items| items <= 30),
        // Something defeated or opened: floor.
        0x76 => u16_at(4).is_some_and(|floor| u32::from(floor) < FLOORS),
        // Battle data: 4 marks a player as ready.
        0x7D => sub.get(4) != Some(&4) || u32_at(8).is_some_and(|player| player < 4),
        _ => true,
    }
}

/// Context of the sending client.
#[derive(Debug, Clone, Copy)]
pub struct Sender {
    pub client_id: u8,
    pub in_game: bool,
    /// The command was 0x62/0x6D (to one client) rather than 0x60/0x6C (to everyone).
    pub private: bool,
}

/// Check every subcommand in a 0x60/0x62/0x6C/0x6D payload. The command is relayed only if all pass.
pub fn check(payload: &[u8], sender: Sender) -> Result<(), Reject> {
    if payload.is_empty() {
        return Err(Reject::Malformed);
    }
    let mut rest = payload;
    while !rest.is_empty() {
        if rest.len() < 4 {
            return Err(Reject::Malformed);
        }
        let len = match rest[1] {
            0 => {
                // Extended header: u32 byte size at offset 4, at least 8 and 4-aligned.
                let size = rest.get(4..8).ok_or(Reject::Malformed)?;
                let n = u32::from_le_bytes(size.try_into().expect("4 bytes")) as usize;
                if n < 8 || !n.is_multiple_of(4) {
                    return Err(Reject::Malformed);
                }
                n
            }
            words => usize::from(words) * 4,
        };
        if len > rest.len() {
            return Err(Reject::Malformed);
        }
        let (sub, tail) = rest.split_at(len);
        let id = sub[0];
        let r = TABLE[usize::from(id)];
        match (r.place, sender.in_game) {
            (Where::Never, _) => return Err(Reject::Unknown(id)),
            (Where::Lobby, true) | (Where::Game, false) => return Err(Reject::WrongPlace(id)),
            _ => {}
        }
        let claimed = match id {
            0x07 => sub
                .get(4..8)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            0x70 => sub
                .get(8..10)
                .map(|b| u32::from(u16::from_le_bytes([b[0], b[1]]))),
            // Not a player: asks everyone for their records (pso-decomp `send_6x7c_request_all_records`).
            0x7C if sub.get(4..6) == Some(&[0xFF, 0xFF]) => Some(u32::from(sender.client_id)),
            0x7C => sub
                .get(4..6)
                .map(|b| u32::from(u16::from_le_bytes([b[0], b[1]]))),
            _ => Some(u32::from(u16::from_le_bytes([sub[2], sub[3]]))),
        };
        if r.sender_id && claimed != Some(u32::from(sender.client_id)) {
            return Err(Reject::WrongSender(id));
        }
        if r.private_only && !sender.private {
            return Err(Reject::NotPrivate(id));
        }
        if !in_range(sub) {
            return Err(Reject::OutOfRange(id));
        }
        rest = tail;
    }
    Ok(())
}

/// The floor the sender moved to, if `payload` starts with a 6x1F (set floor) or 6x21 (inter-level warp) (newserv
/// `on_change_floor_6x1F` / `6x21`: a u32 at byte 4; the sender id was checked by `check`).
pub fn reported_floor(payload: &[u8]) -> Option<u32> {
    match payload {
        [0x1F | 0x21, _, _, _, a, b, c, d, ..] => Some(u32::from_le_bytes([*a, *b, *c, *d])),
        _ => None,
    }
}

/// Where (x, z) the sender stands or is going, if `payload` starts with a 6x3E/6x3F (stop, set position) or 6x40/6x42
/// (walk, run) (newserv `CommandFormats.hh`).
pub fn reported_position(payload: &[u8]) -> Option<(f32, f32)> {
    let (x, z) = match payload.first()? {
        0x3E | 0x3F => (0x0C, 0x14),
        0x40 | 0x42 => (4, 8),
        _ => return None,
    };
    let at = |i: usize| Some(f32::from_le_bytes(payload.get(i..i + 4)?.try_into().ok()?));
    let (x, z) = (at(x)?, at(z)?);
    (x.is_finite() && z.is_finite()).then_some((x, z))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOBBY_PUB: Sender = Sender {
        client_id: 2,
        in_game: false,
        private: false,
    };
    const GAME_PUB: Sender = Sender {
        client_id: 2,
        in_game: true,
        private: false,
    };
    const GAME_PRIV: Sender = Sender {
        client_id: 2,
        in_game: true,
        private: true,
    };

    /// A subcommand of `words` 4-byte words with the client id field set.
    fn sub(id: u8, words: u8, client: u16) -> Vec<u8> {
        let mut v = vec![0u8; usize::from(words) * 4];
        v[0] = id;
        v[1] = words;
        v[2..4].copy_from_slice(&client.to_le_bytes());
        v
    }

    #[test]
    fn lists_do_not_overlap() {
        let lists = [
            INVALID,
            LOBBY_SENDER,
            LOBBY,
            BOTH_SENDER,
            BOTH,
            GAME_SENDER,
            SYNC_PRIVATE,
        ];
        for (i, a) in lists.iter().enumerate() {
            for b in &lists[i + 1..] {
                assert!(
                    a.iter().all(|x| !b.contains(x)),
                    "overlap between rule lists"
                );
            }
        }
    }

    #[test]
    fn movement_in_lobby_must_be_the_senders_own() {
        assert_eq!(check(&sub(0x3E, 6, 2), LOBBY_PUB), Ok(()));
        assert_eq!(
            check(&sub(0x3E, 6, 3), LOBBY_PUB),
            Err(Reject::WrongSender(0x3E))
        );
    }

    /// Found live: a symbol chat from client 0 has 0 at byte 4 and whatever the client left at bytes 2-3.
    #[test]
    fn symbol_chat_and_challenge_records_carry_the_id_at_byte_4() {
        let mut symbol = sub(0x07, 0x11, 0xFFFF);
        symbol[4] = 2;
        assert_eq!(check(&symbol, LOBBY_PUB), Ok(()));
        symbol[6] = 1;
        assert_eq!(
            check(&symbol, LOBBY_PUB),
            Err(Reject::WrongSender(0x07)),
            "all 4 bytes"
        );
        let mut records = sub(0x7C, 3, 0);
        records[4] = 2;
        assert_eq!(check(&records, GAME_PUB), Ok(()));
        for other in [3u16, 7, 0x00FF, 0xFF02] {
            records[4..6].copy_from_slice(&other.to_le_bytes());
            assert_eq!(check(&records, GAME_PUB), Err(Reject::WrongSender(0x7C)));
        }
        records[4..6].fill(0xFF); // the request for everyone's records
        assert_eq!(check(&records, GAME_PUB), Ok(()));
        assert_eq!(
            check(&sub(0x07, 1, 2), LOBBY_PUB),
            Err(Reject::WrongSender(0x07)),
            "too short to hold the id"
        );
    }

    #[test]
    fn game_only_and_lobby_only_are_enforced() {
        assert_eq!(
            check(&sub(0x5F, 8, 0), LOBBY_PUB),
            Err(Reject::WrongPlace(0x5F)),
            "box drop in lobby"
        );
        assert_eq!(check(&sub(0x5F, 8, 0), GAME_PUB), Ok(()));
        assert_eq!(
            check(&sub(0x79, 4, 0), GAME_PUB),
            Err(Reject::WrongPlace(0x79)),
            "gogo ball in game"
        );
        assert_eq!(
            check(&sub(0x2F, 3, 2), LOBBY_PUB),
            Err(Reject::WrongPlace(0x2F)),
            "HP change in lobby"
        );
        assert_eq!(
            check(&sub(0x2F, 3, 1), GAME_PUB),
            Err(Reject::WrongSender(0x2F))
        );
    }

    #[test]
    fn unknown_and_other_version_subcommands_are_rejected() {
        for id in [0x00, 0x1D, 0xB5, 0xC1, 0xE4, 0xFF] {
            assert_eq!(
                check(&sub(id, 2, 2), GAME_PUB),
                Err(Reject::Unknown(id)),
                "{id:#x}"
            );
        }
    }

    #[test]
    fn indexes_must_fit_the_games_tables() {
        // (command, words, [(offset, bytes)], passes)
        type Case<'a> = (u8, u8, &'a [(usize, &'a [u8])], bool);
        let cases: &[Case<'_>] = &[
            (0x5C, 3, &[(8, &[0x11, 0, 0, 0])], true),
            (0x5C, 3, &[(8, &[0xFF; 4])], false),
            (0x63, 3, &[(8, &[0x11, 0, 0, 0])], true),
            (0x63, 3, &[(8, &[0x12, 0, 0, 0])], false),
            (0x63, 3, &[(8, &[0xFF; 4])], false),
            (0x63, 2, &[], false), // too short
            (0x67, 4, &[(4, &[0x11, 0, 0, 0])], true),
            (0x67, 4, &[(4, &[0x12, 0, 0, 0])], false),
            (0x67, 4, &[(4, &[1, 0, 1, 0])], false),
            (0x69, 3, &[(6, &[1, 0]), (0x0A, &[63, 0])], true),
            (0x69, 3, &[(6, &[1, 0]), (0x0A, &[64, 0])], false),
            (0x69, 3, &[(6, &[4, 0])], false),
            (0x69, 3, &[(8, &[3, 0]), (0x0A, &[0xFF, 0xFF])], false),
            // Stop and play leave the last field as it was in memory.
            (0x69, 3, &[(8, &[1, 0]), (0x0A, &[0xFF, 0xFF])], true),
            (0x69, 3, &[(6, &[0xFF, 0xFF]), (8, &[2, 0])], true),
            (0x76, 2, &[(4, &[0x11, 0])], true),
            (0x76, 2, &[(4, &[0x12, 0])], false),
            (0x76, 2, &[(4, &[0xFF, 0xFF])], false),
            (0x7D, 6, &[(4, &[4]), (8, &[3, 0, 0, 0])], true),
            (0x7D, 6, &[(4, &[4]), (8, &[4, 0, 0, 0])], false),
            (0x7D, 6, &[(4, &[4]), (8, &[0xFF; 4])], false),
            (0x7D, 6, &[(4, &[0]), (8, &[0xFF; 4])], true),
        ];
        for &(id, words, fields, passes) in cases {
            let mut s = sub(id, words, 0);
            for (at, bytes) in fields {
                s[*at..at + bytes.len()].copy_from_slice(bytes);
            }
            let want = if passes {
                Ok(())
            } else {
                Err(Reject::OutOfRange(id))
            };
            assert_eq!(check(&s, GAME_PUB), want, "{s:02X?}");
            // Also behind another subcommand.
            let mut two = sub(0x05, 3, 0);
            two.extend_from_slice(&s);
            assert_eq!(check(&two, GAME_PUB), want, "second: {s:02X?}");
        }
    }

    /// A 6x70 whose record is about `client`.
    fn player(client: u16) -> Vec<u8> {
        let mut p = vec![0; PLAYER_LEN];
        p[0] = 0x70;
        p[4..8].copy_from_slice(&(PLAYER_LEN as u32).to_le_bytes());
        p[8..10].copy_from_slice(&client.to_le_bytes());
        p
    }

    #[test]
    fn player_data_is_whole_and_the_senders_own() {
        // Another player's id, and ids outside the game's tables.
        for client in [0, 3, 4, 7, 0xFFFF] {
            let forged = player(client);
            assert_eq!(check(&forged, GAME_PRIV), Err(Reject::WrongSender(0x70)));
            let mut two = sub(0x05, 3, 0);
            two.extend_from_slice(&forged);
            assert_eq!(check(&two, GAME_PRIV), Err(Reject::WrongSender(0x70)));
        }
        let mut items = player(2);
        items[0x144] = 30;
        assert_eq!(check(&items, GAME_PRIV), Ok(()));
        items[0x144] = 31;
        assert_eq!(check(&items, GAME_PRIV), Err(Reject::OutOfRange(0x70)));
        items[0x144..0x148].fill(0xFF);
        assert_eq!(check(&items, GAME_PRIV), Err(Reject::OutOfRange(0x70)));
        let mut short = player(2);
        short.truncate(0x200);
        short[4..8].copy_from_slice(&0x200u32.to_le_bytes());
        assert_eq!(check(&short, GAME_PRIV), Err(Reject::OutOfRange(0x70)));
    }

    #[test]
    fn sync_data_only_privately() {
        assert_eq!(check(&player(2), GAME_PUB), Err(Reject::NotPrivate(0x70)));
        assert_eq!(check(&player(2), GAME_PRIV), Ok(()));
        // Extended header form (size byte 0, u32 size).
        let mut ext = vec![0x6B, 0, 0, 0, 16, 0, 0, 0];
        ext.extend_from_slice(&[0; 8]);
        assert_eq!(check(&ext, GAME_PRIV), Ok(()));
    }

    /// Join data `id` holding `coded` and claiming `coded_len` bytes of it.
    fn join_data(id: u8, coded: &[u8], coded_len: usize) -> Vec<u8> {
        let mut p = vec![id, 0, 0, 0];
        let size = (0x10 + coded.len()).next_multiple_of(4);
        for n in [size, 0, coded_len] {
            p.extend_from_slice(&(n as u32).to_le_bytes());
        }
        p.extend_from_slice(coded);
        p.resize(size, 0);
        p
    }

    #[test]
    fn join_data_must_fit_the_games_memory() {
        for (id, room) in (0x6B..).zip(JOIN_DATA_ROOM) {
            let full = crate::gc_sync::bc0_compress(&vec![0; room]);
            let over = crate::gc_sync::bc0_compress(&vec![0; room + 1]);
            let refused = Err(Reject::OutOfRange(id));
            let full = join_data(id, &full, full.len());
            assert_eq!(check(&full, GAME_PRIV), Ok(()), "{id:#x}");
            let over = join_data(id, &over, over.len());
            assert_eq!(check(&over, GAME_PRIV), refused);
            let mut two = sub(0x05, 3, 0);
            two.extend_from_slice(&over);
            assert_eq!(check(&two, GAME_PRIV), refused, "behind another");
            // More data claimed than sent: the game would read on past the command.
            for claimed in [9, 0x7FFF_FFFF, 0xFFFF_FFFF] {
                let past = join_data(id, &[0xFF; 8], claimed);
                assert_eq!(check(&past, GAME_PRIV), refused);
            }
            assert_eq!(check(&sub(id, 3, 0), GAME_PRIV), refused, "too short");
        }
        // The smallest attacks: only copies of 18 bytes.
        for (id, copies) in [(0x6C, 662), (0x6B, 1931)] {
            let eight = [vec![0], [0, 0x0F].repeat(8)].concat();
            let coded = eight.repeat(copies / 8 + 1);
            let attack = join_data(id, &coded, coded.len());
            assert_eq!(check(&attack, GAME_PRIV), Err(Reject::OutOfRange(id)));
        }
    }

    #[test]
    fn counts_inside_join_data_must_fit() {
        // (command, unpacked size, [(offset, u16)], passes)
        type Case<'a> = (u8, usize, &'a [(usize, u16)], bool);
        const SETS: [(usize, u16); 7] = [
            (2, 0x16), // set flags, 2 bytes of events, the switches
            (4, 2),
            (6, 0x240),
            (8, 0x10), // 2 objects at 0x10, 1 enemy at 0x14
            (0x0C, 2),
            (0x10, 0x14),
            (0x14, 1),
        ];
        const SETS_LEN: usize = 8 + 0x16 + 2 + 0x240;
        let changed = |at: usize, n: u16| {
            let mut s = SETS.to_vec();
            s.push((at, n));
            s
        };
        let cases: &[Case<'_>] = &[
            (0x6D, 0x8C, &[], true),
            (0x6D, 0x8B, &[], false),
            (0x6D, 0x8C + 192 * 0x24, &[(0x54, 192)], true),
            (0x6D, 0x8C + 192 * 0x24 - 1, &[(0x54, 192)], false),
            (0x6D, 0x8000, &[(0x88, 193)], false),
            (0x6D, 0x8000, &[(0x52, 0xFFFF)], false),
            (0x6E, SETS_LEN, &SETS, true),
            (0x6E, SETS_LEN - 8, &SETS, true), // as the game sends it
            (0x6E, SETS_LEN - 9, &SETS, false),
            (0x6E, 0x17, &[], false),
            (0x6E, 0x4008, &changed(6, 0x241), false),
            (0x6E, 0x4008, &changed(4, 0xFFFF), false),
            (0x6E, 0x4008, &changed(2, 0xFFFF), false),
            (0x6E, 0x4008, &changed(0x0C, 0x2001), false),
            (0x6E, 0x4008, &changed(0x0E, 0x8000), false),
            (0x6E, 0x4008, &changed(0x12, 0xFFFF), false),
            (0x6E, 0x4008, &changed(0x14, 0x2001), false),
        ];
        for &(id, len, fields, passes) in cases {
            let mut data = vec![0; len];
            for &(at, n) in fields {
                data[at..at + 2].copy_from_slice(&n.to_le_bytes());
            }
            let coded = crate::gc_sync::bc0_compress(&data);
            let got = check(&join_data(id, &coded, coded.len()), GAME_PRIV);
            assert_eq!(got.is_ok(), passes, "{id:#x} {len:#x} {fields:X?}");
        }
    }

    #[test]
    fn framing_errors_are_malformed() {
        assert_eq!(check(&[], GAME_PUB), Err(Reject::Malformed));
        assert_eq!(
            check(&[0x3E, 6, 2, 0], GAME_PUB),
            Err(Reject::Malformed),
            "size beyond payload"
        );
        assert_eq!(
            check(&[0x6B, 0, 0, 0, 6, 0, 0, 0], GAME_PRIV),
            Err(Reject::Malformed),
            "extended size < 8"
        );
        assert_eq!(
            check(&[0x6B, 0, 0, 0, 10, 0, 0, 0, 0, 0], GAME_PRIV),
            Err(Reject::Malformed),
            "not aligned"
        );
        assert_eq!(
            check(&[0x6B, 0, 0, 0], GAME_PRIV),
            Err(Reject::Malformed),
            "truncated extended header"
        );
        let mut two = sub(0x3E, 6, 2);
        two.extend_from_slice(&[0x40]);
        assert_eq!(
            check(&two, LOBBY_PUB),
            Err(Reject::Malformed),
            "trailing partial header"
        );
    }

    #[test]
    fn batches_pass_only_if_every_subcommand_passes() {
        let mut batch = sub(0x3E, 6, 2);
        let mut symbol = sub(0x07, 0x11, 0);
        symbol[4] = 2;
        batch.extend(symbol);
        assert_eq!(check(&batch, LOBBY_PUB), Ok(()));
        batch.extend(sub(0x24, 6, 5));
        assert_eq!(check(&batch, LOBBY_PUB), Err(Reject::WrongSender(0x24)));
    }

    #[test]
    fn never_panics_on_arbitrary_input() {
        // Deterministic pseudo-random sweep (xorshift) over short payloads and both contexts.
        let mut x: u32 = 0x1234_5678;
        for _ in 0..20_000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let len = (x % 64) as usize;
            let bytes: Vec<u8> = (0..len)
                .map(|i| {
                    x = x.rotate_left(7) ^ i as u32;
                    x as u8
                })
                .collect();
            let _ = check(&bytes, GAME_PRIV);
            let _ = check(&bytes, LOBBY_PUB);
        }
    }

    #[test]
    fn players_cannot_warp_others() {
        let mut warp = sub(0x94, 2, 0);
        warp[4] = 3;
        assert_eq!(check(&warp, GAME_PUB), Err(Reject::Unknown(0x94)));
        assert_eq!(check(&warp, GAME_PRIV), Err(Reject::Unknown(0x94)));
    }

    /// The floor a 6x1F / 6x21 reports, for the admin console.
    #[test]
    fn floor_changes_are_read() {
        let mut f = sub(0x1F, 2, 2);
        f[4] = 9;
        assert_eq!(reported_floor(&f), Some(9));
        assert_eq!(reported_floor(&sub(0x21, 2, 2)), Some(0));
        assert_eq!(reported_floor(&sub(0x20, 6, 2)), None);
        assert_eq!(reported_floor(&[0x1F, 1, 0, 0]), None, "too short");
    }

    #[test]
    fn positions_from_movement() {
        let mut stop = sub(0x3E, 6, 2);
        stop[0x0C..0x10].copy_from_slice(&1.5f32.to_le_bytes());
        stop[0x14..0x18].copy_from_slice(&(-2.0f32).to_le_bytes());
        assert_eq!(reported_position(&stop), Some((1.5, -2.0)));
        let mut run = sub(0x42, 3, 2);
        run[4..8].copy_from_slice(&3.0f32.to_le_bytes());
        assert_eq!(reported_position(&run), Some((3.0, 0.0)));
        run[8..12].copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(reported_position(&run), None);
        assert_eq!(reported_position(&stop[..0x10]), None, "too short");
        assert_eq!(reported_position(&sub(0x1F, 2, 2)), None);
    }
}
