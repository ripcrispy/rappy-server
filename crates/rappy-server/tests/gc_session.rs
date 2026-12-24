//! Simulated GameCube Plus clients against the real listener.
//! The simulator follows the client side documented in docs/research/PROTOCOL_FLOW_CATALOG.md §3
//! (recv cipher ← server_key @+0x44, send cipher ← client_key @+0x48).

use rappy_protocol::cipher::V3Cipher;
use rappy_protocol::gc::{self, Login, VerifyLicense};
use rappy_protocol::gc_game::{self, CreateGame, GAME_MENU_ID, VARIATION_COUNTS};
use rappy_protocol::gc_lobby::{self, LOBBY_MENU_ID};
use rappy_protocol::gc_quest;
use rappy_protocol::header::{Header, packet};
use rappy_server::{characters, db, gc as gc_server, identity, moderation, motd, ship};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const PLUS: u32 = gc_server::GC_PLUS_US;
/// (account, serial, access key) enrolled on every test server.
const ALICE: (&str, &str, &str) = ("alice", "0A1B2C3D", "123456789012");
const BOB: (&str, &str, &str) = ("bob", "00C0FFEE", "210987654321");
const CARL: (&str, &str, &str) = ("carl", "12345678", "111122223333");

struct Server {
    addr: std::net::SocketAddr,
    /// The ship port (0x02 greeting, licence in 0x9E).
    ship_addr: std::net::SocketAddr,
    db: gc_server::Db,
    ship: ship::ShipHandle,
    _dir: tempfile::TempDir,
}

async fn start() -> Server {
    start_with(gc_server::IpLimits::default()).await
}

async fn start_with(limits: gc_server::IpLimits) -> Server {
    start_full(limits, Vec::new()).await
}

async fn start_full(
    limits: gc_server::IpLimits,
    information: Vec<rappy_server::config::InformationEntry>,
) -> Server {
    let dir = tempfile::tempdir().unwrap();
    let conn = db::open(&dir.path().join("t.sqlite3")).unwrap();
    for (name, serial, key) in [ALICE, BOB, CARL] {
        identity::create_account(&conn, name).unwrap();
        let serial = gc::parse_gc_serial(serial).unwrap();
        identity::add_gc_license(&conn, name, serial, key).unwrap();
    }
    let db = Arc::new(Mutex::new(conn));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let ship_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ship_addr = ship_listener.local_addr().unwrap();
    let ship: ship::ShipHandle = Default::default();
    ship.lock().unwrap().information = information;
    tokio::spawn(gc_server::serve(
        listener,
        Some(ship_listener),
        db.clone(),
        ship.clone(),
        limits,
    ));
    tokio::spawn(moderation::enforce(
        db.clone(),
        ship.clone(),
        Duration::from_millis(100),
    ));
    Server {
        addr,
        ship_addr,
        db,
        ship,
        _dir: dir,
    }
}

struct Client {
    sock: TcpStream,
    send: V3Cipher,
    recv: V3Cipher,
}

/// Connect, read the plaintext 0x17 and check it the way the client does (copyright gate).
async fn connect(addr: std::net::SocketAddr) -> Client {
    connect_greeted(addr, 0x17, gc::PORT_MAP_COPYRIGHT).await
}

/// Connect to the ship port: plaintext 0x02 with the lobby-server copyright, then the same ciphers.
async fn connect_ship(addr: std::net::SocketAddr) -> Client {
    connect_greeted(addr, 0x02, gc::LOBBY_COPYRIGHT).await
}

async fn connect_greeted(addr: std::net::SocketAddr, command: u8, expected: &str) -> Client {
    let mut sock = TcpStream::connect(addr).await.unwrap();
    let mut init = [0u8; gc::SERVER_INIT_LEN];
    sock.read_exact(&mut init).await.unwrap();
    assert_eq!(&init[..4], &[command, 0x00, 0x4C, 0x00]);
    let copyright = &init[4..0x44];
    let end = copyright.iter().position(|&b| b == 0).unwrap();
    assert_eq!(&copyright[..end], expected.as_bytes());
    let server_key = u32::from_le_bytes(init[0x44..0x48].try_into().unwrap());
    let client_key = u32::from_le_bytes(init[0x48..0x4C].try_into().unwrap());
    Client {
        sock,
        send: V3Cipher::new(client_key),
        recv: V3Cipher::new(server_key),
    }
}

/// A 0x61 whose character name is `name` (the rest of the character is zeros).
fn player_data(name: &str) -> Vec<u8> {
    let mut payload = vec![0u8; 0x678];
    payload[0x370..0x370 + name.len()].copy_from_slice(name.as_bytes());
    packet(gc_lobby::CMD_PLAYER_DATA, 3, &payload)
}

impl Client {
    async fn send(&mut self, packet: &[u8]) {
        let mut buf = packet.to_vec();
        self.send.apply(&mut buf);
        self.sock.write_all(&buf).await.unwrap();
    }

    async fn recv(&mut self) -> (Header, Vec<u8>) {
        let mut h = [0u8; 4];
        tokio::time::timeout(Duration::from_secs(5), self.sock.read_exact(&mut h))
            .await
            .unwrap()
            .unwrap();
        self.recv.apply(&mut h);
        let h = Header::decode(h).unwrap();
        let mut body = vec![0u8; h.payload_len()];
        self.sock.read_exact(&mut body).await.unwrap();
        self.recv.apply(&mut body);
        (h, body)
    }

    async fn verify(&mut self, serial: &str, key: &str, sub_version: u32) -> Header {
        let req = VerifyLicense {
            serial: serial.into(),
            access_key: key.into(),
            sub_version,
        };
        self.send(&req.encode()).await;
        self.recv().await.0
    }

    async fn login_9e(&mut self, serial: &str, key: &str) {
        self.login_9e_meet(serial, key, None).await;
    }

    async fn login_9e_meet(&mut self, serial: &str, key: &str, meet: Option<(u32, u32)>) {
        self.login_9e_with(serial, key, meet, 1).await;
    }

    async fn login_9e_with(
        &mut self,
        serial: &str,
        key: &str,
        meet: Option<(u32, u32)>,
        language: u8,
    ) {
        let l = Login {
            serial: serial.into(),
            access_key: key.into(),
            sub_version: PLUS,
            language,
            client_config: [0; 0x20],
            meet,
        };
        self.send(&l.encode()).await;
    }

    /// Full login up to and including 0x04 + 0x95. Returns the guild card number.
    async fn log_in(&mut self, (_, serial, key): (&str, &str, &str)) -> u32 {
        assert_eq!(self.verify(serial, key, PLUS).await.flags, 0);
        self.login_9e(serial, key).await;
        let (h, body) = self.recv().await;
        assert_eq!((h.command, h.flags, h.size), (0x04, 0, 0x2C));
        assert_eq!(&body[..4], &[0, 0, 1, 0], "player tag");
        let (h, _) = self.recv().await;
        assert_eq!((h.command, h.size), (0x95, 4));
        u32::from_le_bytes(body[4..8].try_into().unwrap())
    }

    /// Send 0x61, pick "Go to lobby" from the main menu and read 0x83 + 0x67. Returns (my client id, player count)
    /// from the 0x67.
    async fn enter_lobby(&mut self, name: &str) -> (u8, u8) {
        self.enter_lobby_with(&player_data(name)).await
    }

    async fn enter_lobby_with(&mut self, player_data: &[u8]) -> (u8, u8) {
        self.send(player_data).await;
        self.expect_main_menu().await;
        self.send(&menu_select(
            gc_game::MAIN_MENU_ID,
            gc_game::MAIN_GO_TO_LOBBY,
        ))
        .await;
        let (h, _) = self.recv().await;
        assert_eq!((h.command, h.flags, h.size), (0x83, 15, 0xC4));
        let (h, body) = self.recv().await;
        assert_eq!((h.command, h.size), (0x67, 0x32E0));
        (body[0], h.flags)
    }

    /// The default main menu (no Information entries configured).
    async fn expect_main_menu(&mut self) {
        let items: Vec<u32> = self
            .expect_menu(gc_game::MAIN_MENU_ID)
            .await
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(
            items,
            [
                gc_game::MAIN_GO_TO_LOBBY,
                gc_game::MAIN_DISCONNECT,
                gc_game::MAIN_CLEAR_LICENSE
            ]
        );
    }

    /// Read a 0x07 for `menu_id`; returns its items as (item id, name).
    async fn expect_menu(&mut self, menu_id: u32) -> Vec<(u32, String)> {
        let (h, body) = self.recv().await;
        assert_eq!((h.command, h.size), (0x07, 0x720));
        (1..=usize::from(h.flags))
            .map(|i| {
                let e = &body[i * 0x1C..(i + 1) * 0x1C];
                assert_eq!(u32::from_le_bytes(e[0..4].try_into().unwrap()), menu_id);
                let name = &e[0x0A..0x1A];
                let end = name.iter().position(|&b| b == 0).unwrap_or(16);
                (
                    u32::from_le_bytes(e[4..8].try_into().unwrap()),
                    String::from_utf8_lossy(&name[..end]).into_owned(),
                )
            })
            .collect()
    }

    /// Read a 0xD5 large message box and check its text.
    async fn expect_large_box(&mut self, contains: &str) {
        let (h, body) = self.recv().await;
        assert_eq!((h.command, h.size), (0xD5, 0x1004));
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains(contains), "{text:?} lacks {contains:?}");
    }

    /// The server must close the connection (read returns EOF) within a few seconds.
    async fn expect_closed(&mut self) {
        let mut b = [0u8; 1];
        let n = tokio::time::timeout(Duration::from_secs(5), self.sock.read(&mut b))
            .await
            .unwrap();
        assert!(
            matches!(n, Ok(0) | Err(_)),
            "server kept the connection open"
        );
    }

    /// Nothing arrives within 300 ms.
    async fn expect_silence(&mut self) {
        let mut b = [0u8; 1];
        assert!(
            tokio::time::timeout(Duration::from_millis(300), self.sock.read(&mut b))
                .await
                .is_err()
        );
    }
}

// --- stage 1: licence check -------------------------------------------------------------------------------

#[tokio::test]
async fn rejections_use_client_result_codes_and_close() {
    let s = start().await;
    let (_, serial, key) = ALICE;
    let cases = [
        (serial, "123456789013", PLUS, 0x03), // wrong access key
        ("DEADBEEF", key, PLUS, 0x04),        // unknown serial
        ("not-hex", key, PLUS, 0x04),         // malformed serial
        (serial, key, 0x31, 0x0E),            // GC Ep I&II US 1.0: not this profile yet
    ];
    for (serial, key, sub_version, code) in cases {
        let mut c = connect(s.addr).await;
        let h = c.verify(serial, key, sub_version).await;
        assert_eq!(
            (h.command, h.flags),
            (0x9A, code),
            "{serial} {sub_version:#x}"
        );
        c.expect_closed().await;
    }

    identity::set_account_status(&s.db.lock().unwrap(), "alice", "suspended").unwrap();
    let mut c = connect(s.addr).await;
    assert_eq!(c.verify(serial, key, PLUS).await.flags, 0x0F);
    c.expect_closed().await;
}

#[tokio::test]
async fn serials_are_case_insensitive_hex() {
    let s = start().await;
    let h = connect(s.addr)
        .await
        .verify("0a1b2c3d", ALICE.2, PLUS)
        .await;
    assert_eq!(h.flags, 0x00);
}

#[tokio::test]
async fn malformed_first_packet_closes_without_crashing_server() {
    let s = start().await;
    let bad: [&[u8]; 4] = [
        &[0xDB, 0x00, 0x03, 0x00],             // size below header
        &[0x9E, 0x00, 0x04, 0x00],             // wrong command for this state
        &[0xDB, 0x00, 0x08, 0x00, 0, 0, 0, 0], // right command, truncated body
        &[0xDB, 0x00, 0x00, 0x10],             // valid-looking 0x1000-byte header, no body
    ];
    for p in bad {
        let mut c = connect(s.addr).await;
        c.send(p).await;
        c.expect_closed().await;
    }

    // Garbage that was never encrypted with the session key.
    let mut raw = TcpStream::connect(s.addr).await.unwrap();
    let mut init = [0u8; gc::SERVER_INIT_LEN];
    raw.read_exact(&mut init).await.unwrap();
    raw.write_all(&[0xFF; 64]).await.unwrap();
    let mut b = [0u8; 1];
    let n = tokio::time::timeout(Duration::from_secs(5), raw.read(&mut b))
        .await
        .unwrap();
    assert!(matches!(n, Ok(0) | Err(_)));

    // The listener still serves new clients.
    assert_eq!(
        connect(s.addr)
            .await
            .verify(ALICE.1, ALICE.2, PLUS)
            .await
            .flags,
        0x00
    );
}

// --- stage 2: login and lobby -------------------------------------------------------------------------------

#[tokio::test]
async fn two_clients_meet_move_and_leave() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    let gc_a = a.log_in(ALICE).await;
    assert_eq!(a.enter_lobby("ALICE").await, (0, 1));

    let mut b = connect(s.addr).await;
    let gc_b = b.log_in(BOB).await;
    assert_ne!(gc_a, gc_b);
    assert_eq!(b.enter_lobby("BOB").await, (1, 2));

    // A is told about B: one entry carrying B's guild card, client id and name.
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.flags, h.size), (0x68, 1, 0x32E0));
    assert_eq!(body[0], 0, "receiver id is A's own");
    let e = &body[0x0C..];
    assert_eq!(u32::from_le_bytes(e[4..8].try_into().unwrap()), gc_b);
    assert_eq!(&e[12..16], &[1, 0, 0, 0]);
    assert_eq!(&e[16..19], b"BOB");

    // Broadcast game command reaches B unchanged and is not echoed to A.
    let moved = packet(
        0x60,
        0,
        &[
            0x3E, 0x05, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
        ],
    );
    a.send(&moved).await;
    let (h, body) = b.recv().await;
    assert_eq!([&h.encode()[..], &body].concat(), moved);
    a.expect_silence().await;

    // Targeted command: only to the id in flags; an empty slot gets nothing.
    a.send(&packet(0x62, 1, &[0x06, 0x01, 0, 0])).await;
    assert_eq!(b.recv().await.0.command, 0x62);
    a.send(&packet(0x62, 7, &[0x06, 0x01, 0, 0])).await;
    b.expect_silence().await;

    // B disconnects: A gets 0x69 for client 1 and stays leader.
    drop(b);
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.flags), (0x69, 1));
    assert_eq!(&body[..2], &[1, 0]);

    // B can log in again (the online set was cleared) and lands in slot 1 again.
    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    assert_eq!(b.enter_lobby("BOB").await, (1, 2));
}

#[tokio::test]
async fn lobby_change_moves_the_player() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.enter_lobby("ALICE").await;
    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    b.enter_lobby("BOB").await;
    assert_eq!(a.recv().await.0.command, 0x68);

    let mut change = LOBBY_MENU_ID.to_le_bytes().to_vec();
    change.extend_from_slice(&5u32.to_le_bytes());
    b.send(&packet(0x84, 0, &change)).await;
    let (h, body) = b.recv().await;
    assert_eq!((h.command, h.flags), (0x67, 1));
    assert_eq!(
        (body[0], body[3]),
        (0, 4),
        "alone in lobby index 4 (item 5)"
    );
    assert_eq!(a.recv().await.0.command, 0x69);

    // Bad targets are ignored.
    let mut bad = LOBBY_MENU_ID.to_le_bytes().to_vec();
    bad.extend_from_slice(&16u32.to_le_bytes());
    b.send(&packet(0x84, 0, &bad)).await;
    b.expect_silence().await;
}

#[tokio::test]
async fn save_enable_once_and_server_time() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.send(&packet(0x96, 0, &[0; 8])).await;
    assert_eq!(
        a.recv().await.0.encode(),
        [0x97, 1, 4, 0],
        "flag 1 only: flag 0 deletes items"
    );
    a.send(&packet(0x96, 0, &[0; 8])).await;
    a.send(&gc::header_only(0xB1, 0)).await;
    let (h, body) = a.recv().await;
    assert_eq!(
        (h.command, h.size),
        (0xB1, 0x20),
        "no second 0x97 before the time reply"
    );
    assert_eq!(&body[4..6], b":1", "YYYY:MM:DD: HH:MM:SS");
}

#[tokio::test]
async fn second_session_for_same_licence_is_refused() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;

    let mut dup = connect(s.addr).await;
    assert_eq!(dup.verify(ALICE.1, ALICE.2, PLUS).await.flags, 0);
    dup.login_9e(ALICE.1, ALICE.2).await;
    assert_eq!(
        dup.recv().await.0.encode(),
        [0x04, 0x02, 4, 0],
        "already logged in"
    );
    dup.expect_closed().await;

    // The first session is unaffected.
    a.enter_lobby("ALICE").await;
}

#[tokio::test]
async fn login_must_repeat_the_checked_licence() {
    let s = start().await;
    let mut c = connect(s.addr).await;
    assert_eq!(c.verify(ALICE.1, ALICE.2, PLUS).await.flags, 0);
    c.login_9e(BOB.1, BOB.2).await; // valid licence, but not the one checked on this connection
    c.expect_closed().await;
}

#[tokio::test]
async fn malformed_player_data_closes_and_cleans_up() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.send(&packet(0x61, 3, &[0; 0x100])).await; // too short for V3 player data
    a.expect_closed().await;

    let mut again = connect(s.addr).await;
    again.log_in(ALICE).await; // not stuck "online"
}

// --- lobby chat -------------------------------------------------------------------------------------------------

fn chat_packet(text: &[u8]) -> Vec<u8> {
    let mut payload = vec![0u8; 8];
    payload.extend_from_slice(text);
    payload.push(0);
    packet(gc_lobby::CMD_CHAT, 0, &payload)
}

/// Two logged-in clients in lobby 1; A has already seen B's 0x68.
async fn pair(s: &Server) -> (Client, Client, u32) {
    let mut a = connect(s.addr).await;
    let gc_a = a.log_in(ALICE).await;
    a.enter_lobby("ALICE").await;
    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    b.enter_lobby("BOB").await;
    assert_eq!(a.recv().await.0.command, 0x68);
    (a, b, gc_a)
}

#[tokio::test]
async fn chat_reaches_everyone_in_the_lobby_including_the_speaker() {
    let s = start().await;
    let (mut a, mut b, gc_a) = pair(&s).await;
    a.send(&chat_packet(b"\tEhello")).await;
    for c in [&mut a, &mut b] {
        let (h, body) = c.recv().await;
        assert_eq!((h.command, h.size), (0x06, 0x20C));
        assert_eq!(
            u32::from_le_bytes(body[4..8].try_into().unwrap()),
            gc_a,
            "sender's guild card"
        );
        assert_eq!(&body[8..22], b"ALICE\t\tEhello\0");
    }

    // After B moves to another lobby it no longer hears A.
    let mut change = LOBBY_MENU_ID.to_le_bytes().to_vec();
    change.extend_from_slice(&2u32.to_le_bytes());
    b.send(&packet(0x84, 0, &change)).await;
    assert_eq!(b.recv().await.0.command, 0x67);
    assert_eq!(a.recv().await.0.command, 0x69);
    a.send(&chat_packet(b"\tEanyone?")).await;
    assert_eq!(a.recv().await.0.command, 0x06);
    b.expect_silence().await;
}

#[tokio::test]
async fn chat_is_rate_limited() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    for i in 0..8u8 {
        a.send(&chat_packet(&[b'\t', b'E', b'0' + i])).await;
    }
    for i in 0..5u8 {
        let (h, body) = b.recv().await;
        assert_eq!(h.command, 0x06);
        assert_eq!(body[8 + 8], b'0' + i, "first five lines delivered in order");
    }
    b.expect_silence().await;
}

#[tokio::test]
async fn chat_outside_a_lobby_is_ignored_and_malformed_chat_closes() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.send(&chat_packet(b"\tEtoo early")).await;
    a.expect_silence().await;
    a.enter_lobby("ALICE").await;

    a.send(&packet(0x06, 0, &[0; 4])).await; // shorter than the 8-byte chat header
    a.expect_closed().await;
}

// --- games ------------------------------------------------------------------------------------------------------

fn create_game(name: &[u8], password: &[u8], difficulty: u8, episode: u8) -> Vec<u8> {
    CreateGame {
        name: name.to_vec(),
        password: password.to_vec(),
        difficulty,
        battle: 0,
        challenge: 0,
        episode,
    }
    .encode()
}

fn menu_select(menu: u32, item: u32) -> Vec<u8> {
    let mut p = menu.to_le_bytes().to_vec();
    p.extend_from_slice(&item.to_le_bytes());
    packet(0x10, 0, &p)
}

fn select_game(game_id: u32, password: &[u8]) -> Vec<u8> {
    let mut p = GAME_MENU_ID.to_le_bytes().to_vec();
    p.extend_from_slice(&game_id.to_le_bytes());
    if password.is_empty() {
        return packet(0x10, 0, &p);
    }
    let mut pw = [0u8; 0x10];
    pw[..password.len()].copy_from_slice(password);
    p.extend_from_slice(&pw);
    packet(0x10, 2, &p)
}

fn lobby_change(item: u32) -> Vec<u8> {
    let mut p = LOBBY_MENU_ID.to_le_bytes().to_vec();
    p.extend_from_slice(&item.to_le_bytes());
    packet(0x84, 0, &p)
}

/// Read a 0x08 game list: (flags = game count, [(game id, name prefix, players, episode byte, flags byte)]).
async fn game_list(c: &mut Client) -> Vec<(u32, Vec<u8>, u8, u8, u8)> {
    c.send(&gc::header_only(0x08, 0)).await;
    let (h, body) = c.recv().await;
    assert_eq!((h.command, h.size), (0x08, 0x720));
    (0..h.flags as usize)
        .map(|i| {
            let e = &body[(i + 1) * 0x1C..(i + 2) * 0x1C];
            let name = e[0x0A..0x1A]
                .iter()
                .copied()
                .take_while(|&b| b != 0)
                .collect();
            (
                u32::from_le_bytes(e[4..8].try_into().unwrap()),
                name,
                e[9],
                e[0x1A],
                e[0x1B],
            )
        })
        .collect()
}

/// Send 0x6F and wait until the server has handled it (the 0x8A reply comes back in order on the same connection),
/// so another client's request cannot overtake it.
async fn done_loading(c: &mut Client) {
    c.send(&gc::header_only(0x6F, 0)).await;
    c.send(&gc::header_only(0x8A, 0)).await;
    loop {
        if c.recv().await.0.command == 0x8A {
            break;
        }
    }
}

async fn expect_message_box(c: &mut Client, contains: &str) {
    let (h, body) = c.recv().await;
    assert_eq!((h.command, h.size), (0x01, 0x20C));
    let text = String::from_utf8_lossy(&body[8..]);
    assert!(
        text.contains(contains),
        "message box {text:?} lacks {contains:?}"
    );
}

#[tokio::test]
async fn create_list_and_join_a_game() {
    let s = start().await;
    let (mut a, mut b, gc_a) = pair(&s).await;
    assert!(game_list(&mut a).await.is_empty());

    a.send(&create_game(b"hunt", b"", 1, 2)).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.flags, h.size), (0x64, 1, 0x114));
    assert_eq!(
        &body[0x100..0x104],
        &[0, 0, 1, 1],
        "client id 0, leader 0, udp off, difficulty 1"
    );
    assert_eq!(body[0x10C], 2, "episode II");
    assert_eq!(
        u32::from_le_bytes(body[0x84..0x88].try_into().unwrap()),
        gc_a,
        "slot 0 is A"
    );
    for (i, max) in VARIATION_COUNTS[1].iter().enumerate() {
        let v = u32::from_le_bytes(body[i * 4..i * 4 + 4].try_into().unwrap());
        assert!(v < *max, "variation {i} = {v} out of range");
    }
    assert_eq!(b.recv().await.0.command, 0x69, "lobby sees A leave");

    let games = game_list(&mut b).await;
    assert_eq!(games, vec![(1, b"hunt".to_vec(), 1, 0x41, 0x80)]);

    // A has not finished loading: joining is refused with a message box, B stays in the lobby.
    b.send(&select_game(1, b"")).await;
    expect_message_box(&mut b, "joining").await;

    done_loading(&mut a).await;
    b.send(&select_game(1, b"")).await;
    let (h, body) = b.recv().await;
    assert_eq!((h.command, h.flags), (0x64, 2));
    assert_eq!((body[0x100], body[0x101]), (1, 0), "B is client 1, A leads");
    assert_eq!(&body[0x90..0x95], b"ALICE");
    assert_eq!(&body[0xB0..0xB3], b"BOB");
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.flags, h.size), (0x65, 1, 0x32E0));
    assert_eq!(&body[0x0C + 12..0x0C + 19], &[1, 0, 0, 0, b'B', b'O', b'B']);

    // In the game: relay, chat and the game name work.
    let shot = packet(0x60, 0, &[0x46, 0x02, 0, 0, 9, 9, 9, 9]);
    a.send(&shot).await;
    let (h, body) = b.recv().await;
    assert_eq!([&h.encode()[..], &body].concat(), shot);
    b.send(&chat_packet(b"\tEready")).await;
    assert_eq!(a.recv().await.0.command, 0x06);
    assert_eq!(b.recv().await.0.command, 0x06);
    b.send(&gc::header_only(0x8A, 0)).await;
    let (h, body) = b.recv().await;
    assert_eq!((h.command, &body[..4]), (0x8A, &b"hunt"[..]));
}

#[tokio::test]
async fn leaving_a_game_returns_to_a_lobby_and_empty_games_wait() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    a.send(&create_game(b"hunt", b"pw", 0, 1)).await;
    assert_eq!(a.recv().await.0.command, 0x64);
    assert_eq!(b.recv().await.0.command, 0x69);
    done_loading(&mut a).await;

    b.send(&select_game(1, b"wrong")).await;
    expect_message_box(&mut b, "password").await;
    b.send(&select_game(1, b"pw")).await;
    assert_eq!(b.recv().await.0.command, 0x64);
    assert_eq!(a.recv().await.0.command, 0x65);
    done_loading(&mut b).await;

    // B leaves: A is told, B picks lobby 3 and loads it.
    let mut leave = player_data("BOB");
    leave[0] = 0x98;
    b.send(&leave).await;
    let (h, body) = a.recv().await;
    assert_eq!(
        (h.command, h.flags, body[1]),
        (0x66, 1, 0),
        "B left, A still leads"
    );
    b.send(&lobby_change(3)).await;
    let (h, body) = b.recv().await;
    assert_eq!((h.command, body[3]), (0x67, 2), "lobby index 2");

    // A disconnects: the game is still listed, empty, after those with players.
    drop(a);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut c = connect(s.addr).await;
    c.log_in(CARL).await;
    c.enter_lobby("CARL").await;
    c.send(&create_game(b"new", b"", 0, 1)).await;
    assert_eq!(c.recv().await.0.command, 0x64);
    let listed: Vec<_> = game_list(&mut b).await.iter().map(|g| (g.0, g.2)).collect();
    assert_eq!(listed, [(2, 1), (1, 0)]);
    let teams = s.ship.lock().unwrap().admin_snapshot().teams;
    assert!(teams[0].closes_in.is_some_and(|ms| ms > 29 * 60_000));
    assert_eq!(teams[1].closes_in, None);
}

#[tokio::test]
async fn invalid_games_are_refused_with_a_message() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.enter_lobby("ALICE").await;

    let invalid = CreateGame {
        name: b"b".to_vec(),
        password: vec![],
        difficulty: 0,
        battle: 0,
        challenge: 0,
        episode: 3,
    };
    a.send(&invalid.encode()).await;
    expect_message_box(&mut a, "Invalid").await;
    a.send(&create_game(b"", b"", 0, 1)).await;
    expect_message_box(&mut a, "name").await;
    a.send(&select_game(99, b"")).await;
    expect_message_box(&mut a, "no longer exists").await;

    // Still in the lobby: chat works.
    a.send(&chat_packet(b"\tEstill here")).await;
    assert_eq!(a.recv().await.0.command, 0x06);
}

#[tokio::test]
async fn games_hold_four_players() {
    let s = start().await;
    // Enrol two more licences on this server.
    {
        let conn = s.db.lock().unwrap();
        for (name, serial) in [("dan", 0x2222_0001u32), ("eve", 0x2222_0002)] {
            identity::create_account(&conn, name).unwrap();
            identity::add_gc_license(&conn, name, serial, "keykeykeykey").unwrap();
        }
    }
    let creds = [
        ALICE,
        BOB,
        CARL,
        ("dan", "22220001", "keykeykeykey"),
        ("eve", "22220002", "keykeykeykey"),
    ];
    let mut clients = Vec::new();
    for (i, cr) in creds.iter().enumerate() {
        let mut c = connect(s.addr).await;
        c.log_in(*cr).await;
        c.enter_lobby(cr.0).await;
        if i == 0 {
            c.send(&create_game(b"full", b"", 0, 1)).await;
            assert_eq!(c.recv().await.0.command, 0x64);
            done_loading(&mut c).await;
        } else {
            c.send(&select_game(1, b"")).await;
            // Lobby traffic (0x68/0x69 from earlier joiners leaving) may precede the answer.
            let answer = loop {
                let (h, body) = c.recv().await;
                if matches!(h.command, 0x64 | 0x01) {
                    break (h.command, body);
                }
            };
            if i < 4 {
                assert_eq!(answer.0, 0x64, "player {i} joins");
                done_loading(&mut c).await;
            } else {
                assert_eq!(answer.0, 0x01, "fifth player refused");
                assert!(String::from_utf8_lossy(&answer.1).contains("full"));
            }
        }
        clients.push(c);
    }
}

// --- game command validation ------------------------------------------------------------------------------------

/// One subcommand of `words` 4-byte words with the client-id field set, wrapped in `command`.
fn game_cmd(command: u8, flags: u8, sub: u8, words: u8, client: u16) -> Vec<u8> {
    let mut v = vec![0u8; usize::from(words) * 4];
    v[0] = sub;
    v[1] = words;
    v[2..4].copy_from_slice(&client.to_le_bytes());
    packet(command, flags, &v)
}

#[tokio::test]
async fn lobby_commands_must_be_the_senders_own_and_lobby_legal() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await; // A is client 0, B is client 1

    a.send(&game_cmd(0x60, 0, 0x3E, 6, 1)).await; // A pretends to move B
    a.send(&game_cmd(0x60, 0, 0x5F, 8, 0)).await; // box drop: game-only
    a.send(&game_cmd(0x60, 0, 0xC1, 2, 0)).await; // Blue Burst team invite: not GC
    b.expect_silence().await;

    let own = game_cmd(0x60, 0, 0x3E, 6, 0);
    a.send(&own).await;
    let (h, body) = b.recv().await;
    assert_eq!(
        [&h.encode()[..], &body].concat(),
        own,
        "A's own movement still goes through"
    );
}

#[tokio::test]
async fn sync_data_only_goes_privately_inside_games() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    a.send(&create_game(b"g", b"", 0, 1)).await;
    assert_eq!(a.recv().await.0.command, 0x64);
    assert_eq!(b.recv().await.0.command, 0x69);
    done_loading(&mut a).await;
    b.send(&select_game(1, b"")).await;
    assert_eq!(b.recv().await.0.command, 0x64);
    assert_eq!(a.recv().await.0.command, 0x65);

    a.send(&game_cmd(0x60, 0, 0x6B, 4, 0)).await; // sync data to everyone: refused
    b.expect_silence().await;
    let private = game_cmd(0x62, 1, 0x6B, 4, 0);
    a.send(&private).await;
    let (h, body) = b.recv().await;
    assert_eq!([&h.encode()[..], &body].concat(), private);
}

#[tokio::test]
async fn an_npc_cannot_take_a_players_slot() {
    let s = start().await;
    let (mut a, mut b, _c) = game_of_two(&s).await;
    let npc = |slot: u8, command: u8| {
        let mut p = game_cmd(0x60, 0, 0x69, 3, 0);
        p[4 + 6] = slot;
        p[4 + 8] = command;
        p
    };
    for command in [0, 3] {
        a.send(&npc(1, command)).await; // B's slot
        a.send(&npc(0, command)).await; // A's own
    }
    b.expect_silence().await;
    // A free slot, and "stop" (which does not use the slot), still go through.
    for allowed in [npc(2, 0), npc(3, 3), npc(1, 1)] {
        a.send(&allowed).await;
        let (h, body) = b.recv().await;
        assert_eq!([&h.encode()[..], &body].concat(), allowed);
    }
}

#[tokio::test]
async fn malformed_game_command_disconnects_the_sender_only() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    a.send(&packet(0x60, 0, &[0x3E, 9, 0, 0])).await; // claims 36 bytes, has 4
    a.expect_closed().await;
    let (h, _) = b.recv().await;
    assert_eq!((h.command, h.flags), (0x69, 0), "B sees A leave");
    b.send(&chat_packet(b"\tEstill fine")).await;
    assert_eq!(b.recv().await.0.command, 0x06);
}

// --- character data -----------------------------------------------------------------------------------------------

#[tokio::test]
async fn hostile_characters_reach_others_sanitised() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.enter_lobby("ALICE").await;

    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    let mut p = player_data("ABCDEFGHIJKLMNOP"); // 16-byte name
    let cd = 4; // character data starts right after the header
    p[cd + 0x3A0] = 200; // section id
    p[cd + 0x3A1] = 15; // NPC class
    p[cd + 0x3A8..cd + 0x3AA].copy_from_slice(&0xFFFFu16.to_le_bytes()); // costume
    p[cd + 0x10] = 0xEE; // garbage in item slot 0, but num_items is 0
    b.enter_lobby_with(&p).await;

    let (h, body) = a.recv().await;
    assert_eq!(h.command, 0x68);
    let e = &body[0x0C..0x0C + 0x43C];
    assert_eq!(
        &e[16..32],
        b"ABCDEFGHIJKL\0\0\0\0",
        "name cut after 12 bytes in the entry header"
    );
    let c = &e[0x20..];
    assert_eq!(&c[0x370..0x380], b"ABCDEFGHIJKL\0\0\0\0");
    assert_eq!(
        (c[0x3A0], c[0x3A1]),
        (0, 0),
        "section id and class replaced"
    );
    assert_eq!(u16::from_le_bytes([c[0x3A8], c[0x3A9]]), 0xFFFF % 0x12);
    assert_eq!(c[0x10], 0, "unused inventory slot cleared");
}

#[tokio::test]
async fn impossible_inventory_disconnects_before_anyone_sees_it() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.enter_lobby("ALICE").await;

    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    let mut p = player_data("BOB");
    p[4] = 31; // num_items beyond the 30-slot inventory
    b.send(&p).await;
    b.expect_closed().await;
    a.expect_silence().await;
}

// --- character persistence ------------------------------------------------------------------------------------------

#[tokio::test]
async fn characters_are_saved_on_join_and_updated_after_games() {
    let s = start().await;
    let saved = |who: &str| characters::list_for_account(&s.db.lock().unwrap(), who).unwrap();
    let (mut a, mut b, _) = pair(&s).await;
    let alice = saved("alice");
    assert_eq!(alice.len(), 1);
    assert_eq!((alice[0].name.as_str(), alice[0].level), ("ALICE", 1));

    a.send(&create_game(b"g", b"", 0, 1)).await;
    assert_eq!(a.recv().await.0.command, 0x64);
    assert_eq!(b.recv().await.0.command, 0x69);
    done_loading(&mut a).await;
    let mut leave = player_data("ALICE");
    leave[0] = 0x98;
    leave[4 + 0x364] = 41; // level 42 after the game
    a.send(&leave).await;
    a.send(&lobby_change(1)).await;
    assert_eq!(
        a.recv().await.0.command,
        0x67,
        "back in a lobby, so 0x98 was handled"
    );
    let alice = saved("alice");
    assert_eq!(
        (alice.len(), alice[0].level),
        (1, 42),
        "same character updated, not duplicated"
    );

    // A rejected character is never stored.
    let mut c = connect(s.addr).await;
    c.log_in(CARL).await;
    let mut bad = player_data("CARL");
    bad[4] = 31;
    c.send(&bad).await;
    c.expect_closed().await;
    assert!(saved("carl").is_empty());
}

// --- moderation -------------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_ban_disconnects_the_player_and_blocks_login_until_lifted() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    moderation::ban(&mut s.db.lock().unwrap(), "ops", "alice", None, "test").unwrap();
    expect_message_box(&mut a, "banned").await;
    a.expect_closed().await;
    assert_eq!(b.recv().await.0.command, 0x69, "B sees A leave");

    let mut again = connect(s.addr).await;
    assert_eq!(
        again.verify(ALICE.1, ALICE.2, PLUS).await.flags,
        0x0F,
        "suspended"
    );

    moderation::unban(&mut s.db.lock().unwrap(), "ops", "alice", "").unwrap();
    connect(s.addr).await.log_in(ALICE).await;
}

#[tokio::test]
async fn a_kick_disconnects_once() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    moderation::kick(&mut s.db.lock().unwrap(), "ops", "bob", "").unwrap();
    expect_message_box(&mut b, "moderator").await;
    b.expect_closed().await;
    assert_eq!(a.recv().await.0.command, 0x69);

    // The kick was consumed: B can come straight back and stays.
    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    b.enter_lobby("BOB").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    b.send(&chat_packet(b"\tEback")).await;
    assert_eq!(
        b.recv().await.0.command,
        0x06,
        "still connected after several enforcement ticks"
    );
}

#[tokio::test]
async fn muted_players_cannot_chat() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    moderation::mute(&mut s.db.lock().unwrap(), "ops", "bob", None, "spam").unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await; // a few enforcement ticks

    b.send(&chat_packet(b"\tEhello?")).await;
    expect_message_box(&mut b, "muted").await;
    b.send(&chat_packet(b"\tEhello??")).await;
    b.expect_silence().await; // told once
    a.expect_silence().await;

    moderation::unmute(&mut s.db.lock().unwrap(), "ops", "bob", "").unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    b.send(&chat_packet(b"\tEsorry")).await;
    assert_eq!(a.recv().await.0.command, 0x06);
}

#[tokio::test]
async fn a_mute_applies_from_the_moment_of_login() {
    let s = start().await;
    moderation::mute(
        &mut s.db.lock().unwrap(),
        "ops",
        "carl",
        Some(i64::MAX / 4),
        "",
    )
    .unwrap();
    let mut c = connect(s.addr).await;
    c.log_in(CARL).await;
    c.enter_lobby("CARL").await;
    c.send(&chat_packet(b"\tEfirst!")).await;
    expect_message_box(&mut c, "muted").await;
}

/// The server closes the connection without sending 0x17.
async fn expect_refused(addr: std::net::SocketAddr) {
    let mut sock = TcpStream::connect(addr).await.unwrap();
    let mut b = [0u8; 1];
    let n = tokio::time::timeout(Duration::from_secs(5), sock.read(&mut b))
        .await
        .expect("refused connection should close at once");
    assert!(matches!(n, Ok(0) | Err(_)), "got data instead of a close");
}

#[tokio::test]
async fn connections_per_ip_are_capped() {
    let s = start_with(gc_server::IpLimits {
        connections: 2,
        failed_logins: 5,
    })
    .await;
    let (_a, _b) = (connect(s.addr).await, connect(s.addr).await);
    expect_refused(s.addr).await;
}

#[tokio::test]
async fn repeated_failed_logins_lock_the_address_out() {
    let s = start_with(gc_server::IpLimits {
        connections: 8,
        failed_logins: 2,
    })
    .await;
    let (_, serial, _) = ALICE;
    for _ in 0..2 {
        let mut c = connect(s.addr).await;
        assert_eq!(c.verify(serial, "000000000000", PLUS).await.flags, 0x03);
        c.expect_closed().await;
    }
    // Even the right key is refused now: the address must wait for the refill.
    expect_refused(s.addr).await;
}

#[tokio::test]
async fn the_ship_port_takes_the_licence_from_0x9e() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.enter_lobby("ALICE").await;

    let mut b = connect_ship(s.ship_addr).await;
    let (_, serial, key) = BOB;
    b.login_9e(serial, key).await; // no 0xDB first
    let (h, body) = b.recv().await;
    assert_eq!((h.command, h.flags, h.size), (0x04, 0, 0x2C));
    assert_eq!(&body[4..8], &GC_BOB.to_le_bytes());
    assert_eq!(b.recv().await.0.command, 0x95);
    b.enter_lobby("BOB").await;
    assert_eq!(
        a.recv().await.0.command,
        0x68,
        "same ship as the login port"
    );

    let mut c = connect_ship(s.ship_addr).await;
    c.login_9e(serial, key).await;
    let (h, _) = c.recv().await;
    assert_eq!((h.command, h.flags), (0x04, 2), "one session per licence");
    c.expect_closed().await;
}

#[tokio::test]
async fn the_ship_port_refuses_bad_licences_with_0x04() {
    let s = start_with(gc_server::IpLimits {
        connections: 8,
        failed_logins: 2,
    })
    .await;
    let (_, serial, key) = CARL;
    for (serial, key, code) in [(serial, "000000000000", 3), ("0BADBEEF", key, 4)] {
        let mut c = connect_ship(s.ship_addr).await;
        c.login_9e(serial, key).await;
        let (h, _) = c.recv().await;
        assert_eq!((h.command, h.flags, h.size), (0x04, code, 4));
        c.expect_closed().await;
    }
    // The failed-login budget is shared with the login port.
    expect_refused(s.addr).await;
    expect_refused(s.ship_addr).await;
}

#[tokio::test]
async fn an_ip_ban_disconnects_matching_players_and_refuses_new_connections() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    let ban = |net: &str| {
        let net = net.parse().unwrap();
        moderation::ip_ban(&mut s.db.lock().unwrap(), "ops", net, None, "test").unwrap();
    };
    ban("192.0.2.0/24"); // someone else's network: nobody here is affected
    tokio::time::sleep(Duration::from_millis(300)).await;
    a.expect_silence().await;

    ban("127.0.0.0/8");
    for c in [&mut a, &mut b] {
        expect_message_box(c, "address has been banned").await;
        // Either may still get the other's 0x69 leave notice before its own connection closes.
        let mut rest = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), c.sock.read_to_end(&mut rest))
            .await
            .expect("disconnected")
            .ok();
    }
    expect_refused(s.addr).await;

    let net = "127.0.0.1/8".parse().unwrap(); // same network, any spelling
    moderation::ip_unban(&mut s.db.lock().unwrap(), "ops", net, "").unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    connect(s.addr).await.log_in(ALICE).await;
}

// --- main menu ------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_main_menu_comes_before_the_lobby() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.enter_lobby("ALICE").await;

    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    b.send(&player_data("BOB")).await;
    b.expect_main_menu().await;
    a.expect_silence().await; // B is not in the lobby yet

    let mut info = gc_game::MAIN_MENU_ID.to_le_bytes().to_vec();
    info.extend_from_slice(&gc_game::MAIN_GO_TO_LOBBY.to_le_bytes());
    b.send(&packet(0x09, 0, &info)).await;
    let (h, body) = b.recv().await;
    assert_eq!((h.command, h.size), (0x11, 0x20C));
    let text = String::from_utf8_lossy(&body[8..]);
    assert!(text.contains("2 players online\n0 games"), "{text:?}");

    b.send(&menu_select(gc_game::MAIN_MENU_ID, 0x1234)).await;
    b.expect_large_box("Incorrect menu item").await;
    b.send(&packet(0xD6, 0, &[])).await; // box closed: the menu comes back
    b.expect_main_menu().await;
    b.send(&select_game(1, b"")).await; // a game id from the main menu
    b.expect_large_box("Incorrect menu item").await;
    b.send(&menu_select(
        gc_game::MAIN_MENU_ID,
        gc_game::MAIN_INFORMATION,
    ))
    .await; // not offered: nothing configured
    b.expect_large_box("Incorrect menu item").await;

    b.send(&menu_select(
        gc_game::MAIN_MENU_ID,
        gc_game::MAIN_GO_TO_LOBBY,
    ))
    .await;
    assert_eq!(b.recv().await.0.command, 0x83);
    assert_eq!(b.recv().await.0.command, 0x67);
    assert_eq!(a.recv().await.0.command, 0x68, "A sees B arrive");
}

#[tokio::test]
async fn the_ship_counter_returns_to_the_main_menu() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    for command in [0xA0, 0xA1] {
        a.send(&packet(command, 0, &[0u8; 0x18])).await;
        let (h, body) = a.recv().await;
        assert_eq!((h.command, h.flags), (0x69, 0));
        assert_eq!(body, [0, 0, 1, 0], "own id, as newserv's self-leave notice");
        a.expect_main_menu().await;
        assert_eq!(b.recv().await.0.command, 0x69, "B sees A leave");
        a.send(&packet(command, 0, &[0u8; 0x18])).await; // from the menus: the main menu again
        a.expect_main_menu().await;
        a.send(&menu_select(
            gc_game::MAIN_MENU_ID,
            gc_game::MAIN_GO_TO_LOBBY,
        ))
        .await;
        assert_eq!(a.recv().await.0.command, 0x83);
        assert_eq!(a.recv().await.0.command, 0x67);
        assert_eq!(b.recv().await.0.command, 0x68, "A is back");
    }
}

#[tokio::test]
async fn disconnect_from_the_main_menu() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.send(&player_data("ALICE")).await;
    a.expect_main_menu().await;
    a.send(&menu_select(
        gc_game::MAIN_MENU_ID,
        gc_game::MAIN_DISCONNECT,
    ))
    .await;
    a.expect_closed().await;
    connect(s.addr).await.log_in(ALICE).await; // no longer online
}

#[tokio::test]
async fn clear_license_asks_then_answers_bad_serial_and_disconnects() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.send(&player_data("ALICE")).await;
    a.expect_main_menu().await;
    a.send(&menu_select(
        gc_game::MAIN_MENU_ID,
        gc_game::MAIN_CLEAR_LICENSE,
    ))
    .await;
    let items = a.expect_menu(gc_game::CLEAR_LICENSE_MENU_ID).await;
    assert_eq!(
        items[1],
        (gc_game::CLEAR_LICENSE_CONFIRM, "Clear license".into())
    );
    assert_eq!(a.recv().await.0.command, 0x11, "Are you sure?");
    a.send(&menu_select(
        gc_game::CLEAR_LICENSE_MENU_ID,
        gc_game::CLEAR_LICENSE_CANCEL,
    ))
    .await;
    a.expect_main_menu().await;
    a.send(&menu_select(
        gc_game::MAIN_MENU_ID,
        gc_game::MAIN_CLEAR_LICENSE,
    ))
    .await;
    a.expect_menu(gc_game::CLEAR_LICENSE_MENU_ID).await;
    a.recv().await;
    a.send(&menu_select(
        gc_game::CLEAR_LICENSE_MENU_ID,
        gc_game::CLEAR_LICENSE_CONFIRM,
    ))
    .await;
    assert_eq!(
        a.recv().await.0,
        Header {
            command: 0x9A,
            flags: 4,
            size: 4
        }
    );
    a.expect_closed().await;
    connect(s.addr).await.log_in(ALICE).await; // the licence itself still works
}

#[tokio::test]
async fn the_message_of_the_day_comes_before_the_main_menu() {
    let s = start().await;
    let new = motd::New {
        kind: "Event".into(),
        text: "{yellow}Boss night!{/}\nOnline: {players}".into(),
        ..Default::default()
    };
    let live = motd::live(&s.ship.lock().unwrap());
    motd::add(&s.db.lock().unwrap(), &new, &live, 1).unwrap();
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.send(&player_data("ALICE")).await;
    a.expect_large_box("\tE\tC6Boss night!\tC7\nOnline: 1\0")
        .await;
    a.expect_silence().await;
    a.send(&packet(0xD6, 0, &[])).await;
    a.expect_main_menu().await;
    a.send(&packet(0xD6, 0, &[])).await; // shown once per login
    a.expect_main_menu().await;

    motd::hide(&s.db.lock().unwrap(), 1).unwrap();
    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    b.enter_lobby("BOB").await;
}

#[tokio::test]
async fn a_restart_countdown_reaches_players_online() {
    use rappy_server::countdown::{Countdown, What};
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    let countdown = Countdown::start(s.ship.clone(), What::Restart, 10);
    for c in [&mut a, &mut b] {
        let (_, body) = c.recv().await;
        assert!(String::from_utf8_lossy(&body).contains("restart\nin 10 minutes"));
    }
    countdown.cancel(&s.ship);
    let (_, body) = a.recv().await;
    assert!(String::from_utf8_lossy(&body).contains("restart is cancelled"));
    a.expect_silence().await;
}

#[tokio::test]
async fn the_information_menu_shows_operator_entries() {
    let entry = |title: &str, summary: &str, text: &str| rappy_server::config::InformationEntry {
        title: title.into(),
        summary: summary.into(),
        text: text.into(),
    };
    let s = start_full(
        gc_server::IpLimits::default(),
        vec![
            entry("Rules", "Server rules", "Be nice."),
            entry("Events", "What is on", "\tC6Double XP\tC7 on Fridays."),
        ],
    )
    .await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.send(&player_data("ALICE")).await;
    let main: Vec<u32> = a
        .expect_menu(gc_game::MAIN_MENU_ID)
        .await
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(
        main,
        [
            gc_game::MAIN_GO_TO_LOBBY,
            gc_game::MAIN_INFORMATION,
            gc_game::MAIN_DISCONNECT,
            gc_game::MAIN_CLEAR_LICENSE
        ]
    );

    a.send(&menu_select(
        gc_game::MAIN_MENU_ID,
        gc_game::MAIN_INFORMATION,
    ))
    .await;
    let info = a.expect_menu(gc_game::INFO_MENU_ID).await;
    assert_eq!(
        info,
        [
            (gc_game::INFO_GO_BACK, "Go back".to_string()),
            (0, "Rules".to_string()),
            (1, "Events".to_string())
        ]
    );

    let mut hover = gc_game::INFO_MENU_ID.to_le_bytes().to_vec();
    hover.extend_from_slice(&1u32.to_le_bytes());
    a.send(&packet(0x09, 0, &hover)).await;
    let (h, body) = a.recv().await;
    assert_eq!(h.command, 0x11);
    assert!(String::from_utf8_lossy(&body[8..]).contains("What is on"));

    a.send(&menu_select(gc_game::INFO_MENU_ID, 1)).await;
    a.expect_large_box("\tC6Double XP\tC7 on Fridays.").await;
    a.send(&packet(0xD6, 0, &[])).await;
    assert_eq!(
        a.expect_menu(gc_game::INFO_MENU_ID).await.len(),
        3,
        "back in Information"
    );

    a.send(&menu_select(gc_game::INFO_MENU_ID, 7)).await;
    a.expect_large_box("No such information").await;
    a.send(&packet(0xD6, 0, &[])).await;
    a.expect_menu(gc_game::INFO_MENU_ID).await;

    a.send(&menu_select(gc_game::INFO_MENU_ID, gc_game::INFO_GO_BACK))
        .await;
    assert_eq!(a.expect_menu(gc_game::MAIN_MENU_ID).await.len(), 4);
    a.send(&menu_select(
        gc_game::MAIN_MENU_ID,
        gc_game::MAIN_GO_TO_LOBBY,
    ))
    .await;
    assert_eq!(a.recv().await.0.command, 0x83);
    assert_eq!(a.recv().await.0.command, 0x67);
    a.send(&packet(0xD6, 0, &[])).await; // in the lobby a stray 0xD6 changes nothing
    a.expect_silence().await;
}

// --- guild cards ----------------------------------------------------------------------------------------------------

const GC_ALICE: u32 = 1; // account ids in creation order
const GC_BOB: u32 = 2;
const GC_CARL: u32 = 3;

/// A 0x81 as the GC client sends it: forged sender fields and uninitialised bytes after the text.
fn mail(to: u32, text: &[u8]) -> Vec<u8> {
    let mut p = vec![0xAAu8; 0x21C];
    p[0x18..0x1C].copy_from_slice(&to.to_le_bytes());
    p[0x1C..0x1C + text.len()].copy_from_slice(text);
    p[0x1C + text.len()] = 0;
    packet(0x81, 0, &p)
}

fn card_search(searcher: u32, target: u32) -> Vec<u8> {
    let mut p = 0x0001_0000u32.to_le_bytes().to_vec();
    p.extend_from_slice(&searcher.to_le_bytes());
    p.extend_from_slice(&target.to_le_bytes());
    packet(0x40, 0, &p)
}

/// 0x61 for `name` blocking the given guild cards.
fn player_data_blocking(name: &str, blocked: &[u32]) -> Vec<u8> {
    let mut p = player_data(name);
    for (i, g) in blocked.iter().enumerate() {
        let at = 4 + 0x5FC + 4 * i;
        p[at..at + 4].copy_from_slice(&g.to_le_bytes());
    }
    p
}

#[tokio::test]
async fn simple_mail_reaches_the_online_recipient_from_the_real_sender() {
    let s = start().await;
    let (mut a, mut b, gc_a) = pair(&s).await;
    assert_eq!(gc_a, GC_ALICE);
    a.send(&mail(GC_BOB, b"\tEhello")).await;
    let (h, body) = b.recv().await;
    assert_eq!((h.command, h.size), (0x81, 0x220));
    assert_eq!(
        &body[4..8],
        &GC_ALICE.to_le_bytes(),
        "sender set by the server"
    );
    assert_eq!(&body[8..0x0E], b"ALICE\0");
    assert_eq!(&body[0x18..0x1C], &GC_BOB.to_le_bytes());
    assert!(body[0x1C..].starts_with(b"\tEhello\0"));
    assert!(
        body[0x1C + 8..].iter().all(|&x| x == 0),
        "client garbage not forwarded"
    );
    a.expect_silence().await;

    a.send(&mail(999, b"anyone?")).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.size), (0xB0, 0x20C));
    assert!(String::from_utf8_lossy(&body).contains("offline"));

    moderation::mute(&mut s.db.lock().unwrap(), "ops", "alice", None, "").unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    a.send(&mail(GC_BOB, b"spam")).await;
    expect_message_box(&mut a, "muted").await;
    b.expect_silence().await;
}

#[tokio::test]
async fn guild_card_search_finds_lobbies_and_games() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    a.send(&card_search(GC_ALICE, GC_BOB)).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.size), (0x41, 0xC4));
    assert_eq!(&body[4..12], &[1, 0, 0, 0, 2, 0, 0, 0]);
    assert_eq!(
        &body[0x10..0x14],
        &[127, 0, 0, 1],
        "reconnect address = the one the searcher used"
    );
    assert_eq!(&body[0x14..0x16], &s.ship_addr.port().to_le_bytes());
    assert!(body[0x18..].starts_with(b"BLOCK01-01,,BLOCK01,Rappy\0"));
    assert_eq!(&body[0x5C..0x64], &[0x33, 0, 0, 0x33, 1, 0, 0, 0]);
    assert!(body[0xA0..].starts_with(b"BOB\0"));

    a.send(&card_search(GC_CARL, GC_BOB)).await; // forged searcher
    a.send(&card_search(GC_ALICE, 999)).await; // nobody
    a.send(&card_search(GC_ALICE, GC_CARL)).await; // offline
    a.expect_silence().await;

    b.send(&create_game(b"\tEhunt", b"", 0, 1)).await;
    assert_eq!(b.recv().await.0.command, 0x64);
    assert_eq!(a.recv().await.0.command, 0x69, "B left the lobby");
    a.send(&card_search(GC_ALICE, GC_BOB)).await;
    let (_, body) = a.recv().await;
    assert!(
        body[0x18..].starts_with(b"hunt,,BLOCK01,Rappy\0"),
        "marker stripped"
    );
    assert_eq!(
        &body[0x5C..0x60],
        &gc_game::GAME_MENU_ID.to_le_bytes(),
        "Meet refers to the game"
    );
}

#[tokio::test]
async fn blocked_senders_get_no_mail_through_and_no_search_result() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    b.send(&player_data_blocking("BOB", &[GC_ALICE])).await; // an update while in the lobby
    b.send(&packet(0x8A, 0, &[])).await; // round trip: the update is applied before A acts
    assert_eq!(b.recv().await.0.command, 0x8A);
    a.send(&mail(GC_BOB, b"hi")).await;
    a.send(&card_search(GC_ALICE, GC_BOB)).await;
    b.expect_silence().await;
    a.expect_silence().await; // not even "offline": the sender is not told

    let mut c = connect(s.addr).await;
    c.log_in(CARL).await;
    c.enter_lobby("CARL").await;
    c.send(&card_search(GC_CARL, GC_BOB)).await;
    assert_eq!(c.recv().await.0.command, 0x41, "others still find B");
}

/// 0xC2 (set own) / 0xC3 (search) with one (category, choice).
fn choice(command: u8, disabled: bool, category: u16, choice: u16) -> Vec<u8> {
    let mut p = vec![0u8; 0x18];
    p[0] = u8::from(disabled);
    p[4..6].copy_from_slice(&category.to_le_bytes());
    p[6..8].copy_from_slice(&choice.to_le_bytes());
    packet(command, 0, &p)
}

/// Send `update` from `c`, then a 0x8A round trip so it is applied before anyone else acts.
async fn applied(c: &mut Client, update: &[u8]) {
    c.send(update).await;
    c.send(&packet(0x8A, 0, &[])).await;
    assert_eq!(c.recv().await.0.command, 0x8A);
}

/// A searches for level 11-20; returns the 0xC4 flags and body.
async fn search_level_11_20(a: &mut Client) -> (u8, Vec<u8>) {
    a.send(&choice(0xC3, false, 0x0001, 0x03)).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.size), (0xC4, 0x1A84));
    (h.flags, body)
}

#[tokio::test]
async fn choice_search_lists_matching_players_who_take_part() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    a.send(&packet(0xC0, 0, &[])).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.flags, h.size), (0xC0, 37, 0x704));
    assert_eq!(&body[0..4], &[0, 0, 1, 0]);
    assert!(body[4..].starts_with(b"Level\0"));

    let (n, body) = search_level_11_20(&mut a).await;
    assert_eq!(n, 0, "both are level 1");
    assert!(body.iter().all(|&x| x == 0), "blank first entry");

    let mut bob = player_data("BOB");
    bob[4 + 0x364] = 11; // level 12
    applied(&mut b, &bob).await;
    let (n, body) = search_level_11_20(&mut a).await;
    assert_eq!(n, 1);
    assert_eq!(&body[0..4], &GC_BOB.to_le_bytes());
    assert!(body[4..].starts_with(b"BOB\0"));
    assert!(body[0x14..].starts_with(b"HUmar Lv12\nViridia\n\0"));
    assert!(body[0x34..].starts_with(b"BLOCK01-01,,BLOCK01,Rappy\0"));
    assert_eq!(&body[0x64..0x68], &[0x19, 0, 0x0C, 0]);
    assert_eq!(&body[0x68..0x6C], &[127, 0, 0, 1]);
    assert_eq!(&body[0x70..0x78], &[0x33, 0, 0, 0x33, 1, 0, 0, 0]);
    assert!(body[0x70 + 0x44..].starts_with(b"BOB\0"));

    applied(&mut b, &choice(0xC2, true, 0, 0)).await; // B opts out
    assert_eq!(search_level_11_20(&mut a).await.0, 0);
    applied(&mut b, &choice(0xC2, false, 0, 0)).await;
    assert_eq!(search_level_11_20(&mut a).await.0, 1);

    let mut blocked = vec![0u8; 0x78];
    blocked[8..12].copy_from_slice(&GC_ALICE.to_le_bytes());
    applied(&mut b, &packet(0xC6, 0, &blocked)).await;
    assert_eq!(search_level_11_20(&mut a).await.0, 0, "B blocks A");
    a.send(&mail(GC_BOB, b"hi")).await;
    b.expect_silence().await;
    a.expect_silence().await;
}

#[tokio::test]
async fn meet_user_logs_straight_into_the_lobby_from_the_search() {
    let s = start().await;
    let mut c = connect(s.addr).await;
    let (_, serial, key) = CARL;
    assert_eq!(c.verify(serial, key, PLUS).await.flags, 0);
    c.login_9e_meet(serial, key, Some((LOBBY_MENU_ID, 5))).await;
    assert_eq!(c.recv().await.0.command, 0x04);
    assert_eq!(c.recv().await.0.command, 0x95);
    c.send(&player_data("CARL")).await;
    assert_eq!(c.recv().await.0.command, 0x83, "no main menu");
    assert_eq!(c.recv().await.0.command, 0x67);
    c.send(&packet(0x8A, 0, &[])).await;
    let (h, body) = c.recv().await;
    assert_eq!(h.command, 0x8A);
    assert!(body.starts_with(b"LOBBY05"));
}

#[tokio::test]
async fn meet_user_logs_straight_into_a_game_or_falls_back_to_a_lobby() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    b.send(&create_game(b"\tEhunt", b"", 0, 1)).await;
    assert_eq!(b.recv().await.0.command, 0x64);
    assert_eq!(a.recv().await.0.command, 0x69);
    done_loading(&mut b).await;
    a.send(&card_search(GC_ALICE, GC_BOB)).await;
    let (_, body) = a.recv().await;
    let game = u32::from_le_bytes(body[0x60..0x64].try_into().unwrap());

    let meet = |game: u32| Some((gc_game::GAME_MENU_ID, game));
    let mut c = connect(s.addr).await;
    let (_, serial, key) = CARL;
    assert_eq!(c.verify(serial, key, PLUS).await.flags, 0);
    c.login_9e_meet(serial, key, meet(game)).await;
    assert_eq!(c.recv().await.0.command, 0x04);
    assert_eq!(c.recv().await.0.command, 0x95);
    c.send(&player_data("CARL")).await;
    assert_eq!(c.recv().await.0.command, 0x64, "straight into the game");
    assert_eq!(b.recv().await.0.command, 0x65);
    done_loading(&mut c).await;
    c.send(&gc::header_only(0x05, 0)).await;
    c.expect_closed().await;
    assert_eq!(b.recv().await.0.command, 0x66);

    // A game that no longer exists: a lobby instead.
    let mut c = connect(s.addr).await;
    assert_eq!(c.verify(serial, key, PLUS).await.flags, 0);
    c.login_9e_meet(serial, key, meet(game + 100)).await;
    assert_eq!(c.recv().await.0.command, 0x04);
    assert_eq!(c.recv().await.0.command, 0x95);
    c.send(&player_data("CARL")).await;
    assert_eq!(c.recv().await.0.command, 0x83);
    assert_eq!(c.recv().await.0.command, 0x67);
}

// --- chat commands --------------------------------------------------------------------------------------------------

/// Read a 0xB0 text message and return its text.
async fn expect_text(c: &mut Client) -> String {
    let (h, body) = c.recv().await;
    assert_eq!((h.command, h.size), (0xB0, 0x20C));
    let text = &body[8..];
    String::from_utf8_lossy(&text[..text.iter().position(|&b| b == 0).unwrap()]).into_owned()
}

#[tokio::test]
async fn chat_commands_answer_the_speaker_only() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;

    a.send(&chat_packet(b"\tE$li")).await;
    let t = expect_text(&mut a).await;
    assert!(t.contains("Lobby \tC601"), "{t:?}");
    assert!(
        t.contains("Slots: \tC60\tC71\tC7\tC02\tC7"),
        "A is self+leader, B present, slot 2 empty: {t:?}"
    );
    a.send(&chat_packet(b"\tE$si")).await;
    assert!(expect_text(&mut a).await.contains("Players: \tC62\tC7"));
    a.send(&chat_packet(b"\tE$nope")).await;
    assert!(expect_text(&mut a).await.contains("Unknown command"));
    a.send(&chat_packet(b"\tE$help")).await;
    assert!(expect_text(&mut a).await.contains("$password"));
    a.send(&chat_packet(b"\tE$password x")).await;
    assert!(expect_text(&mut a).await.contains("Only in a game"));
    b.expect_silence().await; // none of that reached the room

    // Commands share the chat rate limit (burst 5, then 1/s): wait for a token.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    a.send(&chat_packet(b"\tE$$5 off")).await; // escaped: ordinary chat
    for c in [&mut a, &mut b] {
        let (h, body) = c.recv().await;
        assert_eq!(h.command, 0x06);
        assert!(String::from_utf8_lossy(&body[8..]).contains("ALICE\t\tE$5 off"));
    }
}

#[tokio::test]
async fn a_mute_stops_chat_but_not_commands() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    moderation::mute(&mut s.db.lock().unwrap(), "ops", "alice", None, "").unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    a.send(&chat_packet(b"\tEhi")).await;
    expect_message_box(&mut a, "muted").await;
    a.send(&chat_packet(b"\tE$li")).await;
    assert!(expect_text(&mut a).await.contains("Lobby"));
    b.expect_silence().await;
}

#[tokio::test]
async fn the_leader_locks_and_unlocks_a_game_with_password() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    a.send(&create_game(b"\tEhunt", b"", 0, 1)).await;
    assert_eq!(a.recv().await.0.command, 0x64);
    done_loading(&mut a).await;
    assert_eq!(b.recv().await.0.command, 0x69);
    b.send(&select_game(1, b"")).await;
    assert_eq!(b.recv().await.0.command, 0x64);
    assert_eq!(a.recv().await.0.command, 0x65);
    done_loading(&mut b).await;

    b.send(&chat_packet(b"\tE$password mine")).await;
    assert!(expect_text(&mut b).await.contains("Only the game leader"));
    a.send(&chat_packet(b"\tE$password 12345678901234567"))
        .await;
    assert!(expect_text(&mut a).await.contains("at most"));
    a.send(&chat_packet(b"\tE$password secret")).await;
    assert!(expect_text(&mut a).await.contains("Game password set"));
    let note = expect_text(&mut b).await;
    assert!(
        note.contains("locked") && !note.contains("secret"),
        "{note:?}"
    );
    a.send(&chat_packet(b"\tE$li")).await;
    let t = expect_text(&mut a).await;
    assert!(
        t.contains("Game: \tC6hunt")
            && t.contains("Section ID: \tC6Viridia")
            && t.contains("Locked"),
        "{t:?}"
    );

    let mut c = connect(s.addr).await;
    c.log_in(CARL).await;
    c.enter_lobby("CARL").await;
    let games = game_list(&mut c).await;
    assert_eq!(games[0].4 & 0x02, 0x02, "listed as locked");
    c.send(&select_game(1, b"")).await;
    expect_message_box(&mut c, "Incorrect password").await;
    c.send(&select_game(1, b"secret")).await;
    assert_eq!(c.recv().await.0.command, 0x64);
    done_loading(&mut c).await;
    assert_eq!(a.recv().await.0.command, 0x65, "A sees C join");

    a.send(&chat_packet(b"\tE$password")).await;
    assert!(expect_text(&mut a).await.contains("unlocked"));
}

// --- moderator commands ---------------------------------------------------------------------------------------------

fn set_role(s: &Server, account: &str, role: &str) {
    moderation::set_role(&mut s.db.lock().unwrap(), "ops", account, role).unwrap();
}

#[tokio::test]
async fn moderators_set_lobby_events_which_games_inherit() {
    let s = start().await;
    set_role(&s, "alice", "moderator");
    let (mut a, mut b, _) = pair(&s).await;

    b.send(&chat_packet(b"\tE$event xmas")).await;
    assert!(expect_text(&mut b).await.contains("Only moderators"));
    tokio::time::sleep(Duration::from_millis(1100)).await; // chat rate limit
    a.send(&chat_packet(b"\tE$event xmas")).await;
    for p in [&mut a, &mut b] {
        assert_eq!(
            p.recv().await.0,
            Header {
                command: 0xDA,
                flags: 1,
                size: 4
            }
        );
    }
    assert!(expect_text(&mut a).await.contains("This lobby: xmas"));

    // A newcomer's lobby join carries the event; so does a game made in this lobby.
    let mut c = connect(s.addr).await;
    c.log_in(CARL).await;
    c.send(&player_data("CARL")).await;
    c.expect_main_menu().await;
    c.send(&menu_select(
        gc_game::MAIN_MENU_ID,
        gc_game::MAIN_GO_TO_LOBBY,
    ))
    .await;
    assert_eq!(c.recv().await.0.command, 0x83);
    let (h, body) = c.recv().await;
    assert_eq!((h.command, body[3], body[6]), (0x67, 0, 1), "lobby 1, xmas");
    for p in [&mut a, &mut b] {
        assert_eq!(p.recv().await.0.command, 0x68, "C arrived");
    }
    b.send(&create_game(b"\tEsnow", b"", 0, 1)).await;
    let (h, body) = b.recv().await;
    assert_eq!((h.command, body[0x105]), (0x64, 1));

    assert_eq!(a.recv().await.0.command, 0x69, "B left for the game");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    a.send(&chat_packet(b"\tE$allevent none")).await;
    assert_eq!(
        a.recv().await.0,
        Header {
            command: 0xDA,
            flags: 0,
            size: 4
        }
    );
}

#[tokio::test]
async fn moderators_kick_mute_and_announce_from_chat() {
    let s = start().await;
    set_role(&s, "alice", "moderator");
    let (mut a, mut b, _) = pair(&s).await;

    b.send(&chat_packet(b"\tE$kick ALICE")).await;
    assert!(expect_text(&mut b).await.contains("Only moderators"));

    a.send(&chat_packet(b"\tE$mute bob 2 spam")).await; // by name, any case
    let t = expect_text(&mut a).await;
    assert!(
        t.contains("Muted for 2 h:") && t.contains("bob (guild card 2)"),
        "{t:?}"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    b.send(&chat_packet(b"\tEhello")).await;
    expect_message_box(&mut b, "muted").await;
    a.send(&chat_packet(b"\tE$unmute 2")).await;
    assert!(expect_text(&mut a).await.contains("Unmuted"));

    a.send(&chat_packet(b"\tE$ann Restart at 9")).await;
    assert_eq!(expect_text(&mut b).await, "\tERestart at 9");
    assert_eq!(expect_text(&mut a).await, "\tERestart at 9");
    assert!(expect_text(&mut a).await.contains("Announced"));

    tokio::time::sleep(Duration::from_millis(1100)).await; // chat rate limit
    a.send(&chat_packet(b"\tE$kick BOB bye")).await;
    assert!(expect_text(&mut a).await.contains("Kicking"));
    expect_message_box(&mut b, "disconnected").await;
    b.expect_closed().await;

    let log = moderation::audit_log(&s.db.lock().unwrap(), 10).unwrap();
    let kick = log.iter().find(|e| e.action == "kick").unwrap();
    assert_eq!(
        (
            kick.actor.as_str(),
            kick.target.as_str(),
            kick.detail.as_str()
        ),
        ("mod:alice", "bob", "bye")
    );
}

#[tokio::test]
async fn moderators_ban_offline_players_but_not_each_other() {
    let s = start().await;
    set_role(&s, "alice", "moderator");
    set_role(&s, "carl", "moderator");
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.enter_lobby("ALICE").await;

    a.send(&chat_packet(b"\tE$ban 3")).await;
    assert!(expect_text(&mut a).await.contains("cannot act"));
    a.send(&chat_packet(b"\tE$ban 999")).await;
    assert!(expect_text(&mut a).await.contains("No account"));
    a.send(&chat_packet(b"\tE$ban 2 1 alt account")).await; // BOB is offline: by guild card number
    assert!(expect_text(&mut a).await.contains("Banned for 1 h:"));
    let mut b = connect(s.addr).await;
    assert_eq!(b.verify(BOB.1, BOB.2, PLUS).await.flags, 0x0F, "suspended");

    a.send(&chat_packet(b"\tE$unban 2")).await;
    assert!(expect_text(&mut a).await.contains("Unbanned"));
    connect(s.addr).await.log_in(BOB).await;

    // A revoked role stops working at once.
    set_role(&s, "alice", "player");
    a.send(&chat_packet(b"\tE$unban 2")).await;
    assert!(expect_text(&mut a).await.contains("Only moderators"));
}

#[tokio::test]
async fn meet_uses_the_configured_public_address() {
    let s = start().await;
    s.ship.lock().unwrap().public_address = Some("203.0.113.5:9200".parse().unwrap());
    let (mut a, _b, _) = pair(&s).await;
    a.send(&card_search(GC_ALICE, GC_BOB)).await;
    let (h, body) = a.recv().await;
    assert_eq!(h.command, 0x41);
    assert_eq!(&body[0x10..0x14], &[203, 0, 113, 5]);
    // 9200 is the login port, which cannot take a Meet: the ship listener's port goes with the public IP.
    assert_eq!(&body[0x14..0x16], &s.ship_addr.port().to_le_bytes());

    // Without a ship listener the address is sent as configured.
    s.ship.lock().unwrap().ship_address = None;
    a.send(&card_search(GC_ALICE, GC_BOB)).await;
    let (_, body) = a.recv().await;
    assert_eq!(&body[0x14..0x16], &9200u16.to_le_bytes());
}

/// The whole way a console takes: search, reconnect to the address in the answer, land in the friend's game.
#[tokio::test]
async fn meet_reconnects_through_the_ship_listener() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    b.send(&create_game(b"\tEhunt", b"", 0, 1)).await;
    assert_eq!(b.recv().await.0.command, 0x64);
    assert_eq!(a.recv().await.0.command, 0x69);
    done_loading(&mut b).await;
    a.send(&card_search(GC_ALICE, GC_BOB)).await;
    let (_, body) = a.recv().await;
    let ip: [u8; 4] = body[0x10..0x14].try_into().unwrap();
    let port = u16::from_le_bytes(body[0x14..0x16].try_into().unwrap());
    assert_eq!(std::net::SocketAddr::from((ip, port)), s.ship_addr);
    let u = |at: usize| u32::from_le_bytes(body[at..at + 4].try_into().unwrap());
    let meet = Some((u(0x5C), u(0x60)));
    a.send(&gc::header_only(0x05, 0)).await;
    a.expect_closed().await;

    let mut a = connect_ship((ip, port).into()).await;
    a.login_9e_meet(ALICE.1, ALICE.2, meet).await;
    assert_eq!(a.recv().await.0.command, 0x04);
    assert_eq!(a.recv().await.0.command, 0x95);
    a.send(&player_data("ALICE")).await;
    assert_eq!(a.recv().await.0.command, 0x64, "straight into the game");
    assert_eq!(b.recv().await.0.command, 0x65);
}

// --- word filter ----------------------------------------------------------------------------------------------------

#[tokio::test]
async fn filtered_words_are_masked_in_chat_mail_and_game_names() {
    let s = start().await;
    s.ship.lock().unwrap().word_filter = rappy_server::word_filter::WordFilter::new(&["darn"]);
    let (mut a, mut b, _) = pair(&s).await;

    a.send(&chat_packet(b"\tEDarn it")).await;
    for c in [&mut a, &mut b] {
        let (h, body) = c.recv().await;
        assert_eq!(h.command, 0x06);
        let text = String::from_utf8_lossy(&body[8..]);
        assert!(text.contains("ALICE\t\tE**** it"), "{text:?}");
    }

    a.send(&mail(GC_BOB, b"\tEdarn")).await;
    let (h, body) = b.recv().await;
    assert_eq!(h.command, 0x81);
    assert!(body[0x1C..].starts_with(b"\tE****\0"));

    a.send(&chat_packet(b"\tE$li")).await; // commands are not chat: nothing to mask, nothing broadcast
    assert!(expect_text(&mut a).await.contains("Lobby"));

    a.send(&create_game(b"\tEdarnit", b"", 0, 1)).await;
    assert_eq!(a.recv().await.0.command, 0x64);
    assert_eq!(b.recv().await.0.command, 0x69);
    let games = game_list(&mut b).await;
    assert_eq!(games[0].1, b"\tE****it");
}

/// 0x61 for `name` with the mail auto-reply `reply` switched on.
fn player_data_auto_reply(name: &str, reply: &[u8]) -> Vec<u8> {
    let mut payload = vec![0u8; 0x678];
    payload[0x370..0x370 + name.len()].copy_from_slice(name.as_bytes());
    payload[0x674] = 1;
    payload.extend_from_slice(reply);
    payload.push(0);
    while !payload.len().is_multiple_of(4) {
        payload.push(0);
    }
    packet(gc_lobby::CMD_PLAYER_DATA, 3, &payload)
}

/// Read a 0x81 and return (from guild card, from name, text).
async fn expect_mail(c: &mut Client) -> (u32, Vec<u8>, Vec<u8>) {
    let (h, body) = c.recv().await;
    assert_eq!((h.command, h.size), (0x81, 0x220));
    let cstr = |b: &[u8]| b[..b.iter().position(|&x| x == 0).unwrap()].to_vec();
    (
        u32::from_le_bytes(body[4..8].try_into().unwrap()),
        cstr(&body[8..0x18]),
        cstr(&body[0x1C..]),
    )
}

#[tokio::test]
async fn auto_replies_answer_mail_online_and_offline() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.enter_lobby("ALICE").await;
    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    b.enter_lobby_with(&player_data_auto_reply("BOB", b"\tEAway till 9"))
        .await;
    assert_eq!(a.recv().await.0.command, 0x68);

    // Online: the mail is delivered and B's auto-reply comes back to A.
    a.send(&mail(GC_BOB, b"\tEhi")).await;
    assert_eq!(expect_mail(&mut b).await.2, b"\tEhi");
    assert_eq!(
        expect_mail(&mut a).await,
        (GC_BOB, b"BOB".to_vec(), b"\tEAway till 9".to_vec())
    );

    // Offline: the stored auto-reply answers, then the offline notice.
    b.send(&gc::header_only(0x05, 0)).await;
    assert_eq!(a.recv().await.0.command, 0x69, "B left");
    a.send(&mail(GC_BOB, b"\tEstill there?")).await;
    assert_eq!(expect_mail(&mut a).await.2, b"\tEAway till 9");
    assert!(expect_text(&mut a).await.contains("offline"));

    // A sender who blocks B gets no auto-reply from B.
    a.send(&player_data_blocking("ALICE", &[GC_BOB])).await;
    a.send(&gc::header_only(0x8A, 0)).await; // round trip: the update is applied
    assert_eq!(a.recv().await.0.command, 0x8A);
    tokio::time::sleep(Duration::from_millis(1100)).await; // chat/mail rate limit
    a.send(&mail(GC_BOB, b"\tEx")).await;
    assert!(
        expect_text(&mut a).await.contains("offline"),
        "no auto-reply first"
    );

    // B switches it off: nothing stored any more.
    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    b.enter_lobby("BOB").await;
    b.send(&gc::header_only(0x05, 0)).await;
    assert_eq!(a.recv().await.0.command, 0x68);
    assert_eq!(a.recv().await.0.command, 0x69);
    a.send(&player_data("ALICE")).await; // unblock again
    a.send(&gc::header_only(0x8A, 0)).await;
    assert_eq!(a.recv().await.0.command, 0x8A);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    a.send(&mail(GC_BOB, b"\tEy")).await;
    assert!(
        expect_text(&mut a).await.contains("offline"),
        "auto-reply gone"
    );
}

#[tokio::test]
async fn mail_to_an_offline_player_waits_for_them() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.enter_lobby("ALICE").await;
    a.send(&mail(GC_BOB, b"\tEsee you later")).await;
    assert!(expect_text(&mut a).await.contains("delivered later"));
    tokio::time::sleep(Duration::from_millis(1100)).await; // chat/mail rate limit
    a.send(&mail(999, b"\tEnobody")).await;
    let text = expect_text(&mut a).await;
    assert!(
        text.contains("offline") && !text.contains("later"),
        "no such account: not kept"
    );

    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    b.enter_lobby("BOB").await;
    assert_eq!(
        expect_mail(&mut b).await,
        (GC_ALICE, b"ALICE".to_vec(), b"\tEsee you later".to_vec())
    );
    b.send(&gc::header_only(0x05, 0)).await;
    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    b.enter_lobby("BOB").await;
    b.expect_silence().await; // delivered once
}

// --- quests ---------------------------------------------------------------------------------------------------------

/// A quest index with made-up files (not game data): quest 58 (Ep I, bin 3 chunks, dat 0x1800 bytes → padded to
/// 7 chunks) and quest 77 (Ep II).
fn quest_index() -> (
    tempfile::TempDir,
    std::sync::Arc<rappy_server::quests::QuestIndex>,
) {
    let dir = tempfile::tempdir().unwrap();
    let q = dir.path().join("quests");
    std::fs::create_dir_all(&q).unwrap();
    std::fs::write(q.join("58.bin"), vec![0xB1u8; 0x900]).unwrap();
    std::fs::write(q.join("58.dat"), vec![0xD1u8; 0x1800]).unwrap();
    std::fs::write(q.join("77.bin"), vec![1u8; 8]).unwrap();
    std::fs::write(q.join("77.dat"), vec![2u8; 8]).unwrap();
    let entry = |n: u32, ep: u8, cat: &str| {
        format!(
            "[[quest]]\nnumber = {n}\nepisode = {ep}\ncategory = \"{cat}\"\nname = \"Quest {n}\"\n\
             summary = \"Short {n}\"\ndescription = \"Long story {n}\"\nbin = \"{n}.bin\"\ndat = \"{n}.dat\"\n"
        )
    };
    let battle =
        entry(90, 1, "Battle rules").replace("episode = 1", "episode = 1\nmode = \"battle\"");
    std::fs::write(q.join("90.bin"), vec![3u8; 8]).unwrap();
    std::fs::write(q.join("90.dat"), vec![4u8; 8]).unwrap();
    let challenge = entry(95, 1, "Challenge").replace(
        "episode = 1",
        "episode = 1\nmode = \"challenge\"\nstage = 53",
    );
    std::fs::write(q.join("95.bin"), vec![5u8; 8]).unwrap();
    std::fs::write(q.join("95.dat"), vec![6u8; 8]).unwrap();
    std::fs::write(q.join("61.bin"), vec![7u8; 8]).unwrap();
    std::fs::write(q.join("61.dat"), vec![8u8; 8]).unwrap();
    let open = entry(61, 2, "Open").replace("episode = 2", "episode = 2\njoinable = true");
    let index =
        entry(58, 1, "Retrieval") + &open + &entry(77, 2, "Extermination") + &battle + &challenge;
    std::fs::write(q.join("quests.toml"), index).unwrap();
    let idx = rappy_server::quests::QuestIndex::load(dir.path()).unwrap();
    (dir, std::sync::Arc::new(idx))
}

#[tokio::test]
async fn unlock_conditions_hide_or_lock_quests_for_the_whole_team() {
    let s = start().await;
    let dir = tempfile::tempdir().unwrap();
    let q = dir.path().join("quests");
    std::fs::create_dir_all(&q).unwrap();
    let mut index = String::new();
    for (n, cat, extra) in [
        (58, "Retrieval", ""),
        (60, "Retrieval", "available_if = \"V_NumPlayers == 1\"\n"),
        (61, "Retrieval", "enabled_if = \"CC_Ep1_1\"\n"),
        (
            62,
            "Solo",
            "available_if = \"V_NumPlayers == 1 && !V_V1Present\"\n",
        ),
    ] {
        std::fs::write(q.join(format!("{n}.bin")), [1u8; 8]).unwrap();
        std::fs::write(q.join(format!("{n}.dat")), [2u8; 8]).unwrap();
        index += &format!(
            "[[quest]]\nnumber = {n}\nepisode = 1\ncategory = \"{cat}\"\nname = \"Quest {n}\"\nsummary = \"S\"\n\
             description = \"D\"\nbin = \"{n}.bin\"\ndat = \"{n}.dat\"\n{extra}"
        );
    }
    std::fs::write(q.join("quests.toml"), index).unwrap();
    s.ship.lock().unwrap().quests =
        std::sync::Arc::new(rappy_server::quests::QuestIndex::load(dir.path()).unwrap());
    let (mut a, _b, _c) = game_of_two(&s).await;

    a.send(&packet(0xA2, 0, &[])).await;
    let (h, body) = a.recv().await;
    assert_eq!(
        (h.command, h.flags),
        (0xA2, 1),
        "the solo-only category is hidden for two"
    );
    assert!(body[8..].starts_with(b"Retrieval\0"));
    a.send(&menu_choice(gc_quest::CATEGORIES_EP1, 0)).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.flags), (0xA2, 2));
    assert_eq!(&body[4..8], &58u32.to_le_bytes());
    assert_eq!(
        &body[0x98 + 4..0x98 + 8],
        &61u32.to_le_bytes(),
        "locked quests are listed"
    );
    a.send(&menu_choice(gc_quest::QUESTS_EP1, 61)).await;
    expect_message_box(&mut a, "unlocked").await;
    a.send(&menu_choice(gc_quest::QUESTS_EP1, 60)).await;
    expect_message_box(&mut a, "does not exist").await;
}

#[tokio::test]
async fn each_player_gets_the_quest_script_in_their_language() {
    let s = start().await;
    let dir = tempfile::tempdir().unwrap();
    let q = dir.path().join("quests");
    std::fs::create_dir_all(&q).unwrap();
    std::fs::write(q.join("e.bin"), [0xEEu8; 8]).unwrap();
    std::fs::write(q.join("j.bin"), [0x11u8; 16]).unwrap();
    std::fs::write(q.join("q.dat"), [2u8; 8]).unwrap();
    std::fs::write(
        q.join("quests.toml"),
        "[[quest]]\nnumber = 58\nepisode = 1\ncategory = \"R\"\nname = \"Q\"\nsummary = \"S\"\n\
         description = \"D\"\nbin = \"e.bin\"\ndat = \"q.dat\"\n[quest.languages]\nj = \"j.bin\"\n",
    )
    .unwrap();
    s.ship.lock().unwrap().quests =
        std::sync::Arc::new(rappy_server::quests::QuestIndex::load(dir.path()).unwrap());

    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.enter_lobby("ALICE").await;
    let mut j = connect(s.addr).await;
    let (_, serial, key) = CARL;
    assert_eq!(j.verify(serial, key, PLUS).await.flags, 0);
    j.login_9e_with(serial, key, None, 0).await; // Japanese
    assert_eq!(j.recv().await.0.command, 0x04);
    assert_eq!(j.recv().await.0.command, 0x95);
    j.enter_lobby("CARL").await;
    assert_eq!(a.recv().await.0.command, 0x68);
    a.send(&create_game(b"\tEq", b"", 0, 1)).await;
    assert_eq!(a.recv().await.0.command, 0x64);
    done_loading(&mut a).await;
    assert_eq!(j.recv().await.0.command, 0x69);
    j.send(&select_game(1, b"")).await;
    assert_eq!(j.recv().await.0.command, 0x64);
    assert_eq!(a.recv().await.0.command, 0x65);
    done_loading(&mut j).await;

    a.send(&menu_choice(gc_quest::QUESTS_EP1, 58)).await;
    for (p, fill, len) in [(&mut a, 0xEE, 8u32), (&mut j, 0x11, 16)] {
        let (h, body) = p.recv().await;
        assert_eq!(h.command, 0x44);
        assert_eq!(&body[0x34..], &len.to_le_bytes());
        let (_, name, data) = expect_chunk(p).await;
        assert_eq!(
            (name.as_slice(), data),
            (&b"quest58.bin"[..], vec![fill; len as usize])
        );
    }
}

/// PRS made only of literals (8 per control byte), then the stop opcode. `data.len()` must be a multiple of 8.
fn literal_prs(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in data.chunks(8) {
        out.push(0xFF);
        out.extend_from_slice(chunk);
    }
    out.extend_from_slice(&[0x02, 0, 0]);
    out
}

#[tokio::test]
async fn download_quests_are_offered_from_the_main_menu() {
    let s = start().await;
    let dir = tempfile::tempdir().unwrap();
    let q = dir.path().join("quests");
    std::fs::create_dir_all(&q).unwrap();
    let script: Vec<u8> = (0..0x1000u32).map(|i| i as u8).collect();
    let bin = literal_prs(&script); // 0x1203 bytes: 5 chunks once headed
    std::fs::write(q.join("d.bin"), &bin).unwrap();
    std::fs::write(q.join("d.dat"), literal_prs(&[7; 16])).unwrap();
    std::fs::write(
        q.join("quests.toml"),
        "[[quest]]\nnumber = 300\nepisode = 1\nmode = \"download\"\ncategory = \"Download\"\nname = \"Take home\"\n\
         summary = \"S\"\ndescription = \"Keep it\"\nbin = \"d.bin\"\ndat = \"d.dat\"\n",
    )
    .unwrap();
    s.ship.lock().unwrap().quests =
        std::sync::Arc::new(rappy_server::quests::QuestIndex::load(dir.path()).unwrap());

    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.send(&player_data("ALICE")).await;
    let main = a.expect_menu(gc_game::MAIN_MENU_ID).await;
    assert_eq!(
        main[1],
        (gc_game::MAIN_DOWNLOAD_QUESTS, "Download quests".into())
    );
    a.send(&menu_select(
        gc_game::MAIN_MENU_ID,
        gc_game::MAIN_DOWNLOAD_QUESTS,
    ))
    .await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.flags), (0xA4, 1));
    assert_eq!(&body[..4], &gc_quest::CATEGORIES_EP1.to_le_bytes());
    a.send(&menu_hover(gc_quest::CATEGORIES_EP1, 0)).await;
    let (h, body) = a.recv().await;
    assert_eq!(h.command, 0xA5);
    assert!(body.starts_with(b"\tEDownload\0"));
    a.send(&menu_choice(gc_quest::CATEGORIES_EP1, 0)).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.flags), (0xA4, 1));
    assert_eq!(
        &body[..8],
        &[0x55, 1, 1, 0x55, 44, 1, 0, 0],
        "quest 300, Episode I"
    );
    a.send(&menu_hover(gc_quest::QUESTS_EP1, 300)).await;
    assert!(a.recv().await.1.starts_with(b"\tEKeep it\0"));

    a.send(&menu_choice(gc_quest::QUESTS_EP1, 300)).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.size), (0xA6, 0x3C));
    assert!(body.starts_with(b"PSO/Take home\0"));
    assert!(body[0x24..].starts_with(b"quest300.bin\0"));
    let size = u32::from_le_bytes(body[0x34..0x38].try_into().unwrap()) as usize;
    assert_eq!(size, 8 + bin.len());
    let mut file = Vec::new();
    for i in 0..4 {
        let (h, body) = a.recv().await;
        assert_eq!((h.command, h.flags), (0xA7, i));
        let n = u32::from_le_bytes(body[0x410..0x414].try_into().unwrap()) as usize;
        file.extend_from_slice(&body[0x10..0x10 + n]);
    }
    let (h, _) = a.recv().await;
    assert_eq!(h.command, 0xA6, "then the .dat");
    let (h, _) = a.recv().await;
    assert_eq!(h.command, 0xA7);
    a.send(&file_ack(0xA7, b"quest300.bin", 0)).await;
    let (h, body) = a.recv().await;
    assert_eq!(
        (h.command, h.flags),
        (0xA7, 4),
        "an acknowledgement releases the fifth chunk"
    );
    let n = u32::from_le_bytes(body[0x410..0x414].try_into().unwrap()) as usize;
    file.extend_from_slice(&body[0x10..0x10 + n]);

    assert_eq!(file.len(), size);
    assert_eq!(&file[..4], &0x1000u32.to_le_bytes(), "decompressed size");
    let seed = u32::from_le_bytes(file[4..8].try_into().unwrap());
    let mut body = file[8..].to_vec();
    body.resize(body.len().next_multiple_of(4), 0);
    rappy_protocol::cipher::V2Cipher::new(seed).apply(&mut body);
    assert_eq!(&body[..bin.len()], &bin[..], "the quest, V2-encrypted");

    // Found live: after the download the client asks for the ship list (0xA0) and must get the main menu back.
    a.send(&packet(0xA0, 0, &[0; 0x18])).await;
    let main = a.expect_menu(gc_game::MAIN_MENU_ID).await;
    assert_eq!(main[0].0, gc_game::MAIN_GO_TO_LOBBY);
}

fn menu_choice(menu: u32, item: u32) -> Vec<u8> {
    menu_select(menu, item)
}

fn menu_hover(menu: u32, item: u32) -> Vec<u8> {
    let mut p = menu.to_le_bytes().to_vec();
    p.extend_from_slice(&item.to_le_bytes());
    packet(0x09, 0, &p)
}

fn file_ack(command: u8, filename: &[u8], index: u8) -> Vec<u8> {
    let mut p = filename.to_vec();
    p.resize(0x10, 0);
    packet(command, index, &p)
}

/// Read a 0x13 and return (chunk index, file name, data).
async fn expect_chunk(c: &mut Client) -> (u8, Vec<u8>, Vec<u8>) {
    let (h, body) = c.recv().await;
    assert_eq!((h.command, h.size), (0x13, 0x418));
    let name = body[..body.iter().position(|&b| b == 0).unwrap()].to_vec();
    let n = u32::from_le_bytes(body[0x410..0x414].try_into().unwrap()) as usize;
    (h.flags, name, body[0x10..0x10 + n].to_vec())
}

/// A (leader) and B in an Episode I game, both done loading; returns them with C in the lobby.
async fn game_of_two(s: &Server) -> (Client, Client, Client) {
    let (mut a, mut b, _) = pair(s).await;
    a.send(&create_game(b"\tEq", b"", 0, 1)).await;
    assert_eq!(a.recv().await.0.command, 0x64);
    done_loading(&mut a).await;
    assert_eq!(b.recv().await.0.command, 0x69);
    b.send(&select_game(1, b"")).await;
    assert_eq!(b.recv().await.0.command, 0x64);
    assert_eq!(a.recv().await.0.command, 0x65);
    done_loading(&mut b).await;
    let mut c = connect(s.addr).await;
    c.log_in(CARL).await;
    c.enter_lobby("CARL").await;
    (a, b, c)
}

#[tokio::test]
async fn quests_are_chosen_downloaded_and_started_together() {
    let s = start().await;
    let (_dir, idx) = quest_index();
    s.ship.lock().unwrap().quests = idx;
    let (mut a, mut b, mut c) = game_of_two(&s).await;

    c.send(&packet(0xA2, 0, &[])).await;
    expect_message_box(&mut c, "not available").await;

    // A quest statistic (0xAA) with label1 0x0123; before a quest is loaded it gets no answer.
    let mut statistic = [0u8; 0x28];
    statistic[4..6].copy_from_slice(&0x0123u16.to_le_bytes());
    statistic[6..8].copy_from_slice(&0x0456u16.to_le_bytes());
    a.send(&packet(0xAA, 0, &statistic)).await;

    // Category menu: only this game's episode.
    a.send(&packet(0xA2, 0, &[])).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.flags, h.size), (0xA2, 1, 0x11D4));
    assert_eq!(&body[..8], &[1, 0, 0, 1, 0, 0, 0, 0]);
    assert!(body[8..].starts_with(b"Retrieval\0"));
    c.send(&select_game(1, b"")).await;
    expect_message_box(&mut c, "quest").await; // locked while the menu is open

    a.send(&menu_hover(gc_quest::CATEGORIES_EP1, 0)).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.size), (0xA3, 0x124));
    assert!(body.starts_with(b"\tERetrieval\0"));
    a.send(&menu_choice(gc_quest::CATEGORIES_EP1, 0)).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.flags), (0xA2, 1));
    assert_eq!(&body[..8], &[0x55, 1, 1, 0x55, 58, 0, 0, 0]);
    assert!(body[8..].starts_with(b"Quest 58\0"));
    assert!(body[0x28..].starts_with(b"Short 58\0"));
    a.send(&menu_hover(gc_quest::QUESTS_EP1, 58)).await;
    assert!(a.recv().await.1.starts_with(b"\tELong story 58\0"));
    a.send(&menu_choice(gc_quest::QUESTS_EP1, 77)).await; // Episode II quest in an Episode I game
    expect_message_box(&mut a, "does not exist").await;

    a.send(&menu_choice(gc_quest::QUESTS_EP1, 58)).await;
    for p in [&mut a, &mut b] {
        let (h, body) = p.recv().await;
        assert_eq!((h.command, h.size), (0x44, 0x3C));
        assert!(body.starts_with(b"PSO/Quest 58\0"));
        assert!(body[0x24..].starts_with(b"quest58.bin\0"));
        assert_eq!(&body[0x34..], &0x900u32.to_le_bytes());
        for i in 0..3 {
            let (idx, name, data) = expect_chunk(p).await;
            assert_eq!((idx, name.as_slice()), (i, &b"quest58.bin"[..]));
            assert_eq!(data.len(), if i < 2 { 0x400 } else { 0x100 });
        }
        let (h, body) = p.recv().await;
        assert_eq!(h.command, 0x44);
        assert_eq!(&body[0x34..], &0x1801u32.to_le_bytes(), "padded size");
        for i in 0..4 {
            assert_eq!(expect_chunk(p).await.0, i, "only 4 chunks in flight");
        }
    }
    a.expect_silence().await;

    // Each acknowledgement releases the chunk 4 places further on.
    for i in 0..4u8 {
        b.send(&file_ack(0x13, b"quest58.dat", i)).await;
        if i < 3 {
            let (idx, _, data) = expect_chunk(&mut b).await;
            assert_eq!(idx, i + 4);
            if idx == 6 {
                assert_eq!(data, [0], "the padding byte ends the file");
            }
        }
    }
    b.send(&file_ack(0x44, b"quest58.dat", 0)).await; // open confirmations change nothing
    b.expect_silence().await;

    a.send(&packet(0xAC, 0, &[])).await;
    a.expect_silence().await; // B is not ready yet
    b.send(&packet(0xAC, 0, &[])).await;
    for p in [&mut a, &mut b] {
        assert_eq!(
            p.recv().await.0,
            Header {
                command: 0xAC,
                flags: 0,
                size: 4
            }
        );
    }

    c.send(&select_game(1, b"")).await;
    expect_message_box(&mut c, "quest").await;
    a.send(&packet(0xA2, 0, &[])).await;
    expect_message_box(&mut a, "already").await;

    // During the quest, 0xAA is answered with 0xAB calling label1, to the sender only.
    a.send(&packet(0xAA, 0, &statistic)).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.flags, h.size), (0xAB, 0, 8));
    assert_eq!(body, [0x23, 0x01, 0, 0]);
    b.expect_silence().await;
}

#[tokio::test]
async fn closing_the_menu_unlocks_and_a_leaver_releases_the_barrier() {
    let s = start().await;
    let (_dir, idx) = quest_index();
    s.ship.lock().unwrap().quests = idx;
    let (mut a, mut b, mut c) = game_of_two(&s).await;

    b.send(&packet(0xA2, 0, &[])).await;
    assert_eq!(b.recv().await.0.command, 0xA2);
    b.send(&packet(0xA9, 0, &[])).await; // not the leader: still locked
    a.send(&packet(0xA9, 0, &[])).await;
    a.send(&gc::header_only(0x8A, 0)).await; // round trip so the unlock is applied
    assert_eq!(a.recv().await.0.command, 0x8A);
    c.send(&select_game(1, b"")).await;
    assert_eq!(c.recv().await.0.command, 0x64, "unlocked");
    assert_eq!(a.recv().await.0.command, 0x65);
    assert_eq!(b.recv().await.0.command, 0x65);
    done_loading(&mut c).await;

    a.send(&menu_choice(gc_quest::QUESTS_EP1, 58)).await;
    for p in [&mut a, &mut b, &mut c] {
        for _ in 0..(2 + 3 + 4) {
            p.recv().await; // 0x44 + 3 chunks, 0x44 + 4 chunks
        }
    }
    a.send(&packet(0xAC, 0, &[])).await;
    b.send(&packet(0xAC, 0, &[])).await;
    a.send(&gc::header_only(0x8A, 0)).await;
    assert_eq!(a.recv().await.0.command, 0x8A);
    c.send(&gc::header_only(0x05, 0)).await; // C leaves while loading
    for p in [&mut a, &mut b] {
        assert_eq!(p.recv().await.0.command, 0x66);
        assert_eq!(p.recv().await.0.command, 0xAC, "the others start without C");
    }
}

#[tokio::test]
async fn without_quests_the_counter_says_so() {
    let s = start().await;
    let (mut a, _b, _c) = game_of_two(&s).await;
    a.send(&packet(0xA2, 0, &[])).await;
    expect_message_box(&mut a, "No quests").await;
}

// --- battle mode ----------------------------------------------------------------------------------------------------

#[tokio::test]
async fn battle_games_are_created_listed_joined_and_get_battle_quests() {
    let s = start().await;
    let (_dir, idx) = quest_index();
    s.ship.lock().unwrap().quests = idx;
    let (mut a, mut b, _) = pair(&s).await;

    let create = CreateGame {
        name: b"\tEfight".to_vec(),
        password: vec![],
        difficulty: 1,
        battle: 1,
        challenge: 1, // battle wins, as newserv
        episode: 1,
    };
    a.send(&create.encode()).await;
    let (h, body) = a.recv().await;
    assert_eq!(h.command, 0x64);
    assert_eq!(
        (body[0x103], body[0x104], body[0x107]),
        (1, 1, 0),
        "difficulty, battle_mode, challenge_mode"
    );
    done_loading(&mut a).await;
    assert_eq!(b.recv().await.0.command, 0x69);

    let games = game_list(&mut b).await;
    assert_eq!(games[0].4, 0x40 | 0x10, "Episode I + battle flag");
    b.send(&select_game(1, b"")).await;
    let (h, body) = b.recv().await;
    assert_eq!((h.command, body[0x104]), (0x64, 1));
    assert_eq!(a.recv().await.0.command, 0x65);
    done_loading(&mut b).await;

    a.send(&chat_packet(b"\tE$li")).await;
    assert!(expect_text(&mut a).await.contains("Battle mode"));

    // Only battle quests in a battle game.
    a.send(&packet(0xA2, 0, &[])).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, h.flags), (0xA2, 1));
    assert!(body[8..].starts_with(b"Battle rules\0"));
    a.send(&menu_choice(gc_quest::QUESTS_EP1, 58)).await; // a normal quest
    expect_message_box(&mut a, "does not exist").await;
    a.send(&menu_choice(gc_quest::QUESTS_EP1, 90)).await;
    for p in [&mut a, &mut b] {
        let (h, body) = p.recv().await;
        assert_eq!(h.command, 0x44);
        assert!(body[0x24..].starts_with(b"quest90.bin\0"));
    }
}

#[tokio::test]
async fn normal_games_do_not_offer_battle_quests() {
    let s = start().await;
    let (_dir, idx) = quest_index();
    s.ship.lock().unwrap().quests = idx;
    let (mut a, _b, _c) = game_of_two(&s).await;
    a.send(&packet(0xA2, 0, &[])).await;
    let (h, body) = a.recv().await;
    assert_eq!(h.flags, 1, "only Retrieval");
    assert!(body[8..].starts_with(b"Retrieval\0"));
    a.send(&menu_choice(gc_quest::QUESTS_EP1, 90)).await;
    expect_message_box(&mut a, "does not exist").await;
}

// --- challenge mode -------------------------------------------------------------------------------------------------

#[tokio::test]
async fn challenge_games_are_flagged_and_get_challenge_quests_with_stage_numbers() {
    let s = start().await;
    let (_dir, idx) = quest_index();
    s.ship.lock().unwrap().quests = idx;
    let (mut a, mut b, _) = pair(&s).await;

    let create = CreateGame {
        name: b"\tEc1".to_vec(),
        password: vec![],
        difficulty: 0,
        battle: 0,
        challenge: 1,
        episode: 1,
    };
    a.send(&create.encode()).await;
    let (h, body) = a.recv().await;
    assert_eq!(h.command, 0x64);
    assert_eq!(
        (body[0x104], body[0x107]),
        (0, 1),
        "battle_mode, challenge_mode"
    );
    done_loading(&mut a).await;
    assert_eq!(b.recv().await.0.command, 0x69);
    assert_eq!(
        game_list(&mut b).await[0].4,
        0x40 | 0x20,
        "Episode I + challenge flag"
    );

    a.send(&chat_packet(b"\tE$li")).await;
    assert!(expect_text(&mut a).await.contains("Challenge mode"));

    a.send(&packet(0xA2, 0, &[])).await;
    let (h, body) = a.recv().await;
    assert_eq!(h.flags, 1, "only challenge quests");
    assert_eq!(
        &body[..4],
        &[1, 0, 0, 1],
        "category menu id starts with the episode"
    );
    assert!(body[8..].starts_with(b"Challenge\0"));
    a.send(&menu_hover(gc_quest::QUESTS_EP1, 95)).await;
    let (h, body) = a.recv().await;
    assert_eq!(
        (h.command, h.flags),
        (0xA3, 53),
        "stage number for the times window"
    );
    assert!(body.starts_with(b"\tELong story 95"));
    a.send(&menu_choice(gc_quest::QUESTS_EP1, 90)).await; // a battle quest
    expect_message_box(&mut a, "does not exist").await;

    // The stage is played; its reported time goes into the rankings, once.
    a.send(&menu_choice(gc_quest::QUESTS_EP1, 95)).await;
    for _ in 0..4 {
        a.recv().await; // 0x44 and one chunk for each file
    }
    a.send(&packet(0xAC, 0, &[])).await;
    assert_eq!(a.recv().await.0.command, 0xAC);
    let time = (0x00FF_00FFu32 ^ 754).to_le_bytes();
    for _ in 0..2 {
        a.send(&item_cmd(0x95, 5, 0, &[(8, &time)])).await;
    }
    a.send(&gc::header_only(0x8A, 0)).await;
    assert_eq!(a.recv().await.0.command, 0x8A);
    tokio::time::sleep(Duration::from_millis(200)).await; // saved in the background
    let runs = rappy_server::challenge::rankings(&s.db.lock().unwrap(), 9).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(
        (runs[0].stage.as_str(), runs[0].time.as_str()),
        ("1c3", "0:12:34")
    );
    assert_eq!(runs[0].players, ["ALICE"]);
}

// --- info board and mid-session auto-reply --------------------------------------------------------------------------

/// Read a 0xD8 and return (name, message) per entry.
async fn expect_info_board(c: &mut Client) -> Vec<(Vec<u8>, Vec<u8>)> {
    let (h, body) = c.recv().await;
    assert_eq!((h.command, h.size), (0xD8, 0x8D4));
    let cstr = |b: &[u8]| b[..b.iter().position(|&x| x == 0).unwrap()].to_vec();
    (0..usize::from(h.flags))
        .map(|i| {
            let e = &body[i * 0xBC..(i + 1) * 0xBC];
            (cstr(&e[..0x10]), cstr(&e[0x10..]))
        })
        .collect()
}

fn text_packet(command: u8, text: &[u8]) -> Vec<u8> {
    let mut p = text.to_vec();
    p.push(0);
    while !p.len().is_multiple_of(4) {
        p.push(0);
    }
    packet(command, 0, &p)
}

#[tokio::test]
async fn info_boards_are_shown_to_the_room_and_can_be_rewritten() {
    let s = start().await;
    s.ship.lock().unwrap().word_filter = rappy_server::word_filter::WordFilter::new(&["darn"]);
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    let mut p = player_data("ALICE");
    p[4 + 0x550..4 + 0x550 + 9].copy_from_slice(b"\tEA here\0");
    a.enter_lobby_with(&p).await;
    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    b.enter_lobby("BOB").await;
    assert_eq!(a.recv().await.0.command, 0x68);

    b.send(&packet(0xD8, 0, &[])).await;
    assert_eq!(
        expect_info_board(&mut b).await,
        [
            (b"ALICE".to_vec(), b"\tEA here".to_vec()),
            (b"BOB".to_vec(), vec![])
        ]
    );

    a.send(&text_packet(0xD9, b"\tEdarn busy")).await;
    a.send(&gc::header_only(0x8A, 0)).await; // round trip: applied before B asks
    assert_eq!(a.recv().await.0.command, 0x8A);
    b.send(&packet(0xD8, 0, &[])).await;
    assert_eq!(
        expect_info_board(&mut b).await[0].1,
        b"\tE**** busy",
        "word filter applies"
    );
}

#[tokio::test]
async fn auto_reply_can_be_set_and_cleared_mid_session() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;

    b.send(&text_packet(0xC7, b"\tEbrb")).await;
    b.send(&gc::header_only(0x8A, 0)).await;
    assert_eq!(b.recv().await.0.command, 0x8A);
    a.send(&mail(GC_BOB, b"\tEhi")).await;
    expect_mail(&mut b).await;
    assert_eq!(expect_mail(&mut a).await.2, b"\tEbrb");

    // Stored too: it answers while B is offline.
    b.send(&gc::header_only(0x05, 0)).await;
    assert_eq!(a.recv().await.0.command, 0x69);
    tokio::time::sleep(Duration::from_millis(1100)).await; // mail rate limit
    a.send(&mail(GC_BOB, b"\tEthere?")).await;
    assert_eq!(expect_mail(&mut a).await.2, b"\tEbrb");
    assert!(expect_text(&mut a).await.contains("offline"));

    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    b.enter_lobby_with(&player_data_auto_reply("BOB", b"\tEold"))
        .await;
    assert_eq!(a.recv().await.0.command, 0x68);
    assert_eq!(
        expect_mail(&mut b).await.2,
        b"\tEthere?",
        "kept while B was away"
    );
    b.send(&gc::header_only(0xC8, 0)).await; // switched off
    b.send(&gc::header_only(0x8A, 0)).await;
    assert_eq!(b.recv().await.0.command, 0x8A);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    a.send(&mail(GC_BOB, b"\tEx")).await;
    expect_mail(&mut b).await;
    a.expect_silence().await; // no auto-reply any more
}

// --- lobby arrows ---------------------------------------------------------------------------------------------------

/// Read a 0x88 and return (guild card, colour) per entry.
async fn expect_arrows(c: &mut Client) -> Vec<(u32, u32)> {
    let (h, body) = c.recv().await;
    assert_eq!((h.command, h.size), (0x88, 0xC4));
    (0..usize::from(h.flags))
        .map(|i| {
            let e = &body[i * 0x0C..(i + 1) * 0x0C];
            let u = |o: usize| u32::from_le_bytes(e[o..o + 4].try_into().unwrap());
            assert_eq!(u(0), 0x0001_0000);
            (u(4), u(8))
        })
        .collect()
}

#[tokio::test]
async fn lobby_arrows_are_set_shared_and_resent_to_joiners() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;

    a.send(&gc::header_only(0x89, 4)).await; // yellow
    for c in [&mut a, &mut b] {
        assert_eq!(expect_arrows(c).await, [(GC_ALICE, 4), (GC_BOB, 0)]);
    }

    // B shows itself (6x22): relayed, then everyone gets the arrows again so B does not miss them.
    b.send(&game_cmd(0x60, 0, 0x22, 1, 1)).await;
    assert_eq!(a.recv().await.0.command, 0x60);
    for c in [&mut a, &mut b] {
        assert_eq!(expect_arrows(c).await, [(GC_ALICE, 4), (GC_BOB, 0)]);
    }

    b.send(&chat_packet(b"\tE$arrow Pink")).await;
    for c in [&mut a, &mut b] {
        assert_eq!(expect_arrows(c).await, [(GC_ALICE, 4), (GC_BOB, 8)]);
    }
    assert!(expect_text(&mut b).await.contains("Arrow set"));
    b.send(&chat_packet(b"\tE$arrow mauve")).await;
    assert!(expect_text(&mut b).await.contains("Colours: red"));

    // In a game arrows are kept but not sent.
    a.send(&create_game(b"\tEg", b"", 0, 1)).await;
    assert_eq!(a.recv().await.0.command, 0x64);
    assert_eq!(b.recv().await.0.command, 0x69);
    a.send(&gc::header_only(0x89, 1)).await;
    a.send(&chat_packet(b"\tE$arrow red")).await;
    assert!(expect_text(&mut a).await.contains("only"));
    a.expect_silence().await;
    b.expect_silence().await;
}

/// Orange arrow and name for moderators, for nobody else, and `$gm` (newserv and the client know no GM marker; the
/// colours follow Schtserv's published rules).
#[tokio::test]
async fn moderators_are_marked_and_nobody_can_pose_as_one() {
    const WHITE: u32 = 0xFFFF_FFFF;
    const ORANGE: u32 = 0xFFFF_8000;
    let color = |body: &[u8], entry: usize| {
        let at = 0x0C + entry * 0x43C + 32 + 0x388;
        u32::from_le_bytes(body[at..at + 4].try_into().unwrap())
    };
    let s = start().await;
    set_role(&s, "alice", "moderator");
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.enter_lobby("ALICE").await;

    // Bob's character has an orange name; the lobby sees it white, and Alice's orange.
    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    let mut data = player_data("BOB");
    data[4 + 0x388..4 + 0x38C].copy_from_slice(&ORANGE.to_le_bytes());
    b.send(&data).await;
    b.expect_main_menu().await;
    b.send(&menu_select(
        gc_game::MAIN_MENU_ID,
        gc_game::MAIN_GO_TO_LOBBY,
    ))
    .await;
    assert_eq!(b.recv().await.0.command, 0x83);
    let (h, body) = b.recv().await;
    assert_eq!((h.command, h.flags), (0x67, 2));
    assert_eq!((color(&body, 0), color(&body, 1)), (ORANGE, WHITE));
    let (h, body) = a.recv().await;
    assert_eq!((h.command, color(&body, 0)), (0x68, WHITE));

    // The orange arrow: Alice's without asking, not Bob's by packet or by command.
    b.send(&gc::header_only(0x89, 7)).await;
    for c in [&mut a, &mut b] {
        assert_eq!(expect_arrows(c).await, [(GC_ALICE, 7), (GC_BOB, 0)]);
    }
    b.send(&chat_packet(b"\tE$arrow orange")).await;
    assert!(expect_text(&mut b).await.contains("moderators"));
    b.send(&chat_packet(b"\tE$gm")).await;
    assert!(expect_text(&mut b).await.contains("Only moderators"));

    a.send(&chat_packet(b"\tE$gm")).await;
    assert_eq!(expect_text(&mut b).await, "\tEALICE is a GM");
    assert_eq!(expect_text(&mut a).await, "\tEALICE is a GM");
    assert!(expect_text(&mut a).await.contains("told"));

    a.send(&chat_packet(b"\tE$gm hide")).await;
    for c in [&mut a, &mut b] {
        assert_eq!(expect_arrows(c).await, [(GC_ALICE, 0), (GC_BOB, 0)]);
    }
    assert!(expect_text(&mut a).await.contains("off"));
    tokio::time::sleep(Duration::from_millis(1100)).await; // chat rate limit
    a.send(&chat_packet(b"\tE$gm show")).await;
    for c in [&mut a, &mut b] {
        assert_eq!(expect_arrows(c).await, [(GC_ALICE, 7), (GC_BOB, 0)]);
    }
    assert!(expect_text(&mut a).await.contains("on"));

    // A role taken away takes the arrow with it.
    set_role(&s, "alice", "player");
    for c in [&mut a, &mut b] {
        assert_eq!(expect_arrows(c).await, [(GC_ALICE, 0), (GC_BOB, 0)]);
    }
}

/// 0xD0 to `target` giving `items` (each filled with its number), with uninitialised memory in the unused entries.
fn trade_offer(target: u16, items: u8) -> Vec<u8> {
    let mut p = vec![0xAAu8; 4 + 0x20 * 0x14];
    p[0..2].copy_from_slice(&target.to_le_bytes());
    p[2..4].copy_from_slice(&u16::from(items).to_le_bytes());
    for i in 0..usize::from(items) {
        p[4 + i * 0x14..4 + (i + 1) * 0x14].fill(i as u8 + 1);
    }
    packet(0xD0, 0, &p)
}

#[tokio::test]
async fn trades_exchange_item_lists_through_the_server() {
    let s = start().await;
    let (mut a, mut b, _c) = game_of_two(&s).await;

    a.send(&trade_offer(1, 1)).await;
    assert_eq!(
        b.recv().await.0,
        Header {
            command: 0xD1,
            flags: 0,
            size: 4
        }
    );
    b.send(&trade_offer(0, 2)).await;
    for p in [&mut a, &mut b] {
        assert_eq!(p.recv().await.0.command, 0xD1, "both lists in");
    }
    a.send(&gc::header_only(0xD2, 0)).await;
    a.expect_silence().await; // B has not saved yet
    b.send(&gc::header_only(0xD2, 0)).await;
    for (p, me, items) in [(&mut a, 0u8, 2u8), (&mut b, 1, 1)] {
        let (h, body) = p.recv().await;
        assert_eq!((h.command, h.size), (0xD3, 0x288));
        assert_eq!(&body[..4], &[me, 0, items, 0], "the other side's items");
        assert_eq!(&body[4..16], &[1; 12]);
        assert_eq!(&body[16..20], &[0xFF; 4], "item id left to the client");
        let used = 4 + usize::from(items) * 0x14;
        assert!(
            body[used..].iter().all(|&x| x == 0),
            "no uninitialised memory passed on"
        );
        assert_eq!(
            p.recv().await.0,
            Header {
                command: 0xD4,
                flags: 1,
                size: 4
            }
        );
    }

    // Cancelled by the responder after both lists: both get 0xD4 0.
    a.send(&trade_offer(1, 1)).await;
    assert_eq!(b.recv().await.0.command, 0xD1);
    b.send(&trade_offer(0, 1)).await;
    assert_eq!(a.recv().await.0.command, 0xD1);
    assert_eq!(b.recv().await.0.command, 0xD1);
    b.send(&gc::header_only(0xD4, 0)).await;
    for p in [&mut a, &mut b] {
        assert_eq!(
            p.recv().await.0,
            Header {
                command: 0xD4,
                flags: 0,
                size: 4
            }
        );
    }
    b.send(&gc::header_only(0xD4, 0)).await; // repeated cancels are ignored
    b.send(&gc::header_only(0xD2, 0)).await; // and so is 0xD2 with no trade
    b.expect_silence().await;

    // A trade with oneself or an empty slot is refused at once.
    a.send(&trade_offer(0, 1)).await;
    assert_eq!(
        a.recv().await.0,
        Header {
            command: 0xD4,
            flags: 0,
            size: 4
        }
    );
    a.send(&trade_offer(3, 1)).await;
    assert_eq!(
        a.recv().await.0,
        Header {
            command: 0xD4,
            flags: 0,
            size: 4
        }
    );

    // The partner leaves mid-trade: the one left behind is cancelled when it confirms.
    a.send(&trade_offer(1, 1)).await;
    assert_eq!(b.recv().await.0.command, 0xD1);
    b.send(&trade_offer(0, 1)).await;
    assert_eq!(a.recv().await.0.command, 0xD1);
    assert_eq!(b.recv().await.0.command, 0xD1);
    b.send(&gc::header_only(0x05, 0)).await;
    assert_eq!(a.recv().await.0.command, 0x66);
    a.send(&gc::header_only(0xD2, 0)).await;
    assert_eq!(
        a.recv().await.0,
        Header {
            command: 0xD4,
            flags: 0,
            size: 4
        }
    );

    // Too many items is malformed.
    let mut bad = trade_offer(1, 1);
    bad[6..8].copy_from_slice(&33u16.to_le_bytes());
    a.send(&bad).await;
    a.expect_closed().await;
}

// --- admin console view ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_console_sees_floors_and_unsticks_players_but_players_cannot_warp_others() {
    let s = start().await;
    let (mut a, mut b, _c) = game_of_two(&s).await;

    let mut floor = game_cmd(0x60, 0, 0x1F, 2, 0);
    floor[8] = 3; // Cave 1
    a.send(&floor).await;
    assert_eq!(b.recv().await.0.command, 0x60, "relayed as before");
    let snap = s.ship.lock().unwrap().admin_snapshot();
    let alice = snap
        .players
        .iter()
        .find(|p| p.guild_card == GC_ALICE)
        .unwrap();
    assert_eq!(alice.floor.as_deref(), Some("Cave 1"));
    assert_eq!((alice.place.as_str(), alice.team.is_some()), ("q", true));
    let team = &snap.teams[0];
    assert_eq!((team.players.len(), team.quest.is_none()), (2, true));
    assert_eq!(team.players[0], GC_ALICE, "leader first");

    let mut warp = game_cmd(0x60, 0, 0x94, 2, 0);
    warp[8] = 1;
    a.send(&warp).await; // a client trying to warp everyone: dropped
    b.expect_silence().await;

    s.ship.lock().unwrap().warp_player(GC_BOB, 0).unwrap();
    let (h, body) = b.recv().await;
    assert_eq!((h.command, h.flags), (0x62, 1), "private to B's own client");
    assert_eq!(body, [0x94, 2, 0, 0, 0, 0, 0, 0]);
    assert!(
        s.ship.lock().unwrap().warp_player(GC_CARL, 0).is_err(),
        "C is in a lobby"
    );
}

#[tokio::test]
async fn a_quest_file_request_is_answered_not_available() {
    let s = start().await;
    let (mut a, _b, _c) = game_of_two(&s).await;
    let mut name = [0u8; 0x10];
    name[..9].copy_from_slice(b"maxatk.gb");
    a.send(&packet(0xD7, 0, &name)).await;
    assert_eq!(
        a.recv().await.0,
        Header {
            command: 0xD7,
            flags: 0,
            size: 4
        }
    );
}

#[tokio::test]
async fn solo_games_refuse_joiners_until_opened_again() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await;
    a.send(&create_game(b"\tEalone", b"", 0, 1)).await;
    assert_eq!(a.recv().await.0.command, 0x64);
    done_loading(&mut a).await;
    assert_eq!(b.recv().await.0.command, 0x69);

    a.send(&chat_packet(b"\tE$solo")).await;
    assert!(expect_text(&mut a).await.contains("One-person mode on"));
    assert!(s.ship.lock().unwrap().admin_snapshot().teams[0].solo);
    b.send(&select_game(1, b"")).await;
    expect_message_box(&mut b, "one-person").await;

    tokio::time::sleep(Duration::from_millis(1100)).await; // chat rate limit
    a.send(&chat_packet(b"\tE$solo")).await;
    assert!(expect_text(&mut a).await.contains("off"));
    b.send(&select_game(1, b"")).await;
    assert_eq!(b.recv().await.0.command, 0x64, "open again");
    assert_eq!(a.recv().await.0.command, 0x65);
    done_loading(&mut b).await;

    tokio::time::sleep(Duration::from_millis(1100)).await;
    a.send(&chat_packet(b"\tE$solo")).await;
    assert!(
        expect_text(&mut a).await.contains("alone"),
        "not with two players"
    );
}

#[tokio::test]
async fn the_leader_sets_the_levels_that_may_join() {
    let s = start().await;
    let (mut a, mut b, _) = pair(&s).await; // both level 1
    a.send(&create_game(b"\tElow", b"", 0, 1)).await;
    assert_eq!(a.recv().await.0.command, 0x64);
    done_loading(&mut a).await;
    assert_eq!(b.recv().await.0.command, 0x69);
    b.send(&chat_packet(b"\tE$minlevel 5")).await;
    assert!(expect_text(&mut b).await.contains("Only in a game"));

    let steps = [
        ("$minlevel 0", "from"),
        ("$minlevel abc", "from"),
        ("$minlevel 20", "20 or higher"),
        ("$maxlevel 10", "above the highest"),
        ("$maxlevel 80", "20-80"),
        ("$li", "20-80"),
    ];
    for (command, reply) in steps {
        a.send(&chat_packet(format!("\tE{command}").as_bytes()))
            .await;
        assert!(expect_text(&mut a).await.contains(reply), "{command}");
        tokio::time::sleep(Duration::from_millis(1100)).await; // chat rate limit
    }
    b.send(&select_game(1, b"")).await;
    expect_message_box(&mut b, "20-80").await;

    a.send(&chat_packet(b"\tE$minlevel")).await;
    assert!(expect_text(&mut a).await.contains("80 or lower"));
    b.send(&select_game(1, b"")).await;
    assert_eq!(b.recv().await.0.command, 0x64);
    assert_eq!(a.recv().await.0.command, 0x65);
    done_loading(&mut b).await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    b.send(&chat_packet(b"\tE$maxlevel 5")).await;
    assert!(expect_text(&mut b).await.contains("leader"));
}

#[tokio::test]
async fn ping_shows_the_delay_once() {
    let s = start().await;
    let (mut a, _b, _) = pair(&s).await;
    a.send(&chat_packet(b"\tE$ping")).await;
    assert_eq!(a.recv().await.0.command, 0x1D);
    tokio::time::sleep(Duration::from_millis(30)).await;
    a.send(&packet(0x1D, 0, &[])).await;
    let text = expect_text(&mut a).await;
    let ms: String = text
        .split("C6")
        .nth(1)
        .unwrap()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    assert!((30..5000).contains(&ms.parse::<u32>().unwrap()), "{text}");
    a.send(&packet(0x1D, 0, &[])).await; // an ordinary answer says nothing
    a.expect_silence().await;
}

#[tokio::test]
async fn exit_leaves_a_quest_or_the_lobby() {
    let s = start().await;
    let (_dir, idx) = quest_index();
    s.ship.lock().unwrap().quests = idx;
    let (mut a, mut b, _) = pair(&s).await;
    a.send(&create_game(b"\tEq", b"", 0, 2)).await;
    assert_eq!(a.recv().await.0.command, 0x64);
    done_loading(&mut a).await;
    assert_eq!(b.recv().await.0.command, 0x69);

    a.send(&chat_packet(b"\tE$exit")).await;
    assert!(expect_text(&mut a).await.contains("Quit Game"), "no quest");
    a.send(&menu_choice(gc_quest::QUESTS_EP2, 61)).await;
    for _ in 0..4 {
        a.recv().await; // 0x44 and one chunk for each file
    }
    a.send(&chat_packet(b"\tE$exit")).await;
    assert!(expect_text(&mut a).await.contains("still"));
    a.send(&packet(0xAC, 0, &[])).await;
    assert_eq!(a.recv().await.0.command, 0xAC);
    a.send(&chat_packet(b"\tE$exit")).await;
    let (h, body) = a.recv().await;
    assert_eq!((h.command, &body[..]), (0x60, &[0x73, 1, 0, 0][..]));

    b.send(&chat_packet(b"\tE$exit")).await;
    assert_eq!(b.recv().await.0.command, 0x69, "gone from the lobby");
    assert_eq!(b.recv().await.0.command, 0x07, "the main menu");
    b.send(&menu_choice(
        gc_game::MAIN_MENU_ID,
        gc_game::MAIN_GO_TO_LOBBY,
    ))
    .await;
    assert_eq!(b.recv().await.0.command, 0x83);
    assert_eq!(b.recv().await.0.command, 0x67, "and back in");
}

#[tokio::test]
async fn materials_are_counted() {
    let s = start().await;
    let mut a = connect(s.addr).await;
    a.log_in(ALICE).await;
    a.enter_lobby("ALICE").await;
    let mut p = player_data("ALICE");
    p[4 + 1] = 6; // HP: two points each
    let slot = |i: usize| 4 + 4 + i * 0x1C + 3;
    (p[slot(8)], p[slot(12)]) = (40, 7); // power and luck, in item slots that hold no item
    a.send(&p).await;
    a.send(&chat_packet(b"\tE$matcount")).await;
    let text = expect_text(&mut a).await;
    for line in ["HP: \tC63", "TP: \tC60", "Power: \tC640", "Luck: \tC67"] {
        assert!(text.contains(line), "{line}: {text}");
    }
}

// --- item tracking --------------------------------------------------------------------------------------------------

/// A 6x subcommand of `words` words with fields written at byte offsets.
fn item_cmd(sub: u8, words: u8, client: u8, fields: &[(usize, &[u8])]) -> Vec<u8> {
    let mut v = vec![0u8; usize::from(words) * 4];
    (v[0], v[1], v[2]) = (sub, words, client);
    for &(at, bytes) in fields {
        v[at..at + bytes.len()].copy_from_slice(bytes);
    }
    packet(0x60, 0, &v)
}

#[tokio::test]
async fn items_are_tracked_and_bad_item_commands_logged_or_blocked() {
    let s = start().await;
    let (mut a, mut b, _c) = game_of_two(&s).await;
    let mut weapon = [0u8; 0x14];
    weapon[1] = 1;
    weapon[12..16].copy_from_slice(&0x0001_0005u32.to_le_bytes());

    // A (leader) drops a weapon from an enemy; A's client hands it to B (6x59 for client 1).
    a.send(&item_cmd(0x5F, 11, 0, &[(4, &[1, 1]), (20, &weapon)]))
        .await;
    assert_eq!(b.recv().await.0.command, 0x60);
    a.send(&item_cmd(
        0x59,
        3,
        0,
        &[(4, &[1, 0]), (8, &0x0001_0005u32.to_le_bytes())],
    ))
    .await;
    assert_eq!(b.recv().await.0.command, 0x60);
    let items = s.ship.lock().unwrap().player_items(GC_BOB).unwrap();
    assert!(items.starts_with("00010005  Saber"), "{items}");
    assert_eq!(
        s.ship.lock().unwrap().admin_snapshot().teams[0].floor_items,
        0
    );

    // B drops an item it never had: logged and counted; still relayed while only watching.
    let bogus = item_cmd(0x2A, 6, 1, &[(8, &0x0BAD_0000u32.to_le_bytes())]);
    b.send(&bogus).await;
    assert_eq!(a.recv().await.0.command, 0x60, "watch mode relays");
    let bob = |s: &Server| {
        s.ship
            .lock()
            .unwrap()
            .admin_snapshot()
            .players
            .into_iter()
            .find(|p| p.guild_card == GC_BOB)
            .unwrap()
    };
    assert_eq!(bob(&s).item_warnings, 1);

    s.ship.lock().unwrap().item_enforce = true;
    b.send(&bogus).await;
    a.expect_silence().await; // enforced: not relayed
    assert_eq!(bob(&s).item_warnings, 2);

    let log = s.ship.lock().unwrap().admin_snapshot().item_warnings;
    assert_eq!(log.len(), 2);
    assert!(
        log[0].blocked && !log[1].blocked,
        "newest first: blocked, then logged"
    );
    assert_eq!(
        (
            log[1].guild_card,
            log[1].player.as_str(),
            log[1].team.as_str()
        ),
        (GC_BOB, "BOB", "q")
    );
    assert!(
        log[1].reason.contains("not in the player's inventory"),
        "{}",
        log[1].reason
    );
    let inv = s.ship.lock().unwrap().player_inventory(GC_BOB).unwrap();
    assert_eq!(
        (inv.len(), inv[0].kind, inv[0].id.as_str()),
        (1, "Saber", "00010005")
    );
    // The history says what became of the weapon, whoever's client reported it.
    let history = |s: &Server| -> Vec<(u32, String, String)> {
        let rows = s.ship.lock().unwrap().take_item_moves();
        rows.into_iter()
            .map(|r| (r.guild_card, r.what, r.note))
            .collect()
    };
    let seen = history(&s);
    let bobs: Vec<&str> = seen
        .iter()
        .filter(|r| r.0 == GC_BOB)
        .map(|r| r.1.as_str())
        .collect();
    assert_eq!(bobs, ["Joined team", "Picked up", "Suspicious", "Blocked"]);
    let character = |gc| s.ship.lock().unwrap().player_character(gc);
    let bob = character(GC_BOB).unwrap();
    assert_eq!(
        (bob.level, bob.stats.len(), bob.mag.is_none()),
        (1, 8, true)
    );
    assert!(character(0xDEAD).is_none(), "nobody");
    drop(b);
    a.recv().await; // 0x66
    let left = (GC_BOB, "Left team".to_string(), "with 1 item".to_string());
    assert_eq!(history(&s), [left]);
}

/// 6x5D: `amount` Meseta dropped as item `id` on floor 1.
fn meseta_drop(amount: u32, id: u32) -> Vec<u8> {
    let mut item = [0u8; 0x14];
    item[0] = 4;
    item[12..16].copy_from_slice(&id.to_le_bytes());
    item[16..20].copy_from_slice(&amount.to_le_bytes());
    item_cmd(0x5D, 10, 0, &[(4, &[1, 0]), (16, &item)])
}

#[tokio::test]
async fn more_meseta_than_anyone_can_carry_is_blocked() {
    let s = start().await;
    s.ship.lock().unwrap().item_enforce = true;
    let (mut a, mut b, _c) = game_of_two(&s).await;
    a.send(&meseta_drop(1_000_000, 0x0001_0000)).await;
    a.send(&meseta_drop(500, 0x0001_0001)).await;
    let (_, body) = b.recv().await;
    assert_eq!(body[0x20..0x24], 500u32.to_le_bytes(), "only the second");
    b.expect_silence().await;
}

#[tokio::test]
async fn a_joinable_quest_lets_players_in_and_sends_them_its_state() {
    let s = start().await;
    let (_dir, idx) = quest_index();
    s.ship.lock().unwrap().quests = idx;
    let (mut a, mut c, _) = pair(&s).await;
    a.send(&create_game(b"\tEq", b"", 0, 2)).await;
    assert_eq!(a.recv().await.0.command, 0x64);
    done_loading(&mut a).await;
    assert_eq!(c.recv().await.0.command, 0x69);
    a.send(&menu_choice(gc_quest::QUESTS_EP2, 61)).await;
    for _ in 0..4 {
        a.recv().await; // 0x44 and one chunk for each file
    }
    c.send(&select_game(1, b"")).await;
    expect_message_box(&mut c, "quest").await; // not while it starts
    a.send(&packet(0xAC, 0, &[])).await;
    assert_eq!(a.recv().await.0.command, 0xAC);
    a.send(&meseta_drop(500, 0x0001_0000)).await;
    a.send(&item_cmd(0x75, 3, 0, &[(4, &[0x23, 0x01])])).await;

    a.send(&gc::header_only(0x8A, 0)).await; // round trip so all of that is applied
    assert_eq!(a.recv().await.0.command, 0x8A);
    c.send(&select_game(1, b"")).await;
    assert_eq!(c.recv().await.0.command, 0x64);
    assert_eq!(a.recv().await.0.command, 0x65);
    // A's client announces itself to the newcomer; the server keeps it for later.
    const LEN: usize = rappy_protocol::gc_sync::PLAYER_LEN;
    let mut me = vec![0u8; LEN];
    me[0] = 0x70;
    me[4..8].copy_from_slice(&(LEN as u32).to_le_bytes());
    let mut forged = me.clone();
    forged[8] = 7; // not A's id: dropped, so the next thing C gets is A's own
    a.send(&packet(0x6D, 1, &forged)).await;
    me[0xD0 + 0x31] = 99; // no such class
    a.send(&packet(0x6D, 1, &me)).await;
    let (h, body) = c.recv().await;
    assert_eq!((h.command, body[8], body[0xD0 + 0x31]), (0x6D, 0, 0));

    c.send(&packet(0x6F, 0, &[])).await;
    assert_eq!(c.recv().await.0.command, 0xB1);
    c.send(&packet(0x99, 0, &[])).await;
    for command in [0x44, 0x13, 0x44, 0x13] {
        assert_eq!(c.recv().await.0.command, command);
    }
    c.send(&packet(0xAC, 0, &[])).await;
    assert_eq!(c.recv().await.0.command, 0x1D);
    assert_eq!(c.recv().await.0.command, 0xAC);
    a.expect_silence().await; // it already plays
    c.send(&packet(0x1D, 0, &[])).await;
    // The made-up quest has no map: only the items, the changed quest flag, and A.
    let (h, body) = c.recv().await;
    assert_eq!((h.command, h.flags, body[0]), (0x6D, 1, 0x6D));
    let (h, body) = c.recv().await;
    assert_eq!((h.command, h.flags), (0x6D, 1));
    assert_eq!(body[..10], [0x75, 3, 0, 0, 0x23, 1, 0, 0, 0, 0]);
    let (h, body) = c.recv().await;
    assert_eq!((h.command, body[0]), (0x6D, 0x70));
    c.send(&packet(0x1D, 0, &[])).await;
    c.expect_silence().await; // once
}

#[tokio::test]
async fn an_empty_team_that_stays_open_keeps_its_state() {
    let s = start().await;
    let (mut a, mut b, _c) = game_of_two(&s).await;
    b.send(&chat_packet(b"\tE$persist")).await;
    assert!(expect_text(&mut b).await.contains("leader"));
    for reply in ["closes", "stays open"] {
        a.send(&chat_packet(b"\tE$persist")).await;
        assert!(expect_text(&mut a).await.contains(reply));
        assert!(expect_text(&mut b).await.contains(reply));
        tokio::time::sleep(Duration::from_millis(1100)).await; // chat rate limit
    }
    a.send(&meseta_drop(500, 0x0001_0000)).await;
    assert_eq!(b.recv().await.0.command, 0x60);
    a.send(&item_cmd(0x75, 3, 0, &[(4, &[0x23, 0x01])])).await;
    assert_eq!(b.recv().await.0.command, 0x60);
    drop(a);
    assert_eq!(b.recv().await.0.command, 0x66);
    drop(b);
    let empty = || {
        let teams = s.ship.lock().unwrap().admin_snapshot().teams;
        teams.len() == 1 && teams[0].players.is_empty()
    };
    while !empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let mut c = connect(s.addr).await;
    c.log_in(ALICE).await;
    c.enter_lobby("ALICE").await;
    c.send(&select_game(1, b"")).await;
    let (h, body) = c.recv().await;
    assert_eq!((h.command, h.flags), (0x64, 1));
    assert_eq!(body.len() % 4, 0);
    assert_eq!(c.recv().await.0.command, 0x1D);
    c.send(&packet(0x1D, 0, &[])).await; // the game answers this while it loads
    let (h, body) = c.recv().await;
    assert_eq!((h.command, h.flags, body[0]), (0x6D, 0, 0x6D));
    let (_, body) = c.recv().await;
    assert_eq!(body[..6], [0x75, 3, 0, 0, 0x23, 1]);
    done_loading(&mut c).await;
    // The Meseta lies there under the server's first number, not its old one.
    let on_floor = || s.ship.lock().unwrap().admin_snapshot().teams[0].floor_items;
    for (id, left) in [(0x0001_0000u32, 1), (0xCC00_0000, 0)] {
        let pick = [(4, &[0, 0, 1, 0][..]), (8, &id.to_le_bytes()[..])];
        c.send(&item_cmd(0x59, 3, 0, &pick)).await;
        c.send(&gc::header_only(0x8A, 0)).await;
        assert_eq!(c.recv().await.0.command, 0x8A);
        assert_eq!(on_floor(), left);
    }

    c.send(&chat_packet(b"\tE$persist")).await;
    assert!(expect_text(&mut c).await.contains("closes"));
    drop(c);
    while !s.ship.lock().unwrap().admin_snapshot().teams.is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Drops made by the server, against the operator's imported data (skipped without it).
#[tokio::test]
async fn the_server_rolls_drops_once_per_enemy() {
    let content =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testing/server/content");
    let Some(maps) = rappy_server::map::MapFiles::load(&content).unwrap() else {
        return;
    };
    let s = start().await;
    {
        let mut ship = s.ship.lock().unwrap();
        ship.maps = Some(maps);
        ship.drop_tables = rappy_server::loot::DropTables::load(&content).unwrap();
        ship.drops.server = true;
        ship.drops.drop_rate = 1000.0;
    }
    let (mut a, mut b, _c) = game_of_two(&s).await;
    let request = |entity: u16| {
        let fields: [(usize, &[u8]); 3] = [(4, &[1, 0]), (6, &entity.to_le_bytes()), (0x14, &[1])];
        packet(0x62, 0, &item_cmd(0x60, 6, 0, &fields)[4..])
    };
    // The first 20 are the people in the city.
    for entity in 20..50 {
        b.send(&request(entity)).await;
    }
    b.send(&gc::header_only(0x8A, 0)).await; // marks the end of the answers
    let mut seen = 0;
    loop {
        let (h, body) = b.recv().await;
        if h.command == 0x8A {
            break;
        }
        assert_eq!((h.command, body[0], body[5]), (0x60, 0x5F, 1));
        assert_eq!(a.recv().await.1, body, "everyone sees the same item");
        assert_eq!(body[0x20..0x24], (0xCC00_0000u32 + seen).to_le_bytes());
        seen += 1;
    }
    assert!(seen >= 15, "nearly every enemy drops at this rate: {seen}");
    let on_floor = s.ship.lock().unwrap().admin_snapshot().teams[0].floor_items;
    assert_eq!(on_floor, seen as usize);
    for entity in 20..50 {
        b.send(&request(entity)).await; // each only once
    }
    a.send(&item_cmd(0x5F, 11, 0, &[(4, &[1, 1])])).await; // nor the leader's own drops
    a.expect_silence().await;
    b.expect_silence().await;
}

#[tokio::test]
async fn the_item_keeping_quest_comes_before_the_character_request() {
    let s = start().await;
    s.ship.lock().unwrap().keep_unequipped = true;
    let mut a = connect(s.addr).await;
    assert_eq!(a.verify(ALICE.1, ALICE.2, PLUS).await.flags, 0);
    a.login_9e(ALICE.1, ALICE.2).await;
    let mut got = Vec::new();
    while got.last() != Some(&gc_quest::CMD_QUEST_BARRIER) {
        got.push(a.recv().await.0.command);
    }
    assert_eq!(got, [0x04, 0x44, 0x13, 0x44, 0x13, 0xAC]);

    // What the game sends while it runs the quest: acknowledgements, the save request, its report, the room name
    // request, then its character and the lobby it "returns" to.
    a.send(&packet(0x44, 0, &[0; 0x10])).await;
    a.send(&packet(0x13, 0, &[0; 0x10])).await;
    a.send(&packet(0xAC, 0, &[])).await;
    a.send(&packet(0x96, 0, &[0; 8])).await;
    let mut report = [0; 0x28];
    report[0] = 1;
    a.send(&packet(0xAA, 0, &report)).await;
    a.send(&packet(0x8A, 0, &[])).await;
    assert_eq!(a.recv().await.0.command, 0x8A, "nothing else was answered");
    a.send(&packet(0x6F, 0, &[])).await;
    let mut leave = player_data("Alice");
    leave[0] = 0x98;
    a.send(&leave).await;
    a.expect_silence().await;
    a.send(&lobby_change(1)).await;
    assert_eq!(a.recv().await.0.command, 0x97);
    assert_eq!(a.recv().await.0.command, 0x95);

    a.enter_lobby("Alice").await; // through the main menu, as without the quest
}

#[tokio::test]
async fn a_game_that_does_not_take_the_item_keeping_quest_still_logs_in() {
    let s = start().await;
    {
        let mut ship = s.ship.lock().unwrap();
        ship.keep_unequipped = true;
        ship.keep_items_wait = Duration::from_millis(200);
    }
    // Ignores the quest: the login goes on after the wait.
    let mut a = connect(s.addr).await;
    assert_eq!(a.verify(ALICE.1, ALICE.2, PLUS).await.flags, 0);
    a.login_9e(ALICE.1, ALICE.2).await;
    for want in [0x04, 0x44, 0x13, 0x44, 0x13, 0xAC, 0x95] {
        assert_eq!(a.recv().await.0.command, want);
    }
    a.enter_lobby("Alice").await;

    // Crashes on it: the next login goes without, the one after tries again.
    let mut b = connect(s.addr).await;
    assert_eq!(b.verify(BOB.1, BOB.2, PLUS).await.flags, 0);
    b.login_9e(BOB.1, BOB.2).await;
    assert_eq!(b.recv().await.0.command, 0x04);
    assert_eq!(b.recv().await.0.command, 0x44);
    drop(b);
    let mut b = connect(s.addr).await;
    b.log_in(BOB).await;
    drop(b);
    let mut b = connect(s.addr).await;
    assert_eq!(b.verify(BOB.1, BOB.2, PLUS).await.flags, 0);
    b.login_9e(BOB.1, BOB.2).await;
    assert_eq!(b.recv().await.0.command, 0x04);
    assert_eq!(b.recv().await.0.command, 0x44);
}

#[tokio::test]
async fn an_operator_puts_an_item_at_a_players_feet() {
    let s = start().await;
    let (mut a, mut b, _c) = game_of_two(&s).await;
    let monomates = rappy_server::items::create([3, 0, 0], 5).unwrap();
    let give = |gc| s.ship.lock().unwrap().give_items(gc, &[monomates], None);
    // Accounts are numbered in the order they are made: Bob is 2, Carl (in the lobby) 3.
    assert!(give(2).unwrap_err().contains("take a step"));
    assert!(give(3).unwrap_err().contains("not in a team"));

    let mut run = vec![0x42, 3, 1, 0];
    run.extend_from_slice(&12.5f32.to_le_bytes());
    run.extend_from_slice(&(-3.0f32).to_le_bytes());
    b.send(&packet(0x60, 0, &run)).await;
    assert_eq!(a.recv().await.0.command, 0x60);
    assert!(give(2).unwrap().contains("feet"));

    let (h, drop) = b.recv().await;
    assert_eq!((h.command, h.size), (0x60, 4 + 0x28));
    assert_eq!(drop[..8], [0x5D, 0x0A, 0, 0, 0, 0, 0, 0]);
    assert_eq!((&drop[8..12], &drop[12..16]), (&run[4..8], &run[8..12]));
    assert_eq!(drop[16..28], monomates[..12]);
    assert_eq!(a.recv().await.1, drop, "the whole team sees it");
    assert_eq!(b.recv().await.0.command, 0xB0, "told what it is");
    let moves = s.ship.lock().unwrap().take_item_moves();
    assert_eq!(moves.last().unwrap().what, "Given by admin");

    // A set lies spread out, and a floor holds only so much.
    let many = |n: usize| {
        let set = vec![monomates; n];
        s.ship
            .lock()
            .unwrap()
            .give_items(2, &set, Some("Supply crate"))
    };
    assert!(many(48).unwrap_err().contains("already lie"));
    assert!(many(2).unwrap().starts_with("Supply crate is at"));
    let (first, second) = (b.recv().await.1, b.recv().await.1);
    assert_eq!(first[8..16], run[4..12]);
    assert_ne!(first[8..16], second[8..16]);
    assert_ne!(first[28..32], second[28..32], "their own IDs");
    assert_eq!(b.recv().await.0.command, 0xB0, "told once");
    assert_eq!((a.recv().await.1, a.recv().await.1), (first, second));

    // On another floor the old position means nothing.
    let mut floor = vec![0x1F, 2, 1, 0];
    floor.extend_from_slice(&1u32.to_le_bytes());
    b.send(&packet(0x60, 0, &floor)).await;
    a.recv().await;
    assert!(give(2).is_err());
}
