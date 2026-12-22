//! GameCube lobby messages: player data (0x61), lobby list (0x83), join/add (0x67/0x68), leave (0x69),
//! lobby change (0x84). Layouts: Rappy `analysis/network-protocol/{lobby-commands,join-lobby-character-data-commands}.md`
//! (client-verified) cross-checked with newserv `CommandFormats.hh` and Sylverant `send_dc_lobby_join`.

use crate::gc::DecodeError;
use crate::header::packet;

pub const CMD_CHAT: u8 = 0x06;
pub const CMD_PLAYER_DATA: u8 = 0x61;
pub const CMD_JOIN_LOBBY: u8 = 0x67;
pub const CMD_ADD_PLAYER: u8 = 0x68;
pub const CMD_REMOVE_PLAYER: u8 = 0x69;
pub const CMD_LOBBY_LIST: u8 = 0x83;
pub const CMD_LOBBY_CHANGE: u8 = 0x84;
/// S→C arrow colours of everyone in the lobby; C→S 0x89 (header-only, `flags` = colour) sets one's own.
pub const CMD_ARROWS: u8 = 0x88;
pub const CMD_SET_ARROW: u8 = 0x89;
/// Arrow colour kept for moderators; the game's own menu only offers 0-4.
pub const ARROW_ORANGE: u32 = 7;
/// Subcommands 6x22/6x23 (set player visible): the joiner is ready, so arrows sent now are not ignored (newserv).
pub const SUB_SET_VISIBLE: [u8; 2] = [0x22, 0x23];

/// Menu ID the server puts in 0x83 entries and expects back in 0x84 (server-chosen; newserv's value).
pub const LOBBY_MENU_ID: u32 = 0x3300_0033;
/// Lobbies the GC client expects in 0x83 (newserv: 15 on all versions but DCv1/Ep3).
pub const LOBBY_COUNT: usize = 15;
pub const MAX_LOBBY_PLAYERS: usize = 12;
/// `TPlyCharData`: inventory (0x34C) + display data (0xD0); relayed between GC clients unchanged.
pub const CHAR_DATA_LEN: usize = 0x41C;
/// Character name inside `CHAR_DATA_LEN` (display data visual config, newserv `PlayerVisualConfigV123T`).
const NAME_OFFSET: usize = 0x370;
const ENTRY_LEN: usize = 0x20 + CHAR_DATA_LEN;
const JOIN_PAYLOAD: usize = 0x0C + MAX_LOBBY_PLAYERS * ENTRY_LEN;
/// 0x61 V3 payload: char data, records, choice search, info board, blocked senders, auto-reply flag (0x678),
/// then an optional auto-reply message of up to 0x200 bytes (newserv `C_CharacterData_V3_61_98`).
const PLAYER_DATA_MIN: usize = 0x678;
const PLAYER_DATA_MAX: usize = PLAYER_DATA_MIN + 0x200;

pub type CharData = [u8; CHAR_DATA_LEN];

/// Character bytes from a GC 0x61/0x98, sanitised by `gc_char::sanitize`. Everything after the character data is not
/// used yet. Both commands come through here, so every character that reaches other clients' join packets is checked.
pub fn decode_player_data(payload: &[u8]) -> Result<Box<CharData>, DecodeError> {
    if !(PLAYER_DATA_MIN..=PLAYER_DATA_MAX).contains(&payload.len()) {
        return Err(DecodeError::WrongLength {
            expected: PLAYER_DATA_MIN,
            got: payload.len(),
        });
    }
    let mut c: Box<CharData> =
        Box::new(payload[..CHAR_DATA_LEN].try_into().expect("checked length"));
    crate::gc_char::sanitize(&mut c).map_err(DecodeError::InvalidCharacter)?;
    Ok(c)
}

/// 0x84 lobby change: (menu_id, item_id).
pub fn decode_lobby_change(payload: &[u8]) -> Result<(u32, u32), DecodeError> {
    if payload.len() != 8 {
        return Err(DecodeError::WrongLength {
            expected: 8,
            got: payload.len(),
        });
    }
    let u = |o: usize| u32::from_le_bytes(payload[o..o + 4].try_into().expect("4 bytes"));
    Ok((u(0), u(4)))
}

/// 0x83 with item IDs 1..=15. 16 entry slots are sent (the client array size; Rappy's decoder requires the full
/// 0xC4 packet) with `flags` = 15 valid entries.
/// 0x88: (guild card, colour) per lobby member; full 16-entry size as the client decodes it (Rappy `lobby.rs`
/// `ArrowColorList`), `flags` = count. Entry: player tag, guild card, colour (newserv `S_ArrowUpdateEntry_88`).
pub fn arrows(entries: &[(u32, u32)]) -> Vec<u8> {
    let n = entries.len().min(16);
    let mut p = [0u8; 16 * 0x0C];
    for (&(gc, color), e) in entries[..n].iter().zip(p.chunks_mut(0x0C)) {
        e[0..4].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        e[4..8].copy_from_slice(&gc.to_le_bytes());
        e[8..12].copy_from_slice(&color.to_le_bytes());
    }
    packet(CMD_ARROWS, n as u8, &p)
}

pub fn lobby_list(player_counts: &[u32; LOBBY_COUNT]) -> Vec<u8> {
    let mut payload = [0u8; 16 * 0x0C];
    for (i, count) in player_counts.iter().enumerate() {
        let e = &mut payload[i * 0x0C..(i + 1) * 0x0C];
        e[0..4].copy_from_slice(&LOBBY_MENU_ID.to_le_bytes());
        e[4..8].copy_from_slice(&(i as u32 + 1).to_le_bytes());
        e[8..12].copy_from_slice(&count.to_le_bytes());
    }
    packet(CMD_LOBBY_LIST, LOBBY_COUNT as u8, &payload)
}

pub struct LobbyPlayer<'a> {
    pub client_id: u8,
    pub guild_card: u32,
    pub char_data: &'a CharData,
    /// Shown instead of the one in `char_data` (`gc_char::shown_name_color`).
    pub name_color: u32,
}

/// 0x67 (to the joiner, all players) or 0x68 (to others, the joiner only).
///
/// Always the full 0x32E0 packet with `flags` = player count. Sylverant and newserv send only the used entries; the
/// retail client copies the fixed size either way, and Rappy's decoder requires it (change request CR-5).
pub fn join_lobby(
    command: u8,
    receiver_id: u8,
    leader_id: u8,
    lobby_index: u8,
    block: u8,
    event: u8,
    players: &[LobbyPlayer<'_>],
) -> Vec<u8> {
    assert!(players.len() <= MAX_LOBBY_PLAYERS);
    let mut p = vec![0u8; JOIN_PAYLOAD];
    p[0] = receiver_id;
    p[1] = leader_id;
    p[2] = 1; // disable_udp: game data goes over TCP
    p[3] = lobby_index;
    p[4] = block;
    p[6] = event; // newserv `LobbyFlags::event` (byte 5 only matters on DC v1)
    for (i, pl) in players.iter().enumerate() {
        let e = &mut p[0x0C + i * ENTRY_LEN..0x0C + (i + 1) * ENTRY_LEN];
        e[0..4].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        e[4..8].copy_from_slice(&pl.guild_card.to_le_bytes());
        e[8..12].copy_from_slice(&[0xFF; 4]); // IP unused with UDP disabled (Sylverant sends all-ones)
        e[12..16].copy_from_slice(&u32::from(pl.client_id).to_le_bytes());
        e[16..32].copy_from_slice(&pl.char_data[NAME_OFFSET..NAME_OFFSET + 16]);
        e[32..].copy_from_slice(pl.char_data);
        let color = 32 + crate::gc_char::NAME_COLOR;
        e[color..color + 4].copy_from_slice(&pl.name_color.to_le_bytes());
    }
    packet(command, players.len() as u8, &p)
}

/// Lobby holiday events by number (newserv `lobby_event_to_name`; 2 is a second "none").
pub const EVENT_NAMES: [&str; 15] = [
    "none", "xmas", "none", "val", "easter", "hallo", "sonic", "newyear", "summer", "white",
    "wedding", "fall", "s-spring", "s-summer", "spring",
];

/// An event by newserv's name or number (`$event`, the config); None if unknown.
pub fn event_for_name(name: &str) -> Option<u8> {
    EVENT_NAMES
        .iter()
        .position(|&n| n == name)
        .or_else(|| {
            name.parse::<usize>()
                .ok()
                .filter(|&n| n < EVENT_NAMES.len())
        })
        .map(|n| n as u8)
}

pub const CMD_CHANGE_EVENT: u8 = 0xDA;

/// 0xDA: the lobby's holiday event changed (`flags` = event; newserv `send_change_event`).
pub fn change_event(event: u8) -> Vec<u8> {
    crate::gc::header_only(CMD_CHANGE_EVENT, event).to_vec()
}

/// 0x69: tell remaining players that `client_id` left (`flags` = leaving id).
pub fn remove_player(client_id: u8, leader_id: u8) -> Vec<u8> {
    packet(CMD_REMOVE_PLAYER, client_id, &[client_id, leader_id, 1, 0])
}

/// 0x06 text field: 0x200 bytes on the receiving side (`TMessageBox`), NUL included.
const CHAT_TEXT_LEN: usize = 0x200;

/// Message bytes of a client 0x06 (`{tag, guild card (unused), text}`), up to the first NUL.
/// Returned as sent, language marker (`\tE` / `\tJ`) included. Empty messages yield an empty slice.
pub fn decode_chat(payload: &[u8]) -> Result<&[u8], DecodeError> {
    if !(8..=8 + CHAT_TEXT_LEN).contains(&payload.len()) {
        return Err(DecodeError::WrongLength {
            expected: 8 + CHAT_TEXT_LEN,
            got: payload.len(),
        });
    }
    let text = &payload[8..];
    Ok(&text[..text.iter().position(|&b| b == 0).unwrap_or(text.len())])
}

/// Character name bytes (up to the first NUL) from character data.
pub fn char_name(char_data: &CharData) -> &[u8] {
    let name = &char_data[NAME_OFFSET..NAME_OFFSET + 16];
    &name[..name.iter().position(|&b| b == 0).unwrap_or(16)]
}

/// 0x06 to lobby members: `name TAB message`, tagged with the sender's guild card (the client looks the sender up
/// in its lobby list by it). Truncated to fit the 0x200-byte field with its NUL.
///
/// Always the full 0x20C packet: Sylverant/newserv send only the used length, the retail client copies 0x20C either
/// way, and Rappy's decoder requires the full size (same situation as CR-5).
pub fn chat(from_guild_card: u32, name: &[u8], message: &[u8]) -> Vec<u8> {
    let mut p = [0u8; 8 + CHAT_TEXT_LEN];
    p[0..4].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    p[4..8].copy_from_slice(&from_guild_card.to_le_bytes());
    let text = name
        .iter()
        .chain(b"\t")
        .chain(message)
        .copied()
        .take(CHAT_TEXT_LEN - 1);
    for (dst, b) in p[8..].iter_mut().zip(text) {
        *dst = b;
    }
    packet(CMD_CHAT, 0, &p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_layout() {
        let a = arrows(&[(1, 4), (7, 0x0C)]);
        assert_eq!(&a[..4], &[0x88, 2, 0xC4, 0]);
        assert_eq!(&a[4..16], &[0, 0, 1, 0, 1, 0, 0, 0, 4, 0, 0, 0]);
        assert_eq!(&a[16 + 4..16 + 12], &[7, 0, 0, 0, 0x0C, 0, 0, 0]);
        assert!(a[4 + 24..].iter().all(|&b| b == 0));
    }

    #[test]
    fn player_data_bounds() {
        assert!(decode_player_data(&[0; PLAYER_DATA_MIN - 4]).is_err());
        assert!(decode_player_data(&[0; PLAYER_DATA_MAX + 4]).is_err());
        let mut p = vec![0u8; PLAYER_DATA_MIN + 8];
        p[NAME_OFFSET..NAME_OFFSET + 5].copy_from_slice(b"RAPPY");
        assert_eq!(
            &decode_player_data(&p).unwrap()[NAME_OFFSET..NAME_OFFSET + 5],
            b"RAPPY"
        );
    }

    #[test]
    fn lobby_list_layout() {
        let mut counts = [0u32; LOBBY_COUNT];
        counts[0] = 2;
        let p = lobby_list(&counts);
        assert_eq!(&p[..4], &[0x83, 15, 0xC4, 0]);
        assert_eq!(&p[4..16], &[0x33, 0, 0, 0x33, 1, 0, 0, 0, 2, 0, 0, 0]);
        assert_eq!(
            &p[4 + 14 * 12..4 + 14 * 12 + 8],
            &[0x33, 0, 0, 0x33, 15, 0, 0, 0]
        );
        assert!(p[4 + 15 * 12..].iter().all(|&b| b == 0), "16th slot unused");
    }

    #[test]
    fn join_lobby_layout() {
        let mut cd: CharData = [0; CHAR_DATA_LEN];
        cd[NAME_OFFSET..NAME_OFFSET + 4].copy_from_slice(b"ALIS");
        cd[0] = 0xAA;
        let p = join_lobby(
            CMD_JOIN_LOBBY,
            3,
            0,
            4,
            1,
            5,
            &[LobbyPlayer {
                client_id: 3,
                guild_card: 42,
                char_data: &cd,
                name_color: 0xFFFF_8000,
            }],
        );
        assert_eq!(p.len(), 0x32E0);
        assert_eq!(&p[..4], &[0x67, 1, 0xE0, 0x32]);
        assert_eq!(&p[4..11], &[3, 0, 1, 4, 1, 0, 5], "event in byte 6");
        let e = &p[0x10..0x10 + ENTRY_LEN];
        assert_eq!(
            &e[..16],
            &[0, 0, 1, 0, 42, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 3, 0, 0, 0]
        );
        assert_eq!(&e[16..20], b"ALIS");
        assert_eq!(e[32], 0xAA);
        assert_eq!(e[32 + 0x388..32 + 0x38C], [0, 0x80, 0xFF, 0xFF]);
        assert_eq!(remove_player(5, 2), vec![0x69, 5, 8, 0, 5, 2, 1, 0]);
    }

    #[test]
    fn chat_round_trip_and_truncation() {
        let mut payload = vec![0u8; 8];
        payload.extend_from_slice(b"\tEhello\0junk");
        assert_eq!(decode_chat(&payload).unwrap(), b"\tEhello");
        assert_eq!(decode_chat(&payload[..8]).unwrap(), b"");
        assert!(decode_chat(&payload[..7]).is_err());
        assert!(decode_chat(&[0; 8 + CHAT_TEXT_LEN + 4]).is_err());

        let p = chat(42, b"ALIS", b"\tEhello");
        assert_eq!(p.len(), 0x20C);
        assert_eq!(&p[..12], &[0x06, 0, 0x0C, 0x02, 0, 0, 1, 0, 42, 0, 0, 0]);
        assert_eq!(&p[12..24], b"ALIS\t\tEhello");
        assert_eq!(p[24], 0);

        let long = chat(1, b"N", &[b'x'; 600]);
        assert_eq!(long.len(), 0x20C);
        assert_eq!(long[0x20B], 0, "field keeps its terminating NUL");
    }

    #[test]
    fn lobby_change_decode() {
        let mut p = [0u8; 8];
        p[..4].copy_from_slice(&LOBBY_MENU_ID.to_le_bytes());
        p[4] = 7;
        assert_eq!(decode_lobby_change(&p).unwrap(), (LOBBY_MENU_ID, 7));
        assert!(decode_lobby_change(&p[..4]).is_err());
    }

    #[test]
    fn events_by_name_or_number() {
        assert_eq!(event_for_name("xmas"), Some(1));
        assert_eq!(event_for_name("spring"), Some(14));
        assert_eq!(event_for_name("none"), Some(0), "the first none");
        assert_eq!(event_for_name("9"), Some(9));
        assert_eq!(
            (event_for_name("15"), event_for_name("party")),
            (None, None)
        );
        assert_eq!(change_event(5), [0xDA, 5, 4, 0]);
    }
}
