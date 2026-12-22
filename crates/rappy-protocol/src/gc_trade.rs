//! GC trade window (0xD0-0xD4), as newserv `CommandFormats.hh` D0-D4 and `on_D0/D2/D4_V3_BB` (@e37f12ab, MIT, see
//! `LICENSES/newserv-MIT.txt`). On V3 the clients exchange item lists through the server:
//! 1. the initiator sends 0xD0 with its items; the server sends 0xD1 to the other player;
//! 2. the responder sends 0xD0 with its items; the server sends 0xD1 to both;
//! 3. both remove their items, save, and send 0xD2; once both have, the server sends each 0xD3 with the other's
//!    items, then 0xD4 flag 1 (done);
//!
//! and 0xD4 from either client at any point cancels: the server sends 0xD4 flag 0 to both.

use crate::gc::{DecodeError, header_only};
use crate::header::packet;

pub const CMD_TRADE_ITEMS: u8 = 0xD0;
pub const CMD_TRADE_ADVANCE: u8 = 0xD1;
pub const CMD_TRADE_READY: u8 = 0xD2;
pub const CMD_TRADE_EXECUTE: u8 = 0xD3;
pub const CMD_TRADE_DONE: u8 = 0xD4;

/// newserv `ItemData`: 12 bytes data1, u32 item id (at 12), 4 bytes data2.
pub const ITEM_LEN: usize = 0x14;
pub const MAX_ITEMS: usize = 0x20;
const PAYLOAD: usize = 4 + MAX_ITEMS * ITEM_LEN;

pub type Item = [u8; ITEM_LEN];

/// One side's 0xD0: who it trades with and what it gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub target: u16,
    /// Only the first `item_count` entries: the GC leaves uninitialised memory in the rest.
    pub items: Vec<Item>,
}

pub fn decode_offer(payload: &[u8]) -> Result<Offer, DecodeError> {
    if payload.len() != PAYLOAD {
        return Err(DecodeError::WrongLength {
            expected: PAYLOAD,
            got: payload.len(),
        });
    }
    let count = usize::from(u16::from_le_bytes([payload[2], payload[3]]));
    if count > MAX_ITEMS {
        return Err(DecodeError::TooMany {
            max: MAX_ITEMS,
            got: count,
        });
    }
    let items = payload[4..]
        .as_chunks::<ITEM_LEN>()
        .0
        .iter()
        .take(count)
        .copied()
        .collect();
    Ok(Offer {
        target: u16::from_le_bytes([payload[0], payload[1]]),
        items,
    })
}

/// 0xD3 to `recipient` (total 0x288): the other player's items, with item ids 0xFFFFFFFF as on V3 (the client assigns
/// its own) and unused entries zeroed.
pub fn execute(recipient: u8, items: &[Item]) -> Vec<u8> {
    let mut p = vec![0u8; PAYLOAD];
    let n = items.len().min(MAX_ITEMS);
    p[0..2].copy_from_slice(&u16::from(recipient).to_le_bytes());
    p[2..4].copy_from_slice(&(n as u16).to_le_bytes());
    for (out, item) in p[4..]
        .as_chunks_mut::<ITEM_LEN>()
        .0
        .iter_mut()
        .zip(&items[..n])
    {
        *out = *item;
        out[12..16].fill(0xFF);
    }
    packet(CMD_TRADE_EXECUTE, 0, &p)
}

pub fn advance() -> Vec<u8> {
    header_only(CMD_TRADE_ADVANCE, 0).to_vec()
}

/// 0xD4: flag 1 = trade complete, 0 = trade cancelled.
pub fn done(complete: bool) -> Vec<u8> {
    header_only(CMD_TRADE_DONE, u8::from(complete)).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(target: u16, count: u16) -> Vec<u8> {
        let mut p = vec![0xAAu8; PAYLOAD]; // uninitialised client memory everywhere
        p[0..2].copy_from_slice(&target.to_le_bytes());
        p[2..4].copy_from_slice(&count.to_le_bytes());
        for i in 0..usize::from(count).min(MAX_ITEMS) {
            p[4 + i * ITEM_LEN..4 + (i + 1) * ITEM_LEN].fill(i as u8 + 1);
        }
        p
    }

    #[test]
    fn offers_keep_only_the_counted_items() {
        let o = decode_offer(&offer(1, 2)).unwrap();
        assert_eq!((o.target, o.items.len()), (1, 2));
        assert_eq!(o.items[1], [2; ITEM_LEN]);
        assert_eq!(decode_offer(&offer(1, 0)).unwrap().items.len(), 0);
        assert_eq!(
            decode_offer(&offer(1, 33)),
            Err(DecodeError::TooMany { max: 32, got: 33 })
        );
        assert!(decode_offer(&offer(1, 1)[..PAYLOAD - 1]).is_err());
    }

    #[test]
    fn execute_hides_ids_and_zeroes_the_rest() {
        let p = execute(2, &[[7; ITEM_LEN]]);
        assert_eq!(&p[..8], &[0xD3, 0, 0x88, 0x02, 2, 0, 1, 0]);
        assert_eq!(&p[8..20], &[7; 12]);
        assert_eq!(&p[20..24], &[0xFF; 4], "item id");
        assert_eq!(&p[24..28], &[7; 4]);
        assert!(p[28..].iter().all(|&b| b == 0));
        assert_eq!(done(true), [0xD4, 1, 4, 0]);
        assert_eq!(advance(), [0xD1, 0, 4, 0]);
    }
}
