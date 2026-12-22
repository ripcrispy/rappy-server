//! GameCube game (team) messages: create (0xC1), list (0x08), select (0x10), join (0x64), add/remove player
//! (0x65/0x66), done loading (0x6F), leave (0x98), room name (0x8A), message box (0x01).
//! Layouts: newserv `CommandFormats.hh` (07/08, 10, 64, 65, 66, 6F, 8A, 98, C1) cross-checked with Rappy
//! `analysis/network-protocol/game-entry-download-quest-trade-commands.md` and Sylverant `send_dc_game_join`.

use crate::gc::DecodeError;
use crate::gc_lobby::{CharData, char_name};
use crate::header::packet;

pub const CMD_MESSAGE_BOX: u8 = 0x01;
pub const CMD_MENU: u8 = 0x07;
pub const CMD_GAME_LIST: u8 = 0x08;
pub const CMD_MENU_INFO: u8 = 0x09;
pub const CMD_MENU_SELECT: u8 = 0x10;
pub const CMD_SHIP_INFO: u8 = 0x11;
/// Lobby counter "change ship" / "change block" (C→S; body ignored, as newserv `on_A0_A1`).
pub const CMD_SHIP_SELECT: u8 = 0xA0;
pub const CMD_BLOCK_SELECT: u8 = 0xA1;
pub const CMD_TEXT_MESSAGE: u8 = 0xB0;
pub const CMD_LARGE_MESSAGE_BOX: u8 = 0xD5;
/// Header-only; sent by GC Plus when a large message box shown before the lobby is closed (newserv D6 notes).
pub const CMD_LARGE_MESSAGE_CLOSED: u8 = 0xD6;
pub const CMD_JOIN_GAME: u8 = 0x64;
pub const CMD_ADD_GAME_PLAYER: u8 = 0x65;
pub const CMD_REMOVE_GAME_PLAYER: u8 = 0x66;
pub const CMD_DONE_LOADING: u8 = 0x6F;
pub const CMD_ROOM_NAME: u8 = 0x8A;
pub const CMD_LEAVE_GAME: u8 = 0x98;
pub const CMD_CREATE_GAME: u8 = 0xC1;

/// Menu ID the server puts in 0x08 entries and expects back in 0x10 (server-chosen; newserv's value).
pub const GAME_MENU_ID: u32 = 0x4400_0044;
/// Main menu and its items (newserv `Menu.hh` `MenuID::MAIN`, `MainMenuItemID`). Ids are the server's choice; the
/// client echoes them in 0x09/0x10.
pub const MAIN_MENU_ID: u32 = 0x1100_0011;
pub const MAIN_GO_TO_LOBBY: u32 = 0x1122_2211;
pub const MAIN_INFORMATION: u32 = 0x1133_3311;
pub const MAIN_DOWNLOAD_QUESTS: u32 = 0x1144_4411;
pub const MAIN_DISCONNECT: u32 = 0x1188_8811;
pub const MAIN_CLEAR_LICENSE: u32 = 0x1199_9911;
/// "Clear license" confirmation (newserv `MenuID::CLEAR_LICENSE_CONFIRMATION`, `ClearLicenseConfirmationMenuItemID`).
pub const CLEAR_LICENSE_MENU_ID: u32 = 0x1111_1111;
pub const CLEAR_LICENSE_CANCEL: u32 = 0x0101_0101;
pub const CLEAR_LICENSE_CONFIRM: u32 = 0x0202_0202;
/// Information submenu (newserv `MenuID::INFORMATION`); its entries use item ids 0, 1, 2, … like newserv.
pub const INFO_MENU_ID: u32 = 0x2200_0022;
pub const INFO_GO_BACK: u32 = 0x22FF_FF22;
/// Longest text a 0xD5 box holds (0x1000 bytes with its NUL).
pub const LARGE_MESSAGE_MAX: usize = 0xFFF;
pub const MAX_GAME_PLAYERS: usize = 4;
/// 0x08 holds one header entry plus 64 games (`TMenuList<GameListEntry, 64, 1>`, Rappy `lobby-commands.md`).
pub const MAX_LISTED_GAMES: usize = 64;

/// Map variant counts per floor (16 floors × {layout, entities}) for Episodes I and II in multi-player mode.
/// Values from newserv `Map.cc` `counts_on` via Sylverant `lobby.c` `maps` (which credits newserv); floor 15 is kept
/// at 1 as Sylverant does. A value outside these ranges can crash the client, so only values below them are sent.
pub const VARIATION_COUNTS: [[u32; 32]; 2] = [
    [
        1, 1, 1, 5, 1, 5, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 1, 1, 1, 1, 1, 1, 1, 1,
        1, 1,
    ],
    [
        1, 1, 2, 1, 2, 1, 2, 1, 2, 1, 1, 3, 1, 3, 1, 3, 2, 2, 1, 3, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1,
        1, 1,
    ],
];

/// Section ID byte inside character data (display data → visual config → section_id; newserv
/// `PlayerVisualConfigSharedT`).
const SECTION_ID_OFFSET: usize = 0x3A0;

pub fn section_id(char_data: &CharData) -> u8 {
    char_data[SECTION_ID_OFFSET]
}

/// 0xC1 create game (GC payload 0x2C).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateGame {
    pub name: Vec<u8>,
    pub password: Vec<u8>,
    pub difficulty: u8,
    pub battle: u8,
    pub challenge: u8,
    pub episode: u8,
}

impl CreateGame {
    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        if payload.len() != 0x2C {
            return Err(DecodeError::WrongLength {
                expected: 0x2C,
                got: payload.len(),
            });
        }
        Ok(Self {
            name: c_bytes(&payload[0x08..0x18]).to_vec(),
            password: c_bytes(&payload[0x18..0x28]).to_vec(),
            difficulty: payload[0x28],
            battle: payload[0x29],
            challenge: payload[0x2A],
            episode: payload[0x2B],
        })
    }

    /// Test/simulator helper: client-side encoding (header included).
    pub fn encode(&self) -> Vec<u8> {
        let mut p = [0u8; 0x2C];
        put(&mut p[0x08..0x18], &self.name);
        put(&mut p[0x18..0x28], &self.password);
        p[0x28..0x2C].copy_from_slice(&[
            self.difficulty,
            self.battle,
            self.challenge,
            self.episode,
        ]);
        packet(CMD_CREATE_GAME, 0, &p)
    }
}

/// 0x10 menu selection: (menu_id, item_id, password). `flags` bit 0x01 = a name follows, 0x02 = a password follows
/// (name first if both; each 0x10 bytes).
pub fn decode_menu_select(flags: u8, payload: &[u8]) -> Result<(u32, u32, Vec<u8>), DecodeError> {
    let expected = 8 + 0x10 * usize::from(flags & 1) + 0x10 * usize::from((flags >> 1) & 1);
    if payload.len() != expected {
        return Err(DecodeError::WrongLength {
            expected,
            got: payload.len(),
        });
    }
    let u = |o: usize| u32::from_le_bytes(payload[o..o + 4].try_into().expect("4 bytes"));
    let password = if flags & 2 != 0 {
        c_bytes(&payload[expected - 0x10..]).to_vec()
    } else {
        Vec::new()
    };
    Ok((u(0), u(4), password))
}

pub struct GameListEntry<'a> {
    pub game_id: u32,
    pub name: &'a [u8],
    pub difficulty: u8,
    pub players: u8,
    pub episode: u8,
    pub locked: bool,
    pub battle: bool,
    pub challenge: bool,
}

/// 0x08 game list. The header entry's name becomes the ship name in the HUD. Always the full 0x720 packet
/// (Rappy decodes exactly that size; the retail client reads `flags` entries) with `flags` = game count.
pub fn game_list(ship_name: &[u8], games: &[GameListEntry<'_>]) -> Vec<u8> {
    let mut p = vec![0u8; (1 + MAX_LISTED_GAMES) * 0x1C];
    p[0..4].copy_from_slice(&GAME_MENU_ID.to_le_bytes());
    put(&mut p[0x0C..0x1C], ship_name);
    let n = games.len().min(MAX_LISTED_GAMES);
    for (i, g) in games[..n].iter().enumerate() {
        let e = &mut p[(i + 1) * 0x1C..(i + 2) * 0x1C];
        e[0..4].copy_from_slice(&GAME_MENU_ID.to_le_bytes());
        e[4..8].copy_from_slice(&g.game_id.to_le_bytes());
        e[8] = g.difficulty + 0x22;
        e[9] = g.players;
        put(&mut e[0x0A..0x1A], g.name);
        e[0x1A] = 0x3F + g.episode; // 0x40 = Episode I, 0x41 = Episode II
        // 0x40/0x80 episode, 0x02 locked, 0x10 battle, 0x20 challenge (newserv `send_game_menu_t`).
        e[0x1B] = (if g.episode == 2 { 0x80 } else { 0x40 })
            | if g.locked { 0x02 } else { 0 }
            | if g.battle { 0x10 } else { 0 }
            | if g.challenge { 0x20 } else { 0 };
    }
    packet(CMD_GAME_LIST, n as u8, &p)
}

/// 0x07 menu (ship select style): same layout as 0x08, full 0x720 like it (Rappy decodes both as one fixed-size
/// list). The header entry's name is the HUD ship name. Items carry difficulty tag 0x04 and 0x0F players, as newserv
/// sends them (`send_menu_t`).
pub fn menu(ship_name: &[u8], menu_id: u32, items: &[(u32, &[u8])]) -> Vec<u8> {
    let mut p = vec![0u8; (1 + MAX_LISTED_GAMES) * 0x1C];
    p[0..4].copy_from_slice(&menu_id.to_le_bytes());
    p[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    p[8] = 0x04;
    put(&mut p[0x0C..0x1C], ship_name);
    let n = items.len().min(MAX_LISTED_GAMES);
    for (i, &(item_id, name)) in items[..n].iter().enumerate() {
        let e = &mut p[(i + 1) * 0x1C..(i + 2) * 0x1C];
        e[0..4].copy_from_slice(&menu_id.to_le_bytes());
        e[4..8].copy_from_slice(&item_id.to_le_bytes());
        e[8] = 0x04;
        e[9] = 0x0F;
        put(&mut e[0x0A..0x1A], name);
    }
    packet(CMD_MENU, n as u8, &p)
}

/// 0x09 menu item info request: (menu id, item id).
pub fn decode_menu_info(payload: &[u8]) -> Result<(u32, u32), DecodeError> {
    if payload.len() != 8 {
        return Err(DecodeError::WrongLength {
            expected: 8,
            got: payload.len(),
        });
    }
    let u = |o: usize| u32::from_le_bytes(payload[o..o + 4].try_into().expect("4 bytes"));
    Ok((u(0), u(4)))
}

pub struct GamePlayer<'a> {
    pub client_id: u8,
    pub guild_card: u32,
    pub char_data: &'a CharData,
}

pub struct JoinGame<'a> {
    pub variations: &'a [u32; 32],
    pub players: &'a [GamePlayer<'a>],
    pub client_id: u8,
    pub leader_id: u8,
    pub difficulty: u8,
    pub section_id: u8,
    pub random_seed: u32,
    pub episode: u8,
    /// `battle_mode` at 0x104 and `challenge_mode` at 0x107 (newserv `S_JoinGameT_DC_PC`).
    pub battle: bool,
    pub challenge: bool,
    /// Holiday event at 0x105, inherited from the lobby the game was made in (newserv `S_JoinGameT::event`).
    pub event: u8,
}

/// 0x64 join game (total 0x114), `flags` = player count. Player slots are filled at their client ids.
///
/// The per-player tag/guild card/client id are written little-endian like Sylverant and newserv (both run with retail
/// clients). Rappy's binary analysis shows the client never byte-swaps that block (so it would read them big-endian),
/// which suggests the client does not use them; open question Q10.
pub fn join_game(j: &JoinGame<'_>) -> Vec<u8> {
    let mut p = [0u8; 0x110];
    for (i, v) in j.variations.iter().enumerate() {
        p[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    for pl in j.players {
        let e = &mut p[0x80 + usize::from(pl.client_id) * 0x20..][..0x20];
        e[0..4].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        e[4..8].copy_from_slice(&pl.guild_card.to_le_bytes());
        e[8..12].copy_from_slice(&[0xFF; 4]);
        e[12..16].copy_from_slice(&u32::from(pl.client_id).to_le_bytes());
        put(&mut e[16..32], char_name(pl.char_data));
    }
    p[0x100..0x108].copy_from_slice(&[
        j.client_id,
        j.leader_id,
        1,
        j.difficulty,
        u8::from(j.battle),
        j.event,
        j.section_id,
        u8::from(j.challenge),
    ]);
    p[0x108..0x10C].copy_from_slice(&j.random_seed.to_le_bytes());
    p[0x10C] = j.episode;
    packet(CMD_JOIN_GAME, j.players.len() as u8, &p)
}

/// 0x66: tell remaining game members that `client_id` left (`flags` = leaving id).
pub fn remove_game_player(client_id: u8, leader_id: u8) -> Vec<u8> {
    packet(
        CMD_REMOVE_GAME_PLAYER,
        client_id,
        &[client_id, leader_id, 1, 0],
    )
}

/// 0x8A room name (16 bytes).
pub fn room_name(name: &[u8]) -> Vec<u8> {
    let mut p = [0u8; 0x10];
    put(&mut p, name);
    packet(CMD_ROOM_NAME, 0, &p)
}

/// 0x01 message box in the lower-right corner. Full 0x20C size (Rappy decodes exactly that; CR-5).
pub fn message_box(text: &[u8]) -> Vec<u8> {
    text_packet(CMD_MESSAGE_BOX, text)
}

/// 0x11 ship info: same format as 0x01, shown in a small box in the lower-left corner (newserv `CommandFormats.hh`).
pub fn ship_info(text: &[u8]) -> Vec<u8> {
    text_packet(CMD_SHIP_INFO, text)
}

/// 0xD5 large message box (newserv `send_message_box` on GC): plain text, used before the lobby, where 0x01 is not
/// the right box. Always the full 0x1004 packet (Rappy decodes exactly that size; the retail client reads to the NUL).
pub fn large_message_box(text: &[u8]) -> Vec<u8> {
    let mut p = vec![0u8; LARGE_MESSAGE_MAX + 1];
    put(&mut p[..LARGE_MESSAGE_MAX], text);
    packet(CMD_LARGE_MESSAGE_BOX, 0, &p)
}

/// 0xB0 text message (0x01 format), a short notice that needs no confirming (newserv `send_text_message`).
pub fn text_message(text: &[u8]) -> Vec<u8> {
    text_packet(CMD_TEXT_MESSAGE, text)
}

fn text_packet(command: u8, text: &[u8]) -> Vec<u8> {
    let mut p = [0u8; 8 + 0x200];
    put(&mut p[8..8 + 0x1FF], text);
    packet(command, 0, &p)
}

fn c_bytes(field: &[u8]) -> &[u8] {
    &field[..field.iter().position(|&b| b == 0).unwrap_or(field.len())]
}

fn put(field: &mut [u8], s: &[u8]) {
    let n = s.len().min(field.len());
    field[..n].copy_from_slice(&s[..n]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_layout() {
        let m = menu(
            b"Rappy",
            MAIN_MENU_ID,
            &[
                (MAIN_GO_TO_LOBBY, b"Go to lobby"),
                (MAIN_DISCONNECT, b"Disconnect"),
            ],
        );
        assert_eq!(
            &m[..4],
            &[0x07, 2, 0x20, 0x07],
            "full size, flags = item count"
        );
        let p = &m[4..];
        assert_eq!(&p[0..8], &[0x11, 0, 0, 0x11, 0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(&p[0x0C..0x11], b"Rappy");
        let e = &p[0x1C..0x38];
        assert_eq!(&e[0..8], &[0x11, 0, 0, 0x11, 0x11, 0x22, 0x22, 0x11]);
        assert_eq!((e[8], e[9]), (0x04, 0x0F));
        assert_eq!(&e[0x0A..0x16], b"Go to lobby\0");
        assert!(p[3 * 0x1C..].iter().all(|&b| b == 0), "unused entries zero");
        assert_eq!(
            decode_menu_info(&p[0x1C..0x24]).unwrap(),
            (MAIN_MENU_ID, MAIN_GO_TO_LOBBY)
        );
        assert!(decode_menu_info(&[0; 12]).is_err());
        assert_eq!(&ship_info(b"x")[..4], &[0x11, 0, 0x0C, 0x02]);
        let big = large_message_box(&[b'a'; 0x2000]);
        assert_eq!(&big[..4], &[0xD5, 0, 0x04, 0x10], "full 0x1004");
        assert_eq!(big[4 + LARGE_MESSAGE_MAX], 0, "always NUL-terminated");
    }

    #[test]
    fn create_game_round_trip() {
        let c = CreateGame {
            name: b"\tEhunt".to_vec(),
            password: b"pw".to_vec(),
            difficulty: 3,
            battle: 0,
            challenge: 0,
            episode: 2,
        };
        let wire = c.encode();
        assert_eq!(&wire[..4], &[0xC1, 0, 0x30, 0]);
        assert_eq!(CreateGame::decode(&wire[4..]).unwrap(), c);
        assert!(CreateGame::decode(&wire[4..0x20]).is_err());
    }

    #[test]
    fn menu_select_variants() {
        let mut p = GAME_MENU_ID.to_le_bytes().to_vec();
        p.extend_from_slice(&7u32.to_le_bytes());
        assert_eq!(
            decode_menu_select(0, &p).unwrap(),
            (GAME_MENU_ID, 7, vec![])
        );
        assert!(
            decode_menu_select(2, &p).is_err(),
            "password flag without password"
        );
        p.extend_from_slice(b"secret\0\0\0\0\0\0\0\0\0\0");
        assert_eq!(decode_menu_select(2, &p).unwrap().2, b"secret");
        let mut both = p[..8].to_vec();
        both.extend_from_slice(&[b'n'; 0x10]);
        both.extend_from_slice(b"pw\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
        assert_eq!(decode_menu_select(3, &both).unwrap().2, b"pw");
    }

    #[test]
    fn game_list_layout() {
        let g = GameListEntry {
            game_id: 9,
            name: b"hunt",
            difficulty: 3,
            players: 2,
            episode: 2,
            locked: true,
            battle: true,
            challenge: false,
        };
        let p = game_list(b"Rappy", &[g]);
        assert_eq!(p.len(), 0x720);
        assert_eq!(&p[..4], &[0x08, 1, 0x20, 0x07]);
        assert_eq!(&p[4 + 0x0C..4 + 0x11], b"Rappy");
        let e = &p[4 + 0x1C..4 + 0x38];
        assert_eq!(&e[..10], &[0x44, 0, 0, 0x44, 9, 0, 0, 0, 0x25, 2]);
        assert_eq!(&e[0x0A..0x0E], b"hunt");
        assert_eq!((e[0x1A], e[0x1B]), (0x41, 0x92));
    }

    #[test]
    fn join_game_layout() {
        let mut cd: CharData = [0; 0x41C];
        cd[0x370..0x373].copy_from_slice(b"BOB");
        let vars = [0u32; 32];
        let players = [GamePlayer {
            client_id: 1,
            guild_card: 5,
            char_data: &cd,
        }];
        let p = join_game(&JoinGame {
            variations: &vars,
            players: &players,
            client_id: 1,
            leader_id: 0,
            difficulty: 2,
            section_id: 7,
            random_seed: 0xAABB_CCDD,
            episode: 1,
            battle: true,
            challenge: false,
            event: 4,
        });
        assert_eq!(&p[..4], &[0x64, 1, 0x14, 0x01]);
        let slot1 = &p[4 + 0xA0..4 + 0xC0];
        assert_eq!(
            &slot1[..16],
            &[0, 0, 1, 0, 5, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 1, 0, 0, 0]
        );
        assert_eq!(&slot1[16..19], b"BOB");
        assert!(
            p[4 + 0x80..4 + 0xA0].iter().all(|&b| b == 0),
            "slot 0 empty"
        );
        assert_eq!(
            &p[4 + 0x100..4 + 0x110],
            &[1, 0, 1, 2, 1, 4, 7, 0, 0xDD, 0xCC, 0xBB, 0xAA, 1, 0, 0, 0]
        );
    }

    #[test]
    fn small_messages() {
        assert_eq!(remove_game_player(2, 0), vec![0x66, 2, 8, 0, 2, 0, 1, 0]);
        let n = room_name(b"hunt");
        assert_eq!(&n[..8], &[0x8A, 0, 0x14, 0, b'h', b'u', b'n', b't']);
        let m = message_box(&[b'x'; 0x300]);
        assert_eq!((m.len(), m[0x20B]), (0x20C, 0));
    }

    #[test]
    fn variation_counts_are_sane() {
        for row in VARIATION_COUNTS {
            assert!(row.iter().all(|&c| (1..=5).contains(&c)));
        }
    }
}
