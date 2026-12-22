//! Guild card server functions on GC: search (0x40 → 0x41) and simple mail (0x81). The cards themselves are kept
//! on the memory card and exchanged with game subcommand 6x06, so the server only relays those.
//! Layouts: newserv `CommandFormats.hh` 40/41/81 (`C_GuildCardSearch_40`, `S_GuildCardSearchResult_DC_V3_41`,
//! `SC_SimpleMail_DC_V3_81`) and `C_CharacterData_V3_61_98` (blocked senders).

use crate::gc::DecodeError;
use crate::header::{Header, packet};
use std::net::SocketAddrV4;

pub const CMD_CARD_SEARCH: u8 = 0x40;
pub const CMD_CARD_SEARCH_RESULT: u8 = 0x41;
pub const CMD_SIMPLE_MAIL: u8 = 0x81;
/// C→S text: set the auto-reply (newserv `on_C7`); C→S header-only 0xC8 turns it off (`on_C8`).
pub const CMD_SET_AUTO_REPLY: u8 = 0xC7;
pub const CMD_CLEAR_AUTO_REPLY: u8 = 0xC8;
/// C→S header-only: request the room's info boards; S→C: the boards (newserv `send_info_board_t`).
pub const CMD_INFO_BOARD: u8 = 0xD8;
/// C→S text: write one's own info board (`on_D9`).
pub const CMD_WRITE_INFO_BOARD: u8 = 0xD9;
/// Choice search (newserv `CommandFormats.hh` C0/C2/C3/C4): options, own settings, search, results.
pub const CMD_CHOICE_OPTIONS: u8 = 0xC0;
pub const CMD_SET_CHOICE: u8 = 0xC2;
pub const CMD_CHOICE_SEARCH: u8 = 0xC3;
pub const CMD_CHOICE_RESULTS: u8 = 0xC4;
/// C→S: the whole blocked-senders list (30 guild cards), replacing the one from 0x61 (`C_SetBlockedSenders_V3_C6`).
pub const CMD_SET_BLOCKED: u8 = 0xC6;

/// Five (category id, choice id) pairs (newserv `ProtoChoiceSearchConfig`).
pub type ChoiceConfig = [(u16, u16); 5];
/// 0x61/0x98: u32 choice_search_disabled at 0x538, config at 0x53C.
const CHOICE_DISABLED_AT: usize = 0x538;
const CHOICE_CONFIG_AT: usize = 0x53C;
/// Client limits (Rappy `misc.rs`): 0xC0 holds 56 options of 0x20, 0xC4 32 results of 0xD4.
pub const CHOICE_OPTIONS_MAX: usize = 56;
pub const CHOICE_RESULTS_MAX: usize = 32;
const CHOICE_RESULT_LEN: usize = 0xD4;

const PLAYER_TAG: u32 = 0x0001_0000;
const SEARCH_LEN: usize = 0x0C;
const SEARCH_RESULT_LEN: usize = 0xC0;
pub const MAIL_LEN: usize = 0x21C;
const MAIL_TEXT_AT: usize = 0x1C;
const MAIL_TEXT_MAX: usize = 0x1FF;
/// 0x61/0x98 payload: 30 guild card numbers the player does not want mail or searches from.
const BLOCKED_AT: usize = 0x5FC;
const BLOCKED_COUNT: usize = 0x1E;
/// 0x61/0x98: u32 auto_reply_enabled, then the auto-reply text to the end of the packet; newserv reads at most 0xAC.
const AUTO_REPLY_FLAG_AT: usize = 0x674;
const AUTO_REPLY_AT: usize = 0x678;
const AUTO_REPLY_MAX: usize = 0xAC;
/// 0x61/0x98: info board text, 0xAC bytes (newserv `C_CharacterData_V3_61_98`).
const INFO_BOARD_AT: usize = 0x550;
pub const INFO_BOARD_LEN: usize = 0xAC;
/// The client's 0xD8 handler takes 12 entries of name 0x10 + message 0xAC (Rappy `lobby.rs` `InfoBoard`).
const INFO_BOARD_ENTRIES: usize = 12;
const INFO_BOARD_ENTRY: usize = 0x10 + INFO_BOARD_LEN;
/// 0xC7/0xD9 text is at most 0x200 bytes (`TPlyText<512>`).
const TEXT_MAX: usize = 0x200;

/// 0x40: (searcher's guild card, target guild card).
pub fn decode_card_search(payload: &[u8]) -> Result<(u32, u32), DecodeError> {
    if payload.len() != SEARCH_LEN {
        return Err(DecodeError::WrongLength {
            expected: SEARCH_LEN,
            got: payload.len(),
        });
    }
    Ok((u32_at(payload, 4), u32_at(payload, 8)))
}

pub struct SearchResult<'a> {
    pub searcher: u32,
    pub result: u32,
    /// Where "Meet" reconnects (this server, as the searcher reached it).
    pub reconnect: SocketAddrV4,
    /// `GAME-OR-LOBBY,,BLOCK01,SHIP` (newserv `send_card_search_result_t`).
    pub location: &'a [u8],
    /// (menu id, item id) the client sends back in its 0x9E after "Meet"; None if the player is in a game.
    pub lobby_ref: Option<(u32, u32)>,
    pub name: &'a [u8],
}

/// 0x41 (total 0xC4).
pub fn card_search_result(r: &SearchResult<'_>) -> Vec<u8> {
    let mut p = [0u8; SEARCH_RESULT_LEN];
    p[0..4].copy_from_slice(&PLAYER_TAG.to_le_bytes());
    p[4..8].copy_from_slice(&r.searcher.to_le_bytes());
    p[8..12].copy_from_slice(&r.result.to_le_bytes());
    // Embedded 0x19 (the client ignores its header): address big-endian, port little-endian.
    let h = Header {
        command: 0x19,
        flags: 0,
        size: 0x0C,
    };
    p[0x0C..0x10].copy_from_slice(&h.encode());
    p[0x10..0x14].copy_from_slice(&r.reconnect.ip().octets());
    p[0x14..0x16].copy_from_slice(&r.reconnect.port().to_le_bytes());
    put(&mut p[0x18..0x5B], r.location);
    let ext = &mut p[0x5C..];
    if let Some((menu, item)) = r.lobby_ref {
        ext[0..4].copy_from_slice(&menu.to_le_bytes());
        ext[4..8].copy_from_slice(&item.to_le_bytes());
    }
    put(&mut ext[0x44..0x53], r.name);
    packet(CMD_CARD_SEARCH_RESULT, 0, &p)
}

/// 0x81 from a client: (target guild card, text up to its first NUL). The sender fields are not trusted and the
/// bytes after the text (uninitialised client memory, newserv notes) are dropped.
pub fn decode_simple_mail(payload: &[u8]) -> Result<(u32, &[u8]), DecodeError> {
    if payload.len() != MAIL_LEN {
        return Err(DecodeError::WrongLength {
            expected: MAIL_LEN,
            got: payload.len(),
        });
    }
    let text = &payload[MAIL_TEXT_AT..MAIL_TEXT_AT + MAIL_TEXT_MAX];
    let end = text.iter().position(|&b| b == 0).unwrap_or(text.len());
    Ok((u32_at(payload, 0x18), &text[..end]))
}

/// 0x81 to the recipient, built by the server (total 0x220).
pub fn simple_mail(from: u32, from_name: &[u8], to: u32, text: &[u8]) -> Vec<u8> {
    let mut p = [0u8; MAIL_LEN];
    p[0..4].copy_from_slice(&PLAYER_TAG.to_le_bytes());
    p[4..8].copy_from_slice(&from.to_le_bytes());
    put(&mut p[8..0x17], from_name);
    p[0x18..0x1C].copy_from_slice(&to.to_le_bytes());
    put(&mut p[MAIL_TEXT_AT..MAIL_TEXT_AT + MAIL_TEXT_MAX], text);
    packet(CMD_SIMPLE_MAIL, 0, &p)
}

/// Online challenge stages cleared, as bit sets (bit n = stage n+1): Episode I (9 stages) and Episode II (5). A
/// stage counts as cleared when its encrypted best time is non-zero (newserv `ChallengeTimeT::has_value`); the
/// times sit in the records entry at 0x41C: Ep I at 0x424, Ep II at 0x448, u32 each (newserv
/// `PlayerRecordsChallengeV3T`). The caller has checked the length with `decode_player_data`.
pub fn challenge_cleared(payload: &[u8]) -> (u16, u8) {
    let set = |at: usize, n: usize| -> u16 {
        (0..n)
            .filter(|i| payload[at + i * 4..at + i * 4 + 4] != [0; 4])
            .fold(0, |bits, i| bits | 1 << i)
    };
    (set(0x424, 9), set(0x448, 5) as u8)
}

/// Non-zero blocked senders from a 0x61/0x98 payload (the caller has checked its length with `decode_player_data`).
pub fn blocked_senders(payload: &[u8]) -> Vec<u32> {
    (0..BLOCKED_COUNT)
        .map(|i| u32_at(payload, BLOCKED_AT + 4 * i))
        .filter(|&g| g != 0)
        .collect()
}

/// The auto-reply text of a 0x61/0x98 payload (up to its first NUL, at most 0xAC bytes), if enabled and not empty.
pub fn auto_reply(payload: &[u8]) -> Option<&[u8]> {
    if payload.len() < AUTO_REPLY_AT || u32_at(payload, AUTO_REPLY_FLAG_AT) == 0 {
        return None;
    }
    let text = &payload[AUTO_REPLY_AT..payload.len().min(AUTO_REPLY_AT + AUTO_REPLY_MAX)];
    let text = &text[..text.iter().position(|&b| b == 0).unwrap_or(text.len())];
    (!text.is_empty()).then_some(text)
}

/// The info board text of a 0x61/0x98 payload, up to its first NUL.
pub fn info_board_text(payload: &[u8]) -> &[u8] {
    let t = &payload[INFO_BOARD_AT..INFO_BOARD_AT + INFO_BOARD_LEN];
    &t[..t.iter().position(|&b| b == 0).unwrap_or(t.len())]
}

/// 0xC7/0xD9 text: up to the first NUL, cut to `max` bytes; longer than 0x200 is malformed.
pub fn decode_text(payload: &[u8], max: usize) -> Result<&[u8], DecodeError> {
    if payload.len() > TEXT_MAX {
        return Err(DecodeError::WrongLength {
            expected: TEXT_MAX,
            got: payload.len(),
        });
    }
    let t = &payload[..payload
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(payload.len())];
    Ok(&t[..t.len().min(max)])
}

/// Longest auto-reply kept from 0xC7 (as read from 0x61).
pub const AUTO_REPLY_KEEP: usize = AUTO_REPLY_MAX;

/// 0xD8 to the requester: one (name, message) per room member, full 12-entry size, `flags` = count.
pub fn info_board(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let n = entries.len().min(INFO_BOARD_ENTRIES);
    let mut p = vec![0u8; INFO_BOARD_ENTRIES * INFO_BOARD_ENTRY];
    for (&(name, message), e) in entries[..n].iter().zip(p.chunks_mut(INFO_BOARD_ENTRY)) {
        put(&mut e[..0x0F], name);
        put(&mut e[0x10..0x10 + INFO_BOARD_LEN - 1], message);
    }
    packet(CMD_INFO_BOARD, n as u8, &p)
}

fn choice_config(b: &[u8]) -> ChoiceConfig {
    let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
    std::array::from_fn(|i| (u16_at(4 * i), u16_at(4 * i + 2)))
}

/// Choice-search settings of a 0x61/0x98 payload; None if the player disabled choice search.
pub fn choice_settings(payload: &[u8]) -> Option<ChoiceConfig> {
    (u32_at(payload, CHOICE_DISABLED_AT) == 0)
        .then(|| choice_config(&payload[CHOICE_CONFIG_AT..CHOICE_CONFIG_AT + 0x14]))
}

/// 0xC2/0xC3: (disabled, settings). For 0xC3 the flag is unused.
pub fn decode_choice(payload: &[u8]) -> Result<(bool, ChoiceConfig), DecodeError> {
    if payload.len() != 0x18 {
        return Err(DecodeError::WrongLength {
            expected: 0x18,
            got: payload.len(),
        });
    }
    Ok((u32_at(payload, 0) != 0, choice_config(&payload[4..])))
}

/// 0xC6: the new blocked list (non-zero entries).
pub fn decode_blocked(payload: &[u8]) -> Result<Vec<u32>, DecodeError> {
    if payload.len() != 4 * BLOCKED_COUNT {
        return Err(DecodeError::WrongLength {
            expected: 4 * BLOCKED_COUNT,
            got: payload.len(),
        });
    }
    Ok((0..BLOCKED_COUNT)
        .map(|i| u32_at(payload, 4 * i))
        .filter(|&g| g != 0)
        .collect())
}

/// 0xC0: (parent id, choice id, text) per option, categories first with parent 0; full 56-option size.
pub fn choice_options(options: &[(u16, u16, &[u8])]) -> Vec<u8> {
    let n = options.len().min(CHOICE_OPTIONS_MAX);
    let mut p = vec![0u8; CHOICE_OPTIONS_MAX * 0x20];
    for (&(parent, id, text), e) in options[..n].iter().zip(p.chunks_mut(0x20)) {
        e[0..2].copy_from_slice(&parent.to_le_bytes());
        e[2..4].copy_from_slice(&id.to_le_bytes());
        put(&mut e[4..0x1F], text);
    }
    packet(CMD_CHOICE_OPTIONS, n as u8, &p)
}

pub struct ChoiceResult<'a> {
    pub guild_card: u32,
    pub name: &'a [u8],
    /// e.g. "HUmar Lv12\nViridia\n".
    pub info: &'a [u8],
    /// `ROOM,,BLOCK01,SHIP`, as in 0x41.
    pub location: &'a [u8],
    pub reconnect: SocketAddrV4,
    pub lobby_ref: Option<(u32, u32)>,
}

/// 0xC4: full 32-result size, `flags` = count. With no results the first entry stays blank (newserv works around a
/// client bug the same way).
pub fn choice_results(results: &[ChoiceResult<'_>]) -> Vec<u8> {
    let n = results.len().min(CHOICE_RESULTS_MAX);
    let mut p = vec![0u8; CHOICE_RESULTS_MAX * CHOICE_RESULT_LEN];
    for (r, e) in results[..n].iter().zip(p.chunks_mut(CHOICE_RESULT_LEN)) {
        e[0..4].copy_from_slice(&r.guild_card.to_le_bytes());
        put(&mut e[4..0x13], r.name);
        put(&mut e[0x14..0x33], r.info);
        put(&mut e[0x34..0x63], r.location);
        let h = Header {
            command: 0x19,
            flags: 0,
            size: 0x0C,
        };
        e[0x64..0x68].copy_from_slice(&h.encode());
        e[0x68..0x6C].copy_from_slice(&r.reconnect.ip().octets());
        e[0x6C..0x6E].copy_from_slice(&r.reconnect.port().to_le_bytes());
        if let Some((menu, item)) = r.lobby_ref {
            e[0x70..0x74].copy_from_slice(&menu.to_le_bytes());
            e[0x74..0x78].copy_from_slice(&item.to_le_bytes());
        }
        put(&mut e[0x70 + 0x44..0x70 + 0x53], r.name);
    }
    packet(CMD_CHOICE_RESULTS, n as u8, &p)
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"))
}

fn put(field: &mut [u8], s: &[u8]) {
    let n = s.len().min(field.len());
    field[..n].copy_from_slice(&s[..n]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_round_trip_and_result_layout() {
        let mut q = PLAYER_TAG.to_le_bytes().to_vec();
        q.extend_from_slice(&7u32.to_le_bytes());
        q.extend_from_slice(&9u32.to_le_bytes());
        assert_eq!(decode_card_search(&q).unwrap(), (7, 9));
        assert!(decode_card_search(&q[..8]).is_err());

        let r = card_search_result(&SearchResult {
            searcher: 7,
            result: 9,
            reconnect: "192.0.2.1:9100".parse().unwrap(),
            location: b"BLOCK01-03,,BLOCK01,Rappy",
            lobby_ref: Some((0x3300_0033, 3)),
            name: b"BOB",
        });
        assert_eq!(&r[..4], &[0x41, 0, 0xC4, 0]);
        let p = &r[4..];
        assert_eq!(&p[8..12], &9u32.to_le_bytes());
        assert_eq!(
            &p[0x0C..0x16],
            &[0x19, 0, 0x0C, 0, 192, 0, 2, 1, 0x8C, 0x23]
        );
        assert!(p[0x18..].starts_with(b"BLOCK01-03,,BLOCK01,Rappy\0"));
        assert_eq!(&p[0x5C..0x64], &[0x33, 0, 0, 0x33, 3, 0, 0, 0]);
        assert_eq!(&p[0xA0..0xA4], b"BOB\0");
    }

    #[test]
    fn mail_is_rebuilt_without_client_garbage() {
        let mut m = vec![0xAAu8; MAIL_LEN]; // uninitialised client memory everywhere
        m[0x18..0x1C].copy_from_slice(&5u32.to_le_bytes());
        m[MAIL_TEXT_AT..MAIL_TEXT_AT + 4].copy_from_slice(b"hi\0\0");
        let (to, text) = decode_simple_mail(&m).unwrap();
        assert_eq!((to, text), (5, &b"hi"[..]));
        assert!(decode_simple_mail(&m[..0x200]).is_err());

        let out = simple_mail(1, b"ALICE", 5, text);
        assert_eq!(&out[..4], &[0x81, 0, 0x20, 0x02]);
        let p = &out[4..];
        assert_eq!(&p[4..8], &1u32.to_le_bytes());
        assert_eq!(&p[8..0x0E], b"ALICE\0");
        assert_eq!(&p[0x18..0x1C], &5u32.to_le_bytes());
        assert_eq!(&p[0x1C..0x1F], b"hi\0");
        assert!(p[0x1F..].iter().all(|&b| b == 0));

        let mut no_nul = vec![b'x'; MAIL_LEN];
        no_nul[0x18..0x1C].copy_from_slice(&5u32.to_le_bytes());
        assert_eq!(decode_simple_mail(&no_nul).unwrap().1.len(), MAIL_TEXT_MAX);
    }

    #[test]
    fn auto_reply_only_when_enabled() {
        let mut p = vec![0u8; 0x678];
        p.extend_from_slice(b"\tEAway!\0\0\0\0");
        assert_eq!(auto_reply(&p), None, "flag off");
        p[AUTO_REPLY_FLAG_AT] = 1;
        assert_eq!(auto_reply(&p), Some(&b"\tEAway!"[..]));
        let mut long = vec![0u8; 0x678];
        long[AUTO_REPLY_FLAG_AT] = 1;
        long.extend_from_slice(&[b'x'; 0x200]);
        assert_eq!(auto_reply(&long).unwrap().len(), AUTO_REPLY_MAX);
        assert_eq!(auto_reply(&long[..0x678]), None, "enabled but empty");
    }

    #[test]
    fn info_board_round_trip_and_layout() {
        let mut p = vec![0u8; 0x678];
        p[INFO_BOARD_AT..INFO_BOARD_AT + 6].copy_from_slice(b"\tEHi!\0");
        assert_eq!(info_board_text(&p), b"\tEHi!");
        p[INFO_BOARD_AT..INFO_BOARD_AT + INFO_BOARD_LEN].fill(b'x');
        assert_eq!(
            info_board_text(&p).len(),
            INFO_BOARD_LEN,
            "no NUL: whole field"
        );

        let b = info_board(&[(b"ALICE", b"\tEhello"), (b"BOB", b"")]);
        assert_eq!(
            &b[..4],
            &[0xD8, 2, 0xD4, 0x08],
            "12 entries always, flags = count"
        );
        assert_eq!(&b[4..10], b"ALICE\0");
        assert_eq!(&b[4 + 0x10..4 + 0x18], b"\tEhello\0");
        assert_eq!(&b[4 + 0xBC..4 + 0xC0], b"BOB\0");

        assert_eq!(decode_text(b"\tEaway\0\0\0\0", 0xAC).unwrap(), b"\tEaway");
        assert_eq!(decode_text(&[b'y'; 0x100], 0xAC).unwrap().len(), 0xAC);
        assert!(decode_text(&[0; 0x204], 0xAC).is_err());
    }

    #[test]
    fn choice_search_layouts() {
        let mut p = vec![0u8; 0x678];
        p[CHOICE_DISABLED_AT] = 1;
        assert_eq!(choice_settings(&p), None);
        p[CHOICE_DISABLED_AT] = 0;
        p[CHOICE_CONFIG_AT..CHOICE_CONFIG_AT + 4].copy_from_slice(&[1, 0, 3, 0]);
        assert_eq!(choice_settings(&p).unwrap()[0], (1, 3));

        let mut c = vec![0u8; 0x18];
        c[4..8].copy_from_slice(&[2, 0, 0x10, 0]);
        assert_eq!(
            decode_choice(&c).unwrap(),
            (false, [(2, 0x10), (0, 0), (0, 0), (0, 0), (0, 0)])
        );
        assert!(decode_choice(&c[..0x14]).is_err());

        let mut b = vec![0u8; 0x78];
        b[8] = 9;
        assert_eq!(decode_blocked(&b).unwrap(), [9]);
        assert!(decode_blocked(&b[..0x70]).is_err());

        let o = choice_options(&[(0, 1, b"Level"), (1, 0, b"Any")]);
        assert_eq!(&o[..4], &[0xC0, 2, 0x04, 0x07]);
        assert_eq!(&o[4..14], &[0, 0, 1, 0, b'L', b'e', b'v', b'e', b'l', 0]);
        assert_eq!(&o[4 + 0x20..4 + 0x28], &[1, 0, 0, 0, b'A', b'n', b'y', 0]);

        let empty = choice_results(&[]);
        assert_eq!(&empty[..4], &[0xC4, 0, 0x84, 0x1A]);
        assert!(
            empty[4..].iter().all(|&x| x == 0),
            "blank first entry when nothing matched"
        );
        let r = choice_results(&[ChoiceResult {
            guild_card: 2,
            name: b"BOB",
            info: b"HUmar Lv12",
            location: b"BLOCK01-01,,BLOCK01,Rappy",
            reconnect: "10.0.0.2:9100".parse().unwrap(),
            lobby_ref: Some((0x3300_0033, 1)),
        }]);
        let e = &r[4..];
        assert_eq!(r[1], 1);
        assert_eq!(&e[..8], &[2, 0, 0, 0, b'B', b'O', b'B', 0]);
        assert!(e[0x14..].starts_with(b"HUmar Lv12\0"));
        assert!(e[0x34..].starts_with(b"BLOCK01-01,,BLOCK01,Rappy\0"));
        assert_eq!(&e[0x64..0x6E], &[0x19, 0, 0x0C, 0, 10, 0, 0, 2, 0x8C, 0x23]);
        assert_eq!(&e[0x70..0x78], &[0x33, 0, 0, 0x33, 1, 0, 0, 0]);
        assert!(e[0xB4..].starts_with(b"BOB\0"));
    }

    #[test]
    fn blocked_senders_skip_empty_slots() {
        let mut p = vec![0u8; 0x678];
        p[BLOCKED_AT..BLOCKED_AT + 4].copy_from_slice(&3u32.to_le_bytes());
        p[BLOCKED_AT + 8..BLOCKED_AT + 12].copy_from_slice(&8u32.to_le_bytes());
        assert_eq!(blocked_senders(&p), [3, 8]);
    }

    #[test]
    fn challenge_progress_from_the_records() {
        let mut p = vec![0u8; 0x678];
        p[0x424..0x428].copy_from_slice(&[0, 0, 0, 1]); // Ep I stage 1
        p[0x444..0x448].copy_from_slice(&[9, 9, 9, 9]); // Ep I stage 9
        p[0x458..0x45C].copy_from_slice(&[1, 0, 0, 0]); // Ep II stage 5
        p[0x45C..0x460].fill(0xFF); // past Ep II: offline times, not counted
        assert_eq!(challenge_cleared(&p), (0b1_0000_0001, 0b1_0000));
    }
}
