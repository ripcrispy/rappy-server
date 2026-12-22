//! PRS decompression (an LZ77 variant, used by online quest files). Written from the format as described in
//! newserv `Compression.cc` (@e37f12ab, MIT, see `LICENSES/newserv-MIT.txt`): control bits are read one at a time,
//! low bit first, from bytes interleaved with the data.
//! - `1`: copy one literal byte.
//! - `00` + 2 control bits: copy (bits + 2) bytes from up to 256 bytes back (one offset byte, as a negative number).
//! - `01`: a little-endian u16: offset = top 13 bits (negative), size = low 3 bits + 2, or the next byte + 1 when they
//!   are 0. An offset of 0 ends the data.
//!
//! Input whose bytes run out between opcodes is accepted, even with control bits left over (as newserv and the game
//! do); input cut inside an opcode is an error.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrsError {
    /// The data ends in the middle of an opcode.
    Truncated,
    /// A copy starts before the beginning of the output.
    BadOffset,
    /// The output would be larger than the caller's limit.
    TooLarge,
}

struct Input<'a> {
    data: &'a [u8],
    at: usize,
    /// Control bits not used yet, marked by a 1 above them (as newserv does).
    bits: u16,
}

impl Input<'_> {
    fn byte(&mut self) -> Result<u8, PrsError> {
        let b = *self.data.get(self.at).ok_or(PrsError::Truncated)?;
        self.at += 1;
        Ok(b)
    }

    fn bit(&mut self) -> Result<bool, PrsError> {
        if self.bits & 0x100 == 0 {
            self.bits = 0xFF00 | u16::from(self.byte()?);
        }
        let b = self.bits & 1 == 1;
        self.bits >>= 1;
        Ok(b)
    }
}

pub fn decompress(data: &[u8], max_output: usize) -> Result<Vec<u8>, PrsError> {
    let mut out = Vec::new();
    let mut r = Input {
        data,
        at: 0,
        bits: 0,
    };
    while r.at < data.len() {
        if r.bit()? {
            if out.len() >= max_output {
                return Err(PrsError::TooLarge);
            }
            out.push(r.byte()?);
            continue;
        }
        let (back, count) = if r.bit()? {
            let word = u16::from_le_bytes([r.byte()?, r.byte()?]);
            if word >> 3 == 0 {
                break;
            }
            let count = match word & 7 {
                0 => usize::from(r.byte()?) + 1,
                n => usize::from(n) + 2,
            };
            (0x2000 - usize::from(word >> 3), count)
        } else {
            // The two count bits come before the offset byte.
            let high = usize::from(r.bit()?);
            let count = (high << 1 | usize::from(r.bit()?)) + 2;
            (0x100 - usize::from(r.byte()?), count)
        };
        let start = out.len().checked_sub(back).ok_or(PrsError::BadOffset)?;
        if out.len() + count > max_output {
            return Err(PrsError::TooLarge);
        }
        // Byte by byte: the copied range may run into bytes this copy is writing.
        for i in 0..count {
            out.push(out[start + i]);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Control bits 1,1,1 (literals a b c), 0,0 + 0,1 (short copy of 3 from 3 back), 0 then (next control byte) 1:
    // a long copy whose zero offset ends the data.
    const ABCABC: [u8; 8] = [0x47, b'a', b'b', b'c', 0xFD, 0x01, 0x00, 0x00];

    #[test]
    fn literals_short_copy_and_stop() {
        assert_eq!(decompress(&ABCABC, 100).unwrap(), b"abcabc");
        assert_eq!(
            decompress(&ABCABC[..5], 100).unwrap(),
            b"abcabc",
            "no stop opcode"
        );
        assert_eq!(decompress(&[], 100).unwrap(), b"");
    }

    #[test]
    fn long_copies_overlap_and_extend() {
        // 1 (literal x), 0,1 (long: 0xFFF9 = offset -1, size 1+2 = 3), 0,1 (long: 0xFFF8 = offset -1, size from the
        // next byte: 4 + 1 = 5), 0,1 (stop).
        let data = [0b0101_0101, b'x', 0xF9, 0xFF, 0xF8, 0xFF, 4, 0, 0];
        assert_eq!(decompress(&data, 100).unwrap(), b"xxxxxxxxx");
    }

    #[test]
    fn bad_input_is_an_error_not_a_panic() {
        assert_eq!(
            decompress(&[0b101, b'a', 0xF9], 100),
            Err(PrsError::Truncated),
            "long copy missing its second byte"
        );
        assert_eq!(
            decompress(&ABCABC[..4], 100).unwrap(),
            b"abc",
            "bytes ran out between opcodes"
        );
        assert_eq!(
            decompress(&[0x00, 0xFF], 100),
            Err(PrsError::BadOffset),
            "copy from before the start"
        );
        assert_eq!(decompress(&ABCABC, 5), Err(PrsError::TooLarge));
        // Deterministic sweep (xorshift) over junk.
        let mut x: u32 = 0x9E37_79B9;
        for len in 0..64 {
            let junk: Vec<u8> = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    x as u8
                })
                .collect();
            let _ = decompress(&junk, 4096);
        }
    }
}
