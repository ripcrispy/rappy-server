//! Online quests on GC Ep I&II: quest menu 0xA2, quest text 0xA3, file transfer 0x44/0x13 and the 0xAC barrier.
//! Layouts: newserv `CommandFormats.hh` (A2/A3, `S_OpenFile_PC_GC_44_A6`, `S_WriteFile_13_A7`,
//! `C_WriteFileConfirmation_V3_BB_13_A7`, AC) and `Menu.hh` ids. Sizes the client expects: Rappy `quest.rs`
//! (`OnlineQuestMenu` 0x11D4 with 30 entries, quest text `TPlyText<288>`).

use crate::gc::DecodeError;
use crate::header::packet;

pub const CMD_FILE_CHUNK: u8 = 0x13;
pub const CMD_OPEN_FILE: u8 = 0x44;
pub const CMD_QUEST_MENU: u8 = 0xA2;
pub const CMD_QUEST_INFO: u8 = 0xA3;
pub const CMD_QUEST_MENU_CLOSED: u8 = 0xA9;
/// Download quests (saved to the memory card): the same layouts as 0xA2/0xA3/0x44/0x13 (newserv `CommandFormats.hh`).
pub const CMD_DOWNLOAD_MENU: u8 = 0xA4;
pub const CMD_DOWNLOAD_INFO: u8 = 0xA5;
pub const CMD_OPEN_DOWNLOAD: u8 = 0xA6;
pub const CMD_DOWNLOAD_CHUNK: u8 = 0xA7;
pub const CMD_QUEST_STATISTIC: u8 = 0xAA;
/// 0xD7 (C->S): a quest's `file_dl_req` asks for a file (GBA extras); the same command with flag 0 answers "not
/// available", and the quest's `get_dl_status` then reports a failure instead of waiting (newserv `on_D7_GC`).
pub const CMD_FILE_REQUEST: u8 = 0xD7;
pub const CMD_CALL_QUEST_LABEL: u8 = 0xAB;
pub const CMD_QUEST_BARRIER: u8 = 0xAC;

/// Category entries (newserv `MenuID::QUEST_CATEGORIES_*`); the first byte is the episode for the client.
pub const CATEGORIES_EP1: u32 = 0x0100_0001;
pub const CATEGORIES_EP2: u32 = 0x0200_0002;
/// Quest entries (newserv `MenuID::QUEST_EP1/EP2`); the item id is the quest number.
pub const QUESTS_EP1: u32 = 0x5501_0155;
pub const QUESTS_EP2: u32 = 0x5502_0255;

pub const MENU_ENTRIES_MAX: usize = 30;
const MENU_ENTRY_LEN: usize = 0x98;
pub const NAME_MAX: usize = 0x1F;
pub const SUMMARY_MAX: usize = 0x6F;
/// 0xA3 text buffer is 288 bytes with its NUL.
pub const INFO_MAX: usize = 0x11F;
pub const CHUNK_LEN: usize = 0x400;
/// newserv `V3_V4_QUEST_LOAD_MAX_CHUNKS_IN_FLIGHT`: GC crashes if too much quest data arrives at once.
pub const CHUNKS_IN_FLIGHT: usize = 4;
/// 0x13 carries the chunk index in `header.flags`, so a file has at most 256 chunks.
pub const FILE_MAX: usize = 256 * CHUNK_LEN - 1;

pub struct MenuEntry<'a> {
    pub menu_id: u32,
    pub item_id: u32,
    pub name: &'a [u8],
    pub summary: &'a [u8],
}

/// 0xA2 (total 0x11D4, as the client's `OnlineQuestMenu`), `flags` = entry count.
pub fn quest_menu(entries: &[MenuEntry<'_>]) -> Vec<u8> {
    menu_as(CMD_QUEST_MENU, entries)
}

/// 0xA4: the download quest menu, laid out as 0xA2.
pub fn download_menu(entries: &[MenuEntry<'_>]) -> Vec<u8> {
    menu_as(CMD_DOWNLOAD_MENU, entries)
}

fn menu_as(command: u8, entries: &[MenuEntry<'_>]) -> Vec<u8> {
    let n = entries.len().min(MENU_ENTRIES_MAX);
    let mut p = vec![0u8; MENU_ENTRIES_MAX * MENU_ENTRY_LEN];
    for (e, out) in entries[..n]
        .iter()
        .zip(p.as_chunks_mut::<MENU_ENTRY_LEN>().0)
    {
        out[0..4].copy_from_slice(&e.menu_id.to_le_bytes());
        out[4..8].copy_from_slice(&e.item_id.to_le_bytes());
        put(&mut out[8..8 + NAME_MAX], e.name);
        put(&mut out[0x28..0x28 + SUMMARY_MAX], e.summary);
    }
    packet(command, n as u8, &p)
}

/// 0xA3 quest or category text (total 0x124). `stage` goes in `header.flags`: a Challenge stage number (Ep I 51-59,
/// Ep II 61-65) makes the client show that stage's times window; 0 otherwise (newserv `CommandFormats.hh` A3).
pub fn quest_info(text: &[u8], stage: u8) -> Vec<u8> {
    info_as(CMD_QUEST_INFO, text, stage)
}

/// 0xA5: a download quest's description, laid out as 0xA3.
pub fn download_info(text: &[u8]) -> Vec<u8> {
    info_as(CMD_DOWNLOAD_INFO, text, 0)
}

fn info_as(command: u8, text: &[u8], flags: u8) -> Vec<u8> {
    let mut p = [0u8; INFO_MAX + 1];
    put(&mut p[..INFO_MAX], text);
    packet(command, flags, &p)
}

/// 0x44 open an online quest file (total 0x3C): `PSO/<name>`, type 0, file name, size.
pub fn open_file(quest_name: &[u8], filename: &[u8], size: u32) -> Vec<u8> {
    open_as(CMD_OPEN_FILE, quest_name, filename, size)
}

/// 0xA6: open a download quest file, laid out as 0x44 with type 0 (quest without image).
pub fn open_download(quest_name: &[u8], filename: &[u8], size: u32) -> Vec<u8> {
    open_as(CMD_OPEN_DOWNLOAD, quest_name, filename, size)
}

fn open_as(command: u8, quest_name: &[u8], filename: &[u8], size: u32) -> Vec<u8> {
    let mut p = [0u8; 0x38];
    let mut name = b"PSO/".to_vec();
    name.extend_from_slice(quest_name);
    put(&mut p[..0x21], &name);
    put(&mut p[0x24..0x33], filename);
    p[0x34..0x38].copy_from_slice(&size.to_le_bytes());
    packet(command, 0, &p)
}

/// 0x13 chunk `index` of a file (total 0x418): at most 0x400 bytes.
pub fn file_chunk(filename: &[u8], index: u8, data: &[u8]) -> Vec<u8> {
    chunk_as(CMD_FILE_CHUNK, filename, index, data)
}

/// 0xA7: a download quest chunk, laid out as 0x13.
pub fn download_chunk(filename: &[u8], index: u8, data: &[u8]) -> Vec<u8> {
    chunk_as(CMD_DOWNLOAD_CHUNK, filename, index, data)
}

fn chunk_as(command: u8, filename: &[u8], index: u8, data: &[u8]) -> Vec<u8> {
    let mut p = [0u8; 0x414];
    put(&mut p[..0x0F], filename);
    let n = data.len().min(CHUNK_LEN);
    p[0x10..0x10 + n].copy_from_slice(&data[..n]);
    p[0x410..0x414].copy_from_slice(&(n as u32).to_le_bytes());
    packet(command, index, &p)
}

/// A download quest file (newserv `encode_download_quest_data`): an 8-byte header (decompressed size, seed, both
/// u32 LE), then the PRS data encrypted with the V2 cipher (even on GC), padded to 4 bytes for the cipher and cut back.
pub fn download_file(compressed: &[u8], decompressed_size: u32, seed: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + compressed.len() + 3);
    out.extend_from_slice(&decompressed_size.to_le_bytes());
    out.extend_from_slice(&seed.to_le_bytes());
    out.extend_from_slice(compressed);
    let len = out.len();
    out.resize(8 + compressed.len().next_multiple_of(4), 0);
    crate::cipher::V2Cipher::new(seed).apply(&mut out[8..]);
    out.truncate(len);
    out
}

/// 0x13 / 0x44 from the client (acknowledgements): the file name.
pub fn decode_file_ack(payload: &[u8]) -> Result<&[u8], DecodeError> {
    if payload.len() != 0x10 {
        return Err(DecodeError::WrongLength {
            expected: 0x10,
            got: payload.len(),
        });
    }
    Ok(&payload[..payload.iter().position(|&b| b == 0).unwrap_or(0x10)])
}

/// The client only treats a file as complete on a chunk shorter than 0x400, so a file whose size is a multiple of
/// 0x400 gets one zero byte more (PRS data ends with a stop code, so the byte is never read; newserv does the same).
pub fn pad_for_transfer(mut data: Vec<u8>) -> Vec<u8> {
    if data.len().is_multiple_of(CHUNK_LEN) {
        data.push(0);
    }
    data
}

/// 0xAA from a quest's `send_statistic` (opcode F92E, payload 0x28: stat id, unused, label1, label2, 8 params): the
/// quest waits for the server to call it back. Returns label1, the label newserv calls (`on_AA`).
pub fn decode_statistic(payload: &[u8]) -> Result<u16, DecodeError> {
    if payload.len() != 0x28 {
        return Err(DecodeError::WrongLength {
            expected: 0x28,
            got: payload.len(),
        });
    }
    Ok(u16::from_le_bytes([payload[4], payload[5]]))
}

/// 0xAB (total 8): the client starts a quest thread at `label` (newserv `S_CallQuestLabel_V3_BB_AB`).
pub fn call_label(label: u16) -> Vec<u8> {
    let [lo, hi] = label.to_le_bytes();
    packet(CMD_CALL_QUEST_LABEL, 0, &[lo, hi, 0, 0])
}

/// 0xAC to every member once all have sent theirs: the quest starts. Never send it to a client not waiting for it
/// (it crashes, newserv notes).
pub fn quest_barrier() -> Vec<u8> {
    crate::gc::header_only(CMD_QUEST_BARRIER, 0).to_vec()
}

fn put(field: &mut [u8], s: &[u8]) {
    let n = s.len().min(field.len());
    field[..n].copy_from_slice(&s[..n]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_info_and_file_layouts() {
        let m = quest_menu(&[MenuEntry {
            menu_id: QUESTS_EP1,
            item_id: 58,
            name: b"Magnitude",
            summary: b"Retrieve it",
        }]);
        assert_eq!(&m[..4], &[0xA2, 1, 0xD4, 0x11]);
        assert_eq!(&m[4..12], &[0x55, 1, 1, 0x55, 58, 0, 0, 0]);
        assert_eq!(&m[12..22], b"Magnitude\0");
        assert_eq!(&m[4 + 0x28..4 + 0x34], b"Retrieve it\0");
        assert!(m[4 + 0x98..].iter().all(|&b| b == 0));

        let i = quest_info(&[b'x'; 400], 53);
        assert_eq!(&i[..4], &[0xA3, 53, 0x24, 0x01]);
        assert_eq!(i[4 + INFO_MAX], 0);

        let o = open_file(b"Magnitude", b"quest58.bin", 0x1234);
        assert_eq!(&o[..4], &[0x44, 0, 0x3C, 0]);
        assert!(o[4..].starts_with(b"PSO/Magnitude\0"));
        assert_eq!(&o[4 + 0x24..4 + 0x30], b"quest58.bin\0");
        assert_eq!(&o[4 + 0x34..], &0x1234u32.to_le_bytes());

        let c = file_chunk(b"quest58.bin", 3, &[7; 10]);
        assert_eq!(&c[..4], &[0x13, 3, 0x18, 0x04]);
        assert_eq!(&c[4 + 0x10..4 + 0x1A], &[7; 10]);
        assert_eq!(&c[4 + 0x410..], &10u32.to_le_bytes());

        let mut ack = b"quest58.bin".to_vec();
        ack.resize(0x10, 0);
        assert_eq!(decode_file_ack(&ack).unwrap(), b"quest58.bin");
        assert!(decode_file_ack(&ack[..8]).is_err());

        assert_eq!(pad_for_transfer(vec![1; 0x800]).len(), 0x801);
        assert_eq!(pad_for_transfer(vec![1; 0x801]).len(), 0x801);
    }

    #[test]
    fn download_files_are_headed_and_v2_encrypted() {
        let data = b"PRS data, 17 byte"; // not a multiple of 4
        let f = download_file(data, 0x1234, 0xABCD);
        assert_eq!(f.len(), 8 + data.len(), "padding cut back");
        assert_eq!(&f[..8], &[0x34, 0x12, 0, 0, 0xCD, 0xAB, 0, 0]);
        let mut body = f[8..].to_vec();
        body.resize(20, 0);
        crate::cipher::V2Cipher::new(0xABCD).apply(&mut body);
        assert_eq!(&body[..data.len()], data);
        assert_eq!(download_menu(&[])[0], 0xA4);
        assert_eq!(download_info(b"x")[0], 0xA5);
        assert_eq!(open_download(b"Q", b"quest1.bin", 9)[0], 0xA6);
        assert_eq!(download_chunk(b"quest1.bin", 0, b"x")[0], 0xA7);
    }
}
