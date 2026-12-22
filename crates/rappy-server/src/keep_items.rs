//! `[items] keep_unequipped`: a small change to the running GameCube game so that a crash or an early exit does not
//! cost a player's items. During online play the game writes only equipped items to the memory card (and no Meseta),
//! and the rest on Quit Game; see `docs/PROJECT_STATUS.md`.
//!
//! The six changes are newserv's `ItemLossPrevention` (`system/client-functions`, @e37f12ab, MIT, see
//! `LICENSES/newserv-MIT.txt`) for the US Plus version. They reach the game the way newserv's patch enabler
//! (`q88530-gc-e.bin.txt`) does: a tiny quest sent between 0x04 and 0x95, whose script runs once and leaves again.
//! newserv's enabler installs a handler that runs any code a server sends; this script only makes the six changes, and
//! none of them unless the game holds exactly the instructions expected there. They last until the game is closed.
//!
//! The rule being switched off is the game's guard against copying items, so this is off by default.

use rappy_protocol::gc_quest;

/// Address, instruction there in the retail game, instruction to put there.
const CHANGES: [(u32, u32, u32); 6] = [
    // Dropping an item does not save first.
    (0x801D_3A1C, 0x4182_004C, 0x4800_004C),
    // The two online saves do not clear the carried Meseta.
    (0x801F_FA44, 0x93E3_036C, 0x6000_0000),
    (0x8020_0FD0, 0x93E3_036C, 0x6000_0000),
    // Saves are not marked "did not quit normally", which makes the game delete items offline.
    (0x8020_2B94, 0x7C00_1B78, 0x3800_0000),
    // Saves keep the whole inventory instead of the equipped items.
    (0x802C_402C, 0x9B3D_0000, 0x4800_004C),
    // Trading does not save first.
    (0x802D_2AEC, 0x4182_0020, 0x4800_0020),
];

const QUEST_NUMBER: u32 = 88530;
/// Compressed `.dat` with no objects, enemies or events (newserv `q88530-gc.dat`).
const EMPTY_DAT: [u8; 7] = [0x15, 0x00, 0xF8, 0xFF, 0x0E, 0x00, 0x00];

/// What the script tells the server (0xAA statistic id).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Changed = 1,
    /// Changed at an earlier login; the game has not been closed since.
    AlreadyChanged = 2,
    /// Other instructions than expected: a different or modified game. Nothing was changed.
    Unknown = 3,
}

/// The outcome in a 0xAA payload.
pub fn outcome(payload: &[u8]) -> Option<Outcome> {
    match u16::from_le_bytes([*payload.first()?, *payload.get(1)?]) {
        1 => Some(Outcome::Changed),
        2 => Some(Outcome::AlreadyChanged),
        3 => Some(Outcome::Unknown),
        _ => None,
    }
}

/// The packets to send after 0x04 (newserv `on_login_complete`). The game then leaves the "quest" with a 0x98 and a
/// 0x84, after which the login goes on.
pub fn packets() -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for (ext, data) in [("bin", store(&quest())), ("dat", EMPTY_DAT.to_vec())] {
        let name = format!("quest{QUEST_NUMBER}.{ext}");
        let data = gc_quest::pad_for_transfer(data);
        out.push(gc_quest::open_file(
            name.as_bytes(),
            name.as_bytes(),
            data.len() as u32,
        ));
        for (i, chunk) in (0u8..).zip(data.chunks(gc_quest::CHUNK_LEN)) {
            out.push(gc_quest::file_chunk(name.as_bytes(), i, chunk));
        }
    }
    out.push(gc_quest::quest_barrier());
    out
}

/// Quest script writer: only the instructions used here (numbers from newserv `QuestScript.cc`).
#[derive(Default)]
struct Script {
    code: Vec<u8>,
    /// Offset of each label; label 0 is where the script starts.
    labels: [u32; 4],
}

impl Script {
    fn push(&mut self, value: u32) {
        self.code.push(0x49);
        self.code.extend(value.to_le_bytes());
    }

    fn op(&mut self, op: u16) {
        self.code.extend(op.to_be_bytes());
    }

    fn write4(&mut self, address: u32, value: u32) {
        self.push(address);
        self.push(value);
        self.op(0xF8B5);
    }

    /// Go to `label` unless the word at `address` is `value`.
    fn unless(&mut self, address: u32, value: u32, label: u16) {
        self.code.extend([0x4A, 1]); // read4 r1, address
        self.push(address);
        self.op(0xF8B2);
        self.code.extend([0x2F, 1]); // jmpi_ne r1, value, label
        self.code.extend(value.to_le_bytes());
        self.code.extend(label.to_le_bytes());
    }

    fn jump(&mut self, label: u16) {
        self.code.push(0x28);
        self.code.extend(label.to_le_bytes());
    }

    fn label(&mut self, label: usize) {
        self.labels[label] = self.code.len() as u32;
    }

    /// prepare_statistic and send_statistic: a 0xAA with this id.
    fn report(&mut self, outcome: Outcome) {
        self.push(outcome as u32);
        self.push(0);
        self.push(0);
        self.op(0xF93E);
        self.op(0xF92E);
    }
}

fn script() -> Script {
    const NOT_RETAIL: u16 = 1;
    const UNKNOWN: u16 = 2;
    const LEAVE: u16 = 3;
    /// The unused quest instruction F9FE in the game's table: how to read its argument, and its function.
    const F9FE: u32 = 0x804C_81C8;
    const READ_ONE_LONG: u32 = 0x801F_2A14;
    const FLUSH_CACHE: u32 = 0x8000_C274;

    let mut s = Script::default();
    for (address, old, _) in CHANGES {
        s.unless(address, old, NOT_RETAIL);
    }
    for (address, _, new) in CHANGES {
        s.write4(address, new);
    }
    // Make the processor see the new instructions: F9FE becomes a call to the cache flush. Reading the argument leaves
    // it byte-swapped in the second parameter, so 0x80004000 also means "0x400080 bytes", which covers every change
    // (newserv's enabler makes the same call).
    s.write4(F9FE, READ_ONE_LONG);
    s.write4(F9FE + 4, FLUSH_CACHE);
    s.op(0xF9FE);
    s.code.extend(0x8000_4000u32.to_le_bytes());
    s.write4(F9FE, 0);
    s.write4(F9FE + 4, 0);
    s.report(Outcome::Changed);
    s.jump(LEAVE);

    s.label(NOT_RETAIL.into());
    s.unless(CHANGES[0].0, CHANGES[0].2, UNKNOWN);
    s.report(Outcome::AlreadyChanged);
    s.jump(LEAVE);

    s.label(UNKNOWN.into());
    s.report(Outcome::Unknown);

    // The quest is started from the menus, not from a team: spawn in the lobby for one frame and leave at once.
    s.label(LEAVE.into());
    s.push(17);
    s.op(0xF810); // ba_initial_floor
    s.push(0x805D_5CE8); // lobby_floor_reload_pending
    s.push(1);
    s.op(0xF8B4); // write2
    s.code.push(0x01); // ret
    s
}

/// The `.bin`: header (newserv `PSOQuestHeaderV3`), code, label table.
fn quest() -> Vec<u8> {
    const HEADER: usize = 0x1D4;
    let Script { mut code, labels } = script();
    code.resize(code.len().next_multiple_of(4), 0);
    let table = HEADER + code.len();
    let mut q = vec![0; HEADER];
    q[0..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
    q[4..8].copy_from_slice(&(table as u32).to_le_bytes());
    q[8..12].copy_from_slice(&((table + 4 * labels.len()) as u32).to_le_bytes());
    q[0xC..0x10].fill(0xFF);
    q[0x10] = 1; // English
    q[0x12..0x14].copy_from_slice(&(QUEST_NUMBER as u16).to_le_bytes());
    q.extend(code);
    q.extend(labels.iter().flat_map(|l| l.to_le_bytes()));
    q
}

/// PRS data that only stores its input (every control bit 1), then the end mark (`rappy_protocol::prs`).
fn store(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let (groups, rest) = data.as_chunks::<8>();
    for group in groups {
        out.push(0xFF);
        out.extend(group);
    }
    // The remaining literals, then bits 0 and 1 (a long copy) whose zero offset means the end.
    let bits = ((1u16 << rest.len()) - 1) | (2 << rest.len());
    out.push(bits as u8);
    out.extend(rest);
    if rest.len() == 7 {
        out.push((bits >> 8) as u8);
    }
    out.extend([0, 0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rappy_protocol::prs::decompress;
    use std::collections::HashMap;

    #[test]
    fn stored_data_unpacks_to_itself() {
        for len in 0..40u8 {
            let data: Vec<u8> = (0..len).collect();
            assert_eq!(decompress(&store(&data), 100).unwrap(), data, "{len} bytes");
        }
        assert_eq!(decompress(&EMPTY_DAT, 100).unwrap(), [0; 16]);
    }

    /// Run the quest file as the game's script engine would. Returns the memory it wrote and what it reported.
    fn run(mut memory: HashMap<u32, u32>) -> (HashMap<u32, u32>, u32) {
        let q = quest();
        let long = |at: usize| u32::from_le_bytes(q[at..at + 4].try_into().unwrap());
        let (code, table) = (long(0) as usize, long(4) as usize);
        assert_eq!(long(8) as usize, q.len());
        let label = |at: usize| {
            let n = usize::from(u16::from_le_bytes([q[at], q[at + 1]]));
            code + long(table + 4 * n) as usize
        };
        let (mut at, mut args, mut r1, mut reported) = (code, Vec::new(), 0, 0);
        loop {
            let op = q[at];
            match op {
                0x01 => return (memory, reported),
                0x28 => at = label(at + 1),
                0x2F => {
                    assert_eq!(q[at + 1], 1);
                    at = if r1 == long(at + 2) {
                        at + 8
                    } else {
                        label(at + 6)
                    };
                }
                0x49 => {
                    args.push(long(at + 1));
                    at += 5;
                }
                0x4A => {
                    args.push(q[at + 1].into());
                    at += 2;
                }
                _ => {
                    match (op, q[at + 1]) {
                        (0xF8, 0xB2) => r1 = memory.get(&args[1]).copied().unwrap_or(0),
                        (0xF8, 0xB4 | 0xB5) => {
                            memory.insert(args[0], args[1]);
                        }
                        (0xF9, 0x3E) => reported = args[0],
                        (0xF9, 0xFE) => {
                            assert_eq!(memory[&0x804C_81CC], 0x8000_C274, "flush installed");
                            let start = long(at + 2);
                            let end = start + start.swap_bytes();
                            assert!(CHANGES.iter().all(|c| (start..end).contains(&c.0)));
                            at += 4;
                        }
                        (0xF8, 0x10) | (0xF9, 0x2E) => {}
                        other => panic!("unexpected instruction {other:02X?}"),
                    }
                    args.clear();
                    at += 2;
                }
            }
        }
    }

    #[test]
    fn only_the_expected_game_is_changed() {
        let retail: HashMap<u32, u32> = CHANGES.iter().map(|c| (c.0, c.1)).collect();
        let (changed, said) = run(retail.clone());
        assert_eq!(said, Outcome::Changed as u32);
        assert!(CHANGES.iter().all(|c| changed[&c.0] == c.2));
        assert_eq!(changed[&0x804C_81C8], 0, "script table put back");
        assert_eq!(changed[&0x805D_5CE8], 1, "leaves");

        let (again, said) = run(changed.clone());
        assert_eq!(
            (said, again == changed),
            (Outcome::AlreadyChanged as u32, true)
        );

        for c in CHANGES {
            let mut other = retail.clone();
            other.insert(c.0, 0x1234_5678);
            let (after, said) = run(other.clone());
            assert_eq!(said, Outcome::Unknown as u32);
            assert!(other.iter().all(|(a, v)| after[a] == *v), "nothing changed");
            assert_eq!(after[&0x805D_5CE8], 1, "still leaves");
        }
    }
}
