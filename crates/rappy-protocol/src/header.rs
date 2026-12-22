//! DC/GC packet header: `{u8 command, u8 flags, u16 size LE}`, size includes the header.
//! (PC v2 and BB use different layouts and get their own types.)

pub const HEADER_LEN: usize = 4;
/// Largest packet the GC client can buffer (`union packet`, 0x7C00).
pub const MAX_PACKET: u16 = 0x7C00;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub command: u8,
    pub flags: u8,
    pub size: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderError {
    /// Declared size below the header, above the client buffer, or not 4-aligned.
    BadSize(u16),
}

impl core::fmt::Display for HeaderError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::BadSize(s) => write!(f, "invalid packet size {s:#06x}"),
        }
    }
}

impl std::error::Error for HeaderError {}

impl Header {
    pub fn encode(self) -> [u8; HEADER_LEN] {
        let s = self.size.to_le_bytes();
        [self.command, self.flags, s[0], s[1]]
    }

    /// Decode and validate. shortcut: rejects sizes that are not 4-aligned (see `cipher::V3Cipher::apply`).
    pub fn decode(b: [u8; HEADER_LEN]) -> Result<Self, HeaderError> {
        let size = u16::from_le_bytes([b[2], b[3]]);
        if (size as usize) < HEADER_LEN || size > MAX_PACKET || !size.is_multiple_of(4) {
            return Err(HeaderError::BadSize(size));
        }
        Ok(Self {
            command: b[0],
            flags: b[1],
            size,
        })
    }

    pub fn payload_len(self) -> usize {
        self.size as usize - HEADER_LEN
    }
}

/// Build a packet: header + payload, zero-padded to 4 bytes.
/// Panics if the result exceeds `MAX_PACKET` (callers build fixed-size server messages).
pub fn packet(command: u8, flags: u8, payload: &[u8]) -> Vec<u8> {
    let size = (HEADER_LEN + payload.len()).next_multiple_of(4);
    assert!(size <= MAX_PACKET as usize, "server packet too large");
    let mut p = Vec::with_capacity(size);
    p.extend_from_slice(
        &Header {
            command,
            flags,
            size: size as u16,
        }
        .encode(),
    );
    p.extend_from_slice(payload);
    p.resize(size, 0);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_bounds() {
        let h = Header {
            command: 0xDB,
            flags: 0,
            size: 0xE0,
        };
        assert_eq!(h.encode(), [0xDB, 0, 0xE0, 0]);
        assert_eq!(Header::decode(h.encode()).unwrap(), h);
        for bad in [0u16, 3, 6, 0x7C04, 0xFFFF] {
            let b = bad.to_le_bytes();
            assert!(Header::decode([1, 0, b[0], b[1]]).is_err(), "{bad:#x}");
        }
    }
}
