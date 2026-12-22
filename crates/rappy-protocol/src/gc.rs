//! GameCube (V3) login-stage messages.
//! Layouts: docs/research/PROTOCOL_FLOW_CATALOG.md §3 (Rappy client-verified + newserv + Sylverant).

use crate::header::{HEADER_LEN, Header};

/// Copyright the client `strcmp`s in 0x17 / 0x91 / 0x9B before enabling encryption.
pub const PORT_MAP_COPYRIGHT: &str = "DreamCast Port Map. Copyright SEGA Enterprises. 1999";
/// Copyright for 0x02 (ship / non-initial sessions).
pub const LOBBY_COPYRIGHT: &str = "DreamCast Lobby Server. Copyright SEGA Enterprises. 1999";

pub const CMD_LOBBY_INIT: u8 = 0x02;
pub const CMD_SECURITY: u8 = 0x04;
pub const CMD_LOGOUT: u8 = 0x05;
pub const CMD_LOGIN_INIT: u8 = 0x17;
pub const CMD_PING: u8 = 0x1D;
/// C→S, header only: the client's answer to 0xB1 server time (newserv `CommandFormats.hh` 99). Nothing to do.
pub const CMD_SERVER_TIME_ACCEPTED: u8 = 0x99;
pub const CMD_REQUEST_PLAYER_DATA: u8 = 0x95;
pub const CMD_SAVE_INFO: u8 = 0x96;
pub const CMD_ENABLE_SAVE: u8 = 0x97;
pub const CMD_LICENSE_RESULT: u8 = 0x9A;
pub const CMD_LOGIN: u8 = 0x9E;
pub const CMD_SERVER_TIME: u8 = 0xB1;
pub const CMD_VERIFY_LICENSE: u8 = 0xDB;

/// 0x9E payload sizes: base (total 0xEC) and with the meet-user extension (total 0x150).
pub const LOGIN_PAYLOAD: usize = 0xE8;
pub const LOGIN_EXTENDED_PAYLOAD: usize = 0x14C;

/// Total size of 0x02 / 0x17: header + copyright[0x40] + server_key + client_key.
pub const SERVER_INIT_LEN: usize = 0x4C;
/// Payload size of 0xDB (total 0xE0).
pub const VERIFY_LICENSE_PAYLOAD: usize = 0xDC;

/// Plaintext server-init packet. Server encrypts with `server_key`, decrypts with `client_key`.
pub fn server_init(
    command: u8,
    copyright: &str,
    server_key: u32,
    client_key: u32,
) -> [u8; SERVER_INIT_LEN] {
    let mut p = [0u8; SERVER_INIT_LEN];
    p[..HEADER_LEN].copy_from_slice(
        &Header {
            command,
            flags: 0,
            size: SERVER_INIT_LEN as u16,
        }
        .encode(),
    );
    let text = copyright.as_bytes();
    p[HEADER_LEN..HEADER_LEN + text.len()].copy_from_slice(text);
    p[0x44..0x48].copy_from_slice(&server_key.to_le_bytes());
    p[0x48..0x4C].copy_from_slice(&client_key.to_le_bytes());
    p
}

/// Header-only command whose meaning rides in `flags` (e.g. 0x9A result codes).
pub fn header_only(command: u8, flags: u8) -> [u8; HEADER_LEN] {
    Header {
        command,
        flags,
        size: HEADER_LEN as u16,
    }
    .encode()
}

/// 0x9A result codes (newserv `CommandFormats.hh` 9A; Sylverant `LOGIN_DB_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum LicenseResult {
    Ok = 0x00,
    BadAccessKey = 0x03,
    BadSerial = 0x04,
    ConnectionError = 0x0E,
    Suspended = 0x0F,
}

/// Fields of 0xDB the server uses. Other fields are ignored for now
/// (password: newserv checks it only when one is set; Sylverant never does).
#[derive(PartialEq, Eq)]
pub struct VerifyLicense {
    pub serial: String,
    pub access_key: String,
    pub sub_version: u32,
}

impl core::fmt::Debug for VerifyLicense {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VerifyLicense")
            .field("serial", &"<redacted>")
            .field("access_key", &"<redacted>")
            .field("sub_version", &format_args!("{:#04x}", self.sub_version))
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    WrongLength {
        expected: usize,
        got: usize,
    },
    InvalidCharacter(crate::gc_char::InvalidCharacter),
    /// A count field is larger than the packet allows.
    TooMany {
        max: usize,
        got: usize,
    },
}

impl core::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::WrongLength { expected, got } => {
                write!(
                    f,
                    "wrong payload length: expected {expected:#x}, got {got:#x}"
                )
            }
            Self::InvalidCharacter(e) => write!(f, "invalid character data: {e:?}"),
            Self::TooMany { max, got } => write!(f, "count {got} is over the limit of {max}"),
        }
    }
}

impl std::error::Error for DecodeError {}

impl VerifyLicense {
    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        if payload.len() != VERIFY_LICENSE_PAYLOAD {
            return Err(DecodeError::WrongLength {
                expected: VERIFY_LICENSE_PAYLOAD,
                got: payload.len(),
            });
        }
        Ok(Self {
            serial: c_string(&payload[0x20..0x30]),
            access_key: c_string(&payload[0x30..0x40]),
            sub_version: u32::from_le_bytes(payload[0x48..0x4C].try_into().expect("4 bytes")),
        })
    }

    /// Test/simulator helper: the client-side encoding of 0xDB (header included).
    pub fn encode(&self) -> Vec<u8> {
        const LEN: usize = HEADER_LEN + VERIFY_LICENSE_PAYLOAD;
        let mut p = vec![0u8; LEN];
        p[..HEADER_LEN].copy_from_slice(
            &Header {
                command: CMD_VERIFY_LICENSE,
                flags: 0,
                size: LEN as u16,
            }
            .encode(),
        );
        put(&mut p[HEADER_LEN + 0x20..HEADER_LEN + 0x30], &self.serial);
        put(
            &mut p[HEADER_LEN + 0x30..HEADER_LEN + 0x40],
            &self.access_key,
        );
        p[HEADER_LEN + 0x48..HEADER_LEN + 0x4C].copy_from_slice(&self.sub_version.to_le_bytes());
        p
    }
}

/// Fields of 0x9E the server uses. Offsets (payload-relative) from Rappy's client-verified `TSendLogin`
/// (`analysis/network-protocol/login-packets.md`) = newserv `C_Login_PC_GC_9E`.
#[derive(PartialEq, Eq)]
pub struct Login {
    pub serial: String,
    pub access_key: String,
    pub sub_version: u32,
    pub language: u8,
    /// 0x20 opaque bytes the client keeps and echoes (the server set them in a previous 0x04).
    pub client_config: [u8; 0x20],
    /// "Meet user" (the 0x14C form after a 0x41 search result): first lobby reference (menu id, item id).
    pub meet: Option<(u32, u32)>,
}

impl core::fmt::Debug for Login {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Login")
            .field("serial", &"<redacted>")
            .field("access_key", &"<redacted>")
            .field("sub_version", &format_args!("{:#04x}", self.sub_version))
            .field("language", &self.language)
            .finish_non_exhaustive()
    }
}

impl Login {
    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        if payload.len() != LOGIN_PAYLOAD && payload.len() != LOGIN_EXTENDED_PAYLOAD {
            return Err(DecodeError::WrongLength {
                expected: LOGIN_PAYLOAD,
                got: payload.len(),
            });
        }
        Ok(Self {
            serial: c_string(&payload[0x38..0x48]),
            access_key: c_string(&payload[0x48..0x58]),
            sub_version: u32::from_le_bytes(payload[0x10..0x14].try_into().expect("4 bytes")),
            language: payload[0x15],
            client_config: payload[0xC8..0xE8].try_into().expect("0x20 bytes"),
            // newserv `C_LoginExtended_GC_9E`: the meet-user extension starts at 0xE8 with lobby_refs[0].
            meet: (payload.len() == LOGIN_EXTENDED_PAYLOAD).then(|| {
                let u =
                    |o: usize| u32::from_le_bytes(payload[o..o + 4].try_into().expect("4 bytes"));
                (u(0xE8), u(0xEC))
            }),
        })
    }

    /// Test/simulator helper: the client-side encoding of a 0x9E (header included); the 0x14C form if `meet` is set.
    pub fn encode(&self) -> Vec<u8> {
        let mut payload = vec![0u8; LOGIN_PAYLOAD];
        if let Some((menu, item)) = self.meet {
            payload.resize(LOGIN_EXTENDED_PAYLOAD, 0);
            payload[0xE8..0xEC].copy_from_slice(&menu.to_le_bytes());
            payload[0xEC..0xF0].copy_from_slice(&item.to_le_bytes());
            payload[0x14] = 1; // is_extended
        }
        payload[0x10..0x14].copy_from_slice(&self.sub_version.to_le_bytes());
        payload[0x15] = self.language;
        put(&mut payload[0x38..0x48], &self.serial);
        put(&mut payload[0x48..0x58], &self.access_key);
        payload[0xC8..0xE8].copy_from_slice(&self.client_config);
        crate::header::packet(CMD_LOGIN, 0, &payload)
    }
}

/// 0x04 "security data" (total 0x2C): flags 0 = success; player tag, guild card number, client config.
pub fn security(guild_card: u32, client_config: &[u8; 0x20]) -> Vec<u8> {
    let mut payload = [0u8; 0x28];
    payload[0..4].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    payload[4..8].copy_from_slice(&guild_card.to_le_bytes());
    payload[8..].copy_from_slice(client_config);
    crate::header::packet(CMD_SECURITY, 0, &payload)
}

/// 0x04 failure codes (newserv `CommandFormats.hh` 04): sent header-only in `flags`.
pub const LOGIN_ERROR_ALREADY_LOGGED_IN: u8 = 0x02;
/// 0x04 refusals for a 0x9E that carries the licence (newserv `on_9D_9E`): wrong access key, no such (or banned) account.
pub const LOGIN_ERROR_BAD_ACCESS_KEY: u8 = 0x03;
pub const LOGIN_ERROR_NO_ACCOUNT: u8 = 0x04;

/// 0x97 with flag 1: tells the client to save normally. Flag 0 would make the client report improperly saved data
/// and **delete the character's items** (newserv `CommandFormats.hh` 97), so no other flag is offered.
/// Send at most once per session (PC shows a damage warning on repeats).
pub fn enable_save() -> [u8; HEADER_LEN] {
    header_only(CMD_ENABLE_SAVE, 1)
}

/// 0xB1 server time, e.g. `"2026:12:20: 15:36:42.000"`. The client parses only H:M:S.
pub fn server_time(text: &str) -> Vec<u8> {
    let mut payload = [0u8; 0x19];
    put(&mut payload[..0x18], text);
    crate::header::packet(CMD_SERVER_TIME, 0, &payload)
}

/// Bytes up to the first NUL; non-printable-ASCII bytes are kept as U+FFFD so they never match a stored value.
fn c_string(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    field[..end]
        .iter()
        .map(|&b| {
            if b.is_ascii_graphic() {
                b as char
            } else {
                '\u{FFFD}'
            }
        })
        .collect()
}

fn put(field: &mut [u8], s: &str) {
    let n = s.len().min(field.len());
    field[..n].copy_from_slice(&s.as_bytes()[..n]);
}

/// GC serial numbers travel as up to 8 hex digits (newserv `on_DB_GC`: `stoul(serial, 16)`). Zero is invalid.
pub fn parse_gc_serial(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 8 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(s, 16).ok().filter(|&n| n != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_init_layout() {
        let p = server_init(CMD_LOGIN_INIT, PORT_MAP_COPYRIGHT, 0x1122_3344, 0x5566_7788);
        assert_eq!(&p[..4], &[0x17, 0, 0x4C, 0]);
        assert_eq!(
            &p[4..4 + PORT_MAP_COPYRIGHT.len()],
            PORT_MAP_COPYRIGHT.as_bytes()
        );
        assert!(
            p[4 + PORT_MAP_COPYRIGHT.len()..0x44]
                .iter()
                .all(|&b| b == 0)
        );
        assert_eq!(&p[0x44..0x48], &[0x44, 0x33, 0x22, 0x11]);
        assert_eq!(&p[0x48..0x4C], &[0x88, 0x77, 0x66, 0x55]);
    }

    #[test]
    fn verify_license_round_trip_and_length_check() {
        let v = VerifyLicense {
            serial: "0A1B2C3D".into(),
            access_key: "abcdefghijkl".into(),
            sub_version: 0x36,
        };
        let wire = v.encode();
        assert_eq!(wire.len(), 0xE0);
        assert_eq!(VerifyLicense::decode(&wire[4..]).unwrap(), v);
        assert!(VerifyLicense::decode(&wire[4..0x40]).is_err());
        assert!(!format!("{v:?}").contains("abcdefghijkl"));
    }

    #[test]
    fn unterminated_and_non_ascii_fields_do_not_panic() {
        let mut payload = [0xFFu8; VERIFY_LICENSE_PAYLOAD];
        payload[0x48..0x4C].copy_from_slice(&0x36u32.to_le_bytes());
        let v = VerifyLicense::decode(&payload).unwrap();
        assert_eq!(v.serial.chars().count(), 16);
        assert_eq!(parse_gc_serial(&v.serial), None);
    }

    #[test]
    fn login_round_trip_and_sizes() {
        let l = Login {
            serial: "0A1B2C3D".into(),
            access_key: "123456789012".into(),
            sub_version: 0x36,
            language: 1,
            client_config: [7; 0x20],
            meet: None,
        };
        let wire = l.encode();
        assert_eq!(&wire[..4], &[0x9E, 0, 0xEC, 0]);
        assert_eq!(Login::decode(&wire[4..]).unwrap(), l);
        let meet = Login {
            meet: Some((0x3300_0033, 4)),
            ..l
        };
        let ext = meet.encode();
        assert_eq!(&ext[..4], &[0x9E, 0, 0x50, 0x01]);
        assert_eq!(Login::decode(&ext[4..]).unwrap(), meet);
        assert!(Login::decode(&ext[4..0x100]).is_err());
        let l = meet;
        assert!(!format!("{l:?}").contains("123456789012"));
    }

    #[test]
    fn security_and_time_layouts() {
        let p = security(0x1234_5678, &[0xAB; 0x20]);
        assert_eq!(
            &p[..12],
            &[0x04, 0, 0x2C, 0, 0, 0, 1, 0, 0x78, 0x56, 0x34, 0x12]
        );
        assert_eq!(&p[12..], &[0xAB; 0x20]);
        let t = server_time("2026:12:20: 15:36:42.000");
        assert_eq!(&t[..4], &[0xB1, 0, 0x20, 0]);
        assert_eq!(&t[4..28], b"2026:12:20: 15:36:42.000");
        assert_eq!(enable_save(), [0x97, 1, 4, 0]);
    }

    #[test]
    fn serial_parsing() {
        assert_eq!(parse_gc_serial("0A1B2C3D"), Some(0x0A1B_2C3D));
        assert_eq!(parse_gc_serial("ff"), Some(0xFF));
        for bad in ["", "0", "00000000", "123456789", "12g4", "-1", "+1"] {
            assert_eq!(parse_gc_serial(bad), None, "{bad}");
        }
    }
}
