//! PSO V3 (GameCube) stream cipher.
//!
//! Provenance: algorithm as described by newserv `src/PSOEncryption.cc`
//! `PSOV3Encryption` (MIT, © 2026 Martin Michelsen, commit e37f12ab), written
//! independently in Rust. Known-answer values in the tests come from the Rappy
//! client's client-verified vectors (protocol facts, not code).

const STREAM_LEN: usize = 521;

pub struct V3Cipher {
    stream: [u32; STREAM_LEN],
    offset: usize,
}

impl V3Cipher {
    pub fn new(seed: u32) -> Self {
        let mut stream = [0u32; STREAM_LEN];
        let mut seed = seed;
        let mut basekey = 0u32;
        for word in stream.iter_mut().take(17) {
            for _ in 0..32 {
                seed = seed.wrapping_mul(0x5D58_8B65).wrapping_add(1);
                basekey = (basekey >> 1) | (seed & 0x8000_0000);
            }
            *word = basekey;
        }
        stream[16] = (stream[0] >> 9) ^ (stream[16] << 23) ^ stream[15];
        for i in 17..STREAM_LEN {
            stream[i] = stream[i - 1] ^ (stream[i - 17] << 23) ^ (stream[i - 16] >> 9);
        }
        let mut c = Self { stream, offset: 0 };
        for _ in 0..4 {
            c.update_stream();
        }
        c
    }

    fn update_stream(&mut self) {
        for z in 489..STREAM_LEN {
            self.stream[z - 489] ^= self.stream[z];
        }
        const PHASE2: usize = STREAM_LEN - 489;
        for z in PHASE2..STREAM_LEN {
            self.stream[z] ^= self.stream[z - PHASE2];
        }
        self.offset = 0;
    }

    pub fn next_word(&mut self) -> u32 {
        if self.offset == STREAM_LEN {
            self.update_stream();
        }
        let w = self.stream[self.offset];
        self.offset += 1;
        w
    }

    /// XOR `data` with the keystream, one little-endian word per 4 bytes.
    /// Encryption and decryption are the same operation.
    ///
    /// shortcut: requires `data.len() % 4 == 0` (every GC packet seen so far is
    /// 4-aligned); revisit if a client sends unaligned sizes.
    pub fn apply(&mut self, data: &mut [u8]) {
        assert!(
            data.len().is_multiple_of(4),
            "cipher input must be 4-aligned"
        );
        for word in data.as_chunks_mut::<4>().0 {
            let key = self.next_word().to_le_bytes();
            for (b, k) in word.iter_mut().zip(key) {
                *b ^= k;
            }
        }
    }
}

/// Cipher state is key material: never print it.
impl core::fmt::Debug for V3Cipher {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("V3Cipher(<redacted>)")
    }
}

/// PSO V2 (PC / Dreamcast v2) stream cipher; on GC it encrypts download quest files. Algorithm as described by newserv
/// `src/PSOEncryption.cc` `PSOV2Encryption` (MIT, commit e37f12ab), written independently in Rust.
pub struct V2Cipher {
    stream: [u32; V2_LEN + 1],
    offset: usize,
}

const V2_LEN: usize = 0x38;

impl V2Cipher {
    pub fn new(seed: u32) -> Self {
        let mut stream = [0u32; V2_LEN + 1];
        let (mut a, mut b) = (1u32, seed);
        stream[0x37] = b;
        for step in 1..=0x36usize {
            stream[step * 0x15 % 0x37] = a;
            let c = b.wrapping_sub(a);
            b = a;
            a = c;
        }
        let mut c = Self { stream, offset: 0 };
        for _ in 0..5 {
            c.update_stream();
        }
        c
    }

    fn update_stream(&mut self) {
        for z in 1..0x19 {
            self.stream[z] = self.stream[z].wrapping_sub(self.stream[z + 0x1F]);
        }
        for z in 0x19..V2_LEN {
            self.stream[z] = self.stream[z].wrapping_sub(self.stream[z - 0x18]);
        }
        self.offset = 1;
    }

    pub fn next_word(&mut self) -> u32 {
        if self.offset == V2_LEN {
            self.update_stream();
        }
        let w = self.stream[self.offset];
        self.offset += 1;
        w
    }

    /// XOR `data` with the keystream, one little-endian word per 4 bytes (encrypt = decrypt). `data.len()` must be
    /// a multiple of 4.
    pub fn apply(&mut self, data: &mut [u8]) {
        assert!(
            data.len().is_multiple_of(4),
            "cipher input must be 4-aligned"
        );
        for word in data.as_chunks_mut::<4>().0 {
            let key = self.next_word().to_le_bytes();
            for (b, k) in word.iter_mut().zip(key) {
                *b ^= k;
            }
        }
    }
}

/// Cipher state is key material: never print it.
impl core::fmt::Debug for V2Cipher {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("V2Cipher(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// newserv `PSOV2Encryption::single` gives the first keystream word in closed form, derived independently of
    /// the stream code: 0xC6DCAB76 * seed - 0x9E1977BA.
    #[test]
    fn v2_first_word_matches_the_closed_form() {
        for seed in [0u32, 1, 0x1234_5678, 0xDEAD_BEEF, u32::MAX] {
            let want = 0xC6DC_AB76u32.wrapping_mul(seed).wrapping_sub(0x9E19_77BA);
            assert_eq!(V2Cipher::new(seed).next_word(), want, "seed {seed:#x}");
        }
        let mut data = *b"0123456789abcdef";
        V2Cipher::new(7).apply(&mut data);
        assert_ne!(&data, b"0123456789abcdef");
        V2Cipher::new(7).apply(&mut data);
        assert_eq!(&data, b"0123456789abcdef", "symmetric");
        // Past the first stream refill (56 words) the words keep changing.
        let mut c = V2Cipher::new(1);
        let words: Vec<u32> = (0..120).map(|_| c.next_word()).collect();
        assert_ne!(words[0..55], words[55..110]);
    }

    /// (seed, keystream words at indexes 0, 1, 520, 521, 522).
    /// Source: Rappy client `crates/rappy-pso-protocol/src/crypt.rs` KATs (@68502ce),
    /// produced from a C harness of the client-verified algorithm. A match here means
    /// newserv's description and the GC binary agree (open question Q3).
    const KAT: [(u32, [u32; 5]); 3] = [
        (
            0x0000_0000,
            [0x273a199b, 0x475e3d06, 0x3568a34c, 0x2f07f4a6, 0x4e27e112],
        ),
        (
            0xdead_beef,
            [0x31718613, 0x4d47ec31, 0xcb3b093f, 0xe31b09fb, 0x68c1005e],
        ),
        (
            0xffff_ffff,
            [0x31e9f5c7, 0x813dd2d6, 0x5667a33d, 0x9fdd835f, 0x4bc19182],
        ),
    ];

    #[test]
    fn keystream_matches_gc_reference_vectors() {
        for (seed, expected) in KAT {
            let mut c = V3Cipher::new(seed);
            let words: Vec<u32> = (0..523).map(|_| c.next_word()).collect();
            let got = [words[0], words[1], words[520], words[521], words[522]];
            assert_eq!(got, expected, "seed {seed:#010x}");
        }
    }

    #[test]
    fn apply_matches_reference_ciphertext_and_round_trips() {
        // Rappy KAT: seed 0, plaintext bytes i*7+1 for i in 0..8.
        let plain: Vec<u8> = (0..8u8).map(|i| i * 7 + 1).collect();
        let mut data = plain.clone();
        V3Cipher::new(0).apply(&mut data);
        assert_eq!(data, [0x9a, 0x11, 0x35, 0x31, 0x1b, 0x19, 0x75, 0x75]);
        V3Cipher::new(0).apply(&mut data);
        assert_eq!(data, plain);
    }

    #[test]
    fn debug_is_redacted() {
        assert_eq!(format!("{:?}", V3Cipher::new(1)), "V3Cipher(<redacted>)");
    }
}
