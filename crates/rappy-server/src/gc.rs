//! GameCube Plus session on one connection (newserv does the same; no 0x19 redirect needed):
//! 0x17 → 0xDB → 0x9A, then 0x9E → 0x04 + 0x95, 0x61 → 0x07 main menu, 0x10 "Go to lobby" → lobby (0x83/0x67, others get
//! 0x68), lobby loop.
//! The optional ship port greets with 0x02 instead (what a GC gets after a redirect) and takes the licence from 0x9E:
//! 0x02 → 0x9E → 0x04 + 0x95, then the same session.
//! Flow and evidence: docs/research/PROTOCOL_FLOW_CATALOG.md §3.

use crate::characters;
use crate::identity::{self, GcCheck};
use crate::keep_items;
use crate::mod_commands;
use crate::moderation;
use crate::motd;
use crate::ship::{GameSettings, Outbox, Room, ShipHandle, chat_commands};
use rappy_protocol::cipher::V3Cipher;
use rappy_protocol::gc::{self, LicenseResult};
use rappy_protocol::gc_card;
use rappy_protocol::gc_game;
use rappy_protocol::gc_lobby::{self, LOBBY_COUNT, LOBBY_MENU_ID};
use rappy_protocol::gc_quest;
use rappy_protocol::gc_subcmd;
use rappy_protocol::gc_sync;
use rappy_protocol::gc_trade;
use rappy_protocol::header::{HEADER_LEN, Header, HeaderError};
use rusqlite::Connection;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, Semaphore, mpsc};
use tracing::{debug, info, warn};

pub type Db = Arc<Mutex<Connection>>;

/// sub_version sent by GC Ep I&II Plus (US); the Rappy client sends the same.
pub const GC_PLUS_US: u32 = 0x36;
/// Internal profile id stored with saved characters (docs/research/CLIENT_COMPATIBILITY_MATRIX.md).
const PROFILE: &str = "gc_ep12_plus";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);
// newserv's defaults: a client quiet for a while gets a 0x1D, which it answers; silent for a minute means gone.
// (The GC client does not ping on its own: a live player standing still was dropped at 2 minutes.)
const PING_CHECK: Duration = Duration::from_secs(15);
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Time for the `keep_items` quest to load, run and leave (under a second in Dolphin).
const PATCH_RUN: Duration = Duration::from_secs(60);
// Global cap on top of the per-IP limits (`IpLimits`).
const MAX_CONNECTIONS: usize = 256;
/// After the failed-login burst is used up, one more attempt per minute.
const FAILED_LOGIN_REFILL_PER_SEC: f64 = 1.0 / 60.0;
// Above this many tracked addresses, idle ones with no recent failures are dropped from the table.
const IP_TABLE_PRUNE_AT: usize = 1024;
/// Chat rate limit: bursts of up to 5 lines, then one more per second; extra lines are dropped.
const CHAT_BURST: f64 = 5.0;
const CHAT_PER_SEC: f64 = 1.0;
// Largest lobby burst is a few 0x32E0 joins; 256 queued packets is generous.
const OUTBOX_LEN: usize = 256;

#[derive(Debug, thiserror::Error)]
enum ConnError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("timed out waiting for the client")]
    Timeout,
    #[error("{0}")]
    Header(#[from] HeaderError),
    #[error("{0}")]
    Decode(#[from] gc::DecodeError),
    #[error("unexpected command {:#04x} size {:#x} in this state", got.command, got.size)]
    Unexpected { got: Header },
    #[error("0x9E credentials differ from the licence checked on this connection")]
    CredentialMismatch,
    #[error("guild card already online")]
    AlreadyOnline,
    #[error("all lobbies are full")]
    LobbiesFull,
    #[error("malformed game command (subcommand sizes do not add up)")]
    MalformedGameCommand,
    #[error("disconnected by the server (outgoing queue full, or moderation)")]
    Disconnected,
    #[error("random source failed: {0}")]
    Random(getrandom::Error),
    #[error("{0}")]
    Identity(#[from] identity::IdentityError),
    #[error("licence check task failed: {0}")]
    Join(#[from] tokio::task::JoinError),
}

/// Per-IP limits for one listener. Connections over a limit are closed before the handshake.
#[derive(Debug, Clone, Copy)]
pub struct IpLimits {
    /// Simultaneous connections from one address.
    pub connections: usize,
    /// Failed licence checks (bad serial or access key) allowed in a burst; refills one per minute.
    pub failed_logins: u32,
}

impl Default for IpLimits {
    fn default() -> Self {
        Self {
            connections: 8,
            failed_logins: 5,
        }
    }
}

struct PerIp {
    connections: usize,
    failures: TokenBucket,
}

type IpTable = Arc<Mutex<HashMap<IpAddr, PerIp>>>;

/// One admitted connection; dropping it gives the slot back.
struct IpSlot {
    table: IpTable,
    ip: IpAddr,
}

impl IpSlot {
    fn admit(table: &IpTable, ip: IpAddr, limits: IpLimits, now: Instant) -> Option<Self> {
        let mut t = table.lock().unwrap_or_else(|e| e.into_inner());
        if t.len() > IP_TABLE_PRUNE_AT {
            t.retain(|_, e| e.connections > 0 || !e.failures.full(now));
        }
        let e = t.entry(ip).or_insert_with(|| PerIp {
            connections: 0,
            failures: TokenBucket::new(limits.failed_logins.into(), FAILED_LOGIN_REFILL_PER_SEC),
        });
        if e.connections >= limits.connections {
            debug!(%ip, "per-IP connection limit reached; refusing");
            return None;
        }
        if !e.failures.ready(now) {
            debug!(%ip, "too many failed logins from this address; refusing");
            return None;
        }
        e.connections += 1;
        Some(Self {
            table: table.clone(),
            ip,
        })
    }

    fn login_failed(&self) {
        let mut t = self.table.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = t.get_mut(&self.ip) {
            let now = Instant::now();
            e.failures.take(now);
            if !e.failures.ready(now) {
                warn!(ip = %self.ip, "too many failed logins; refusing new connections from this address for a while");
            }
        }
    }
}

impl Drop for IpSlot {
    fn drop(&mut self) {
        let mut t = self.table.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = t.get_mut(&self.ip) {
            e.connections -= 1;
            if e.connections == 0 && e.failures.full(Instant::now()) {
                t.remove(&self.ip);
            }
        }
    }
}

/// How a listener greets: 0x17 then 0xDB (first connection), or 0x02 then 0x9E (ship, as after a redirect).
#[derive(Debug, Clone, Copy)]
enum Greeting {
    Login,
    Ship,
}

/// Accept loops for the login listener and the optional ship listener. They share the connection cap and the per-IP
/// table, so a second port gives no extra connections or failed logins. Never returns; accept errors are retried.
pub async fn serve(
    listener: TcpListener,
    ship_listener: Option<TcpListener>,
    db: Db,
    ship: ShipHandle,
    limits: IpLimits,
) {
    let limit = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let table = IpTable::default();
    if let Some(l) = ship_listener {
        ship.lock().unwrap_or_else(|e| e.into_inner()).ship_address = l.local_addr().ok();
        let (limit, table, db, ship) = (limit.clone(), table.clone(), db.clone(), ship.clone());
        tokio::spawn(accept_loop(
            l,
            Greeting::Ship,
            limit,
            table,
            db,
            ship,
            limits,
        ));
    }
    accept_loop(listener, Greeting::Login, limit, table, db, ship, limits).await;
}

async fn accept_loop(
    listener: TcpListener,
    greeting: Greeting,
    limit: Arc<Semaphore>,
    table: IpTable,
    db: Db,
    ship: ShipHandle,
    limits: IpLimits,
) {
    loop {
        let (sock, peer) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                warn!(error = %e, "accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Ok(permit) = limit.clone().try_acquire_owned() else {
            warn!(%peer, "connection limit reached; refusing");
            continue;
        };
        let ip = peer.ip().to_canonical();
        if ship
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_ip_banned(ip)
        {
            debug!(%peer, "address is banned; refusing");
            continue;
        }
        let Some(slot) = IpSlot::admit(&table, ip, limits, Instant::now()) else {
            continue;
        };
        // Send each packet at once. By default a small one waits until the game has confirmed the one before it.
        if let Err(e) = sock.set_nodelay(true) {
            debug!(%peer, error = %e, "could not turn off packet delay");
        }
        let (db, ship) = (db.clone(), ship.clone());
        tokio::spawn(async move {
            let _permit = permit;
            match handle(sock, peer, &slot, &db, &ship, greeting).await {
                Ok(()) => info!(%peer, "gc connection closed"),
                Err(e) => info!(%peer, error = %e, "gc connection closed"),
            }
        });
    }
}

/// What stage 1 proved on this connection.
struct Licence {
    account_id: i64,
    serial: String,
    access_key: String,
}

async fn handle(
    mut sock: TcpStream,
    peer: SocketAddr,
    slot: &IpSlot,
    db: &Db,
    ship: &ShipHandle,
    greeting: Greeting,
) -> Result<(), ConnError> {
    // "Meet" (0x41) falls back to the address this client reached when no public address is configured.
    let local = sock.local_addr()?;
    let server_key = getrandom::u32().map_err(ConnError::Random)?;
    let client_key = getrandom::u32().map_err(ConnError::Random)?;
    let (command, copyright) = match greeting {
        Greeting::Login => (gc::CMD_LOGIN_INIT, gc::PORT_MAP_COPYRIGHT),
        Greeting::Ship => (gc::CMD_LOBBY_INIT, gc::LOBBY_COPYRIGHT),
    };
    sock.write_all(&gc::server_init(command, copyright, server_key, client_key))
        .await?;
    let mut send = V3Cipher::new(server_key);
    let mut recv = V3Cipher::new(client_key);

    let checked = match greeting {
        Greeting::Login => {
            match check_licence(&mut sock, &mut send, &mut recv, peer, slot, db).await? {
                Some(licence) => Some(licence),
                None => return Ok(()),
            }
        }
        Greeting::Ship => None,
    };

    // 0x9E login: after 0xDB it must repeat the licence just checked; on the ship port it is the licence.
    let allowed = [
        (gc::CMD_LOGIN, (HEADER_LEN + gc::LOGIN_PAYLOAD) as u16),
        (
            gc::CMD_LOGIN,
            (HEADER_LEN + gc::LOGIN_EXTENDED_PAYLOAD) as u16,
        ),
    ];
    let (_, payload) = read_packet(&mut sock, &mut recv, &allowed, LOGIN_TIMEOUT).await?;
    let login = gc::Login::decode(&payload)?;
    let licence = match checked {
        Some(licence) => {
            if login.serial != licence.serial
                || login.access_key != licence.access_key
                || login.sub_version != GC_PLUS_US
            {
                return Err(ConnError::CredentialMismatch);
            }
            licence
        }
        // newserv on_9D_9E: the 0x9E's own serial and access key; refusals are 0x04 with its codes.
        None => {
            let (result, account) = verify_licence(
                db,
                &login.serial,
                &login.access_key,
                login.sub_version,
                peer,
                slot,
            )
            .await?;
            let Some(account_id) = account else {
                let code = match result {
                    LicenseResult::BadAccessKey => Some(gc::LOGIN_ERROR_BAD_ACCESS_KEY),
                    LicenseResult::BadSerial | LicenseResult::Suspended => {
                        Some(gc::LOGIN_ERROR_NO_ACCOUNT)
                    }
                    _ => None, // unsupported version: newserv has no code for it, so just close
                };
                if let Some(code) = code {
                    write_now(
                        &mut sock,
                        &mut send,
                        &gc::header_only(gc::CMD_SECURITY, code),
                    )
                    .await?;
                }
                return Ok(());
            };
            Licence {
                account_id,
                serial: login.serial.clone(),
                access_key: login.access_key.clone(),
            }
        }
    };
    let guild_card = u32::try_from(licence.account_id).expect("account ids fit in u32");
    // After "Meet" from a guild card search the client asks for that lobby or game; it goes there instead of the
    // main menu.
    let meet = match login.meet {
        Some((LOBBY_MENU_ID, item)) if (1..=LOBBY_COUNT as u32).contains(&item) => {
            Some(Room::Lobby(item as usize - 1))
        }
        Some((gc_game::GAME_MENU_ID, gid)) => Some(Room::Game(gid)),
        _ => None,
    };
    let serial = gc::parse_gc_serial(&licence.serial).expect("parsed in stage 1");
    let (tx, rx) = mpsc::channel(OUTBOX_LEN);
    let out = Outbox {
        tx,
        kill: Arc::new(Notify::new()),
    };
    if !ship
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .login(guild_card, slot.ip, out.clone())
    {
        write_now(
            &mut sock,
            &mut send,
            &gc::header_only(gc::CMD_SECURITY, gc::LOGIN_ERROR_ALREADY_LOGGED_IN),
        )
        .await?;
        return Err(ConnError::AlreadyOnline);
    }
    // From here on, `Session::drop` takes the client out of the ship on every exit path.
    let (mut rd, wr) = sock.into_split();
    tokio::spawn(writer(wr, send, rx));
    let heard = Arc::new(AtomicBool::new(true));
    let _pinger = AbortOnDrop(tokio::spawn(ping_when_quiet(
        out.clone(),
        heard.clone(),
        PING_CHECK,
    )));
    let mut s = Session {
        ship: ship.clone(),
        guild_card,
        place: None,
        out: out.clone(),
        save_enabled: false,
        db: db.clone(),
        serial,
        playing: None,
    };
    // Latest character from 0x61/0x98; None until the first 0x61 (which also brings up the main menu).
    let mut char_data: Option<Box<gc_lobby::CharData>> = None;
    let mut chat_limit = TokenBucket::new(CHAT_BURST, CHAT_PER_SEC);
    info!(%peer, guild_card, language = login.language, "GameCube login");
    s.lock().set_language(guild_card, login.language);
    // Apply an existing mute now rather than at the next enforcement tick (a pending kick is consumed and ignored:
    // it was meant for an earlier session).
    if let Some(states) = moderation::fetch(db, vec![guild_card]).await
        && let Some((_, st)) = states.first()
    {
        s.lock().set_muted(guild_card, st.muted);
        s.lock().set_moderator(guild_card, st.moderator);
    }
    let mut told_muted = false;
    // When `$ping` was typed, until the game answers.
    let mut ping_asked: Option<Instant> = None;
    // Which pre-lobby menu a closed message box (0xD6) returns to.
    let mut in_info_menu = false;
    // The download quest being sent from the main menu, for its 0xA7 acknowledgements.
    let mut downloading: Option<std::sync::Arc<crate::quests::Quest>> = None;

    // client_config is opaque to the client; nothing is stored in it yet (it matters once a redirect exists).
    out.send(gc::security(guild_card, &[0; 0x20]));
    // The `keep_items` quest comes first, if wanted; the login goes on at the 0x84 with which the game leaves it.
    // `in_patch` is when to stop waiting for that. A game that hangs or crashes on it can log in the next time.
    let mut in_patch = {
        let mut ship = s.lock();
        if !ship.keep_unequipped {
            None
        } else if ship.keep_items_failed.remove(&guild_card) {
            warn!(%peer, guild_card, "the item-keeping change did not finish last time: skipped for this login");
            None
        } else {
            ship.keep_items_failed.insert(guild_card);
            Some(Instant::now() + ship.keep_items_wait)
        }
    };
    let mut save_asked = false;
    if in_patch.is_some() {
        info!(%peer, guild_card, "sending the item-keeping change");
        for p in keep_items::packets() {
            out.send(p);
        }
    } else {
        out.send(gc::header_only(gc::CMD_REQUEST_PLAYER_DATA, 0).to_vec());
    }

    loop {
        let (h, mut payload) = {
            // Pinned: giving up on the quest must not lose a packet that is half read.
            let read = read_packet(&mut rd, &mut recv, &[], IDLE_TIMEOUT);
            tokio::pin!(read);
            loop {
                let give_up = in_patch.unwrap_or_else(Instant::now);
                tokio::select! {
                    r = &mut read => break r?,
                    () = out.kill.notified() => return Err(ConnError::Disconnected),
                    () = tokio::time::sleep_until(give_up.into()), if in_patch.is_some() => {
                        warn!(%peer, guild_card, "no answer to the item-keeping change: items are not protected");
                        in_patch = None;
                        out.send(gc::header_only(gc::CMD_REQUEST_PLAYER_DATA, 0).to_vec());
                    }
                }
            }
        };
        heard.store(true, Ordering::Relaxed);
        if h.command == gc::CMD_PING
            && let Some(asked) = ping_asked.take()
        {
            let ms = asked.elapsed().as_millis();
            let text = format!("\tEPing: \tC6{ms} ms\tC7");
            out.send(gc_game::text_message(text.as_bytes()));
        }
        let in_lobby = matches!(s.place, Some((Room::Lobby(_), _)));
        let in_game = matches!(s.place, Some((Room::Game(_), _)));
        match h.command {
            gc::CMD_LOGOUT => return Ok(()),
            gc_quest::CMD_FILE_CHUNK | gc_quest::CMD_OPEN_FILE | gc_quest::CMD_QUEST_BARRIER
                if in_patch.is_some() =>
            {
                // The game took the quest; loading and leaving it may take a slow disc drive a while.
                in_patch = Some(Instant::now() + PATCH_RUN);
            }
            gc_quest::CMD_QUEST_STATISTIC if in_patch.is_some() => {
                match keep_items::outcome(&payload) {
                    Some(keep_items::Outcome::Unknown) | None => {
                        warn!(%peer, guild_card, "the game is not the expected version: items are not protected");
                    }
                    Some(outcome) => info!(%peer, guild_card, ?outcome, "the game keeps all items"),
                }
            }
            gc_game::CMD_ROOM_NAME if in_patch.is_some() => out.send(gc_game::room_name(b"")),
            // The character comes with the 0x61 as usual; the memory card is written once the quest is over.
            gc_game::CMD_LEAVE_GAME if in_patch.is_some() => {}
            gc::CMD_SAVE_INFO if in_patch.is_some() => save_asked = true,
            gc_lobby::CMD_LOBBY_CHANGE if in_patch.is_some() => {
                in_patch = None;
                s.lock().keep_items_failed.remove(&guild_card);
                if save_asked {
                    s.save_enabled = true;
                    out.send(gc::enable_save().to_vec());
                }
                out.send(gc::header_only(gc::CMD_REQUEST_PLAYER_DATA, 0).to_vec());
            }
            // A player joining a running quest gets its files after the 0x99 and the game's state after the 0x1D
            // (`ship::join_quest`); otherwise these mean nothing.
            gc::CMD_SERVER_TIME_ACCEPTED if in_game => {
                s.lock().send_joined_quest(s.place.expect("in game"));
            }
            gc::CMD_PING if in_game => s.lock().sync_joiner(s.place.expect("in game")),
            gc::CMD_PING | gc::CMD_SERVER_TIME_ACCEPTED => {}
            gc::CMD_SAVE_INFO if !s.save_enabled => {
                s.save_enabled = true;
                out.send(gc::enable_save().to_vec());
            }
            gc::CMD_SERVER_TIME => out.send(gc::server_time(&server_time_text(SystemTime::now()))),
            gc_lobby::CMD_PLAYER_DATA => {
                let data = gc_lobby::decode_player_data(&payload)?;
                save_character(db, (serial, guild_card), h.flags, &payload, &data, peer).await;
                s.count_play_time(Some(gc_lobby::char_name(&data)));
                let first = char_data.is_none();
                s.lock()
                    .set_profile(guild_card, gc_lobby::char_name(&data), &payload);
                char_data = Some(data.clone());
                if let Some(place) = s.place {
                    s.lock().update_char_data(place, data);
                } else if first && let Some(want) = meet {
                    // A game that cannot be joined (gone, full, locked, in a quest) falls back to a lobby, as newserv.
                    let in_game = match want {
                        Room::Game(gid) => s
                            .lock()
                            .meet_into_game(gid, guild_card, data.clone(), out.clone())
                            .ok(),
                        Room::Lobby(_) => None,
                    };
                    let place = match (in_game, want) {
                        (Some(place), _) => place,
                        (None, Room::Lobby(i)) => s
                            .lock()
                            .join_lobby(Some(i), guild_card, data, out.clone(), true)
                            .ok_or(ConnError::LobbiesFull)?,
                        (None, Room::Game(_)) => s
                            .lock()
                            .join_lobby(None, guild_card, data, out.clone(), true)
                            .ok_or(ConnError::LobbiesFull)?,
                    };
                    info!(%peer, guild_card, ?place, "joined (meet user)");
                    s.place = Some(place);
                    deliver_mailbox(db, &s, guild_card).await;
                } else if first {
                    // The player picks "Go to lobby" (0x10) from here, as with newserv. A message of the day comes
                    // first; closing it (0xD6) brings the menu.
                    let live = motd::live(&s.lock());
                    out.send(match motd::current(db, &live).await {
                        Some(text) => gc_game::large_message_box(&text),
                        None => s.lock().main_menu(),
                    });
                }
            }
            gc_lobby::CMD_CHAT => {
                let message = gc_lobby::decode_chat(&payload)?;
                if let Some(place) = s.place
                    && !message.is_empty()
                {
                    // Commands share the chat rate limit (each one gets a reply); a mute stops only room chat.
                    if !chat_limit.take(Instant::now()) {
                        debug!(%peer, guild_card, "chat dropped (rate limit)");
                    } else {
                        match chat_commands::classify(message) {
                            chat_commands::Line::Command { name, args } => {
                                debug!(%peer, guild_card, command = %String::from_utf8_lossy(name), "chat command");
                                if name == b"exit" && matches!(place.0, Room::Lobby(_)) {
                                    s.place = None;
                                    s.lock().exit_to_menu(place, &out);
                                    continue;
                                }
                                if name == b"ping" {
                                    ping_asked = Some(Instant::now());
                                    out.send(gc::header_only(gc::CMD_PING, 0).to_vec());
                                    continue;
                                }
                                let reply = if mod_commands::is_mod_command(name) {
                                    mod_commands::run(db, ship, guild_card, place, name, args).await
                                } else {
                                    s.lock().run_command(place, name, args)
                                };
                                out.send(reply);
                            }
                            chat_commands::Line::Chat(_) if s.lock().is_muted(guild_card) => {
                                if !told_muted {
                                    told_muted = true;
                                    out.send(gc_game::message_box(b"\tEYou are muted."));
                                }
                            }
                            chat_commands::Line::Chat(text) => s.lock().chat(place, &text),
                        }
                    }
                }
            }
            gc_lobby::CMD_SET_ARROW => {
                if let Some(place) = s.place {
                    s.lock().set_arrow(place, guild_card, u32::from(h.flags));
                }
            }
            gc_card::CMD_CHOICE_OPTIONS => out.send(s.lock().choice_options()),
            gc_card::CMD_SET_CHOICE => {
                let (disabled, config) = gc_card::decode_choice(&payload)?;
                s.lock()
                    .set_choice(guild_card, (!disabled).then_some(config));
            }
            gc_card::CMD_CHOICE_SEARCH => {
                let (_, config) = gc_card::decode_choice(&payload)?;
                let ship = s.lock();
                let reconnect = meet_address(ship.public_address, ship.ship_address, local);
                out.send(ship.choice_search(guild_card, &config, reconnect));
            }
            gc_card::CMD_SET_BLOCKED => {
                let blocked = gc_card::decode_blocked(&payload)?;
                s.lock().set_blocked(guild_card, blocked);
            }
            gc_card::CMD_INFO_BOARD => {
                if let Some(place) = s.place {
                    let board = s.lock().info_board(place);
                    out.send(board);
                }
            }
            gc_card::CMD_WRITE_INFO_BOARD => {
                let text = gc_card::decode_text(&payload, gc_card::INFO_BOARD_LEN - 1)?;
                s.lock().set_info_board(guild_card, text);
            }
            gc_card::CMD_SET_AUTO_REPLY | gc_card::CMD_CLEAR_AUTO_REPLY => {
                let text = if h.command == gc_card::CMD_SET_AUTO_REPLY {
                    Some(gc_card::decode_text(&payload, gc_card::AUTO_REPLY_KEEP)?)
                        .filter(|t| !t.is_empty())
                } else {
                    None
                };
                let name = s.lock().set_auto_reply(guild_card, text);
                store_auto_reply(db, guild_card, name, text.map(<[u8]>::to_vec), peer).await;
            }
            gc_card::CMD_CARD_SEARCH => {
                let (searcher, target) = gc_card::decode_card_search(&payload)?;
                let reconnect = {
                    let ship = s.lock();
                    meet_address(ship.public_address, ship.ship_address, local)
                };
                if searcher != guild_card {
                    debug!(%peer, guild_card, searcher, "card search with a forged searcher dropped");
                } else if let Some(result) = s.lock().card_search(guild_card, target, reconnect) {
                    out.send(result);
                }
            }
            gc_card::CMD_SIMPLE_MAIL if char_data.is_some() => {
                let (to, text) = gc_card::decode_simple_mail(&payload)?;
                if s.lock().is_muted(guild_card) {
                    if !told_muted {
                        told_muted = true;
                        out.send(gc_game::message_box(b"\tEYou are muted."));
                    }
                } else if !chat_limit.take(Instant::now()) {
                    debug!(%peer, guild_card, "mail dropped (rate limit)");
                } else {
                    let sent = s.lock().mail(guild_card, to, text);
                    match sent {
                        crate::ship::Mail::Offline => {
                            // An offline player's stored auto-reply still answers (newserv `on_81`).
                            if let Some((name, text)) = stored_auto_reply(db, to).await
                                && let Some(p) =
                                    s.lock().auto_reply_mail(to, &name, guild_card, &text)
                            {
                                out.send(p);
                            }
                            let mail = s.lock().mail_for_storage(guild_card, text);
                            out.send(gc_game::text_message(if store_mail(db, to, mail).await {
                                b"\tEPlayer is offline.\nYour mail will be\ndelivered later."
                            } else {
                                b"\tEPlayer is offline."
                            }));
                        }
                        crate::ship::Mail::Blocked => {
                            debug!(%peer, guild_card, to, "mail blocked by recipient")
                        }
                        crate::ship::Mail::Delivered => {}
                    }
                }
            }
            gc_lobby::CMD_LOBBY_CHANGE => {
                let (menu, item) = gc_lobby::decode_lobby_change(&payload)?;
                if menu != LOBBY_MENU_ID || !(1..=LOBBY_COUNT as u32).contains(&item) {
                    continue;
                }
                let to = item as usize - 1;
                match (s.place, &char_data) {
                    (Some(place), _) if in_lobby => {
                        let new = s.lock().change_lobby(place, to);
                        s.place = Some(new);
                    }
                    // Back from a game (after 0x98): the client picks the lobby to load.
                    (None, Some(data)) => {
                        let place = s
                            .lock()
                            .join_lobby(Some(to), guild_card, data.clone(), out.clone(), false)
                            .ok_or(ConnError::LobbiesFull)?;
                        s.place = Some(place);
                    }
                    _ => {}
                }
            }
            gc_game::CMD_GAME_LIST if in_lobby => out.send(s.lock().game_list()),
            gc_game::CMD_CREATE_GAME if in_lobby => {
                let c = gc_game::CreateGame::decode(&payload)?;
                match game_settings(c) {
                    Ok(settings) => {
                        let place = s.place.expect("in lobby");
                        let new = s.lock().create_game(place, settings);
                        s.place = new;
                        info!(%peer, guild_card, place = ?s.place, "created game");
                    }
                    Err(msg) => out.send(gc_game::message_box(msg)),
                }
            }
            // Ship/block counter: back to the main menu (newserv `on_A0_A1`). newserv keeps the player in the lobby
            // and only tells them they left; here they leave for real, as the main menu exists only outside a room.
            gc_game::CMD_SHIP_SELECT | gc_game::CMD_BLOCK_SELECT if in_lobby => {
                let place = s.place.take().expect("in lobby");
                s.lock().exit_to_menu(place, &out);
            }
            // The same from the menus (after a download quest the client asks for the ship list again; newserv
            // answers 0xA0 in any state with the main menu).
            gc_game::CMD_SHIP_SELECT | gc_game::CMD_BLOCK_SELECT
                if s.place.is_none() && char_data.is_some() =>
            {
                in_info_menu = false;
                downloading = None;
                out.send(s.lock().main_menu());
            }
            // Main menu: logged in with a character but not in a lobby or game yet.
            gc_game::CMD_MENU_INFO if s.place.is_none() => {
                let (menu, item) = gc_game::decode_menu_info(&payload)?;
                let info = if is_download_menu(menu) {
                    s.lock().download_info(menu, item)
                } else {
                    s.lock().menu_info(menu, item)
                };
                if let Some(info) = info {
                    out.send(info);
                }
            }
            gc_game::CMD_MENU_SELECT if s.place.is_none() => {
                let (menu, item, _) = gc_game::decode_menu_select(h.flags, &payload)?;
                match (menu, item, &char_data) {
                    (gc_game::MAIN_MENU_ID, gc_game::MAIN_GO_TO_LOBBY, Some(data)) => {
                        let place = s
                            .lock()
                            .join_lobby(None, guild_card, data.clone(), out.clone(), true)
                            .ok_or(ConnError::LobbiesFull)?;
                        info!(%peer, guild_card, ?place, "joined lobby");
                        s.place = Some(place);
                        deliver_mailbox(db, &s, guild_card).await;
                        in_info_menu = false;
                    }
                    (gc_game::MAIN_MENU_ID, gc_game::MAIN_INFORMATION, _)
                        if !s.lock().information.is_empty() =>
                    {
                        let menu = s.lock().information_menu();
                        in_info_menu = true;
                        out.send(menu);
                    }
                    (gc_game::MAIN_MENU_ID, gc_game::MAIN_DISCONNECT, _) => return Ok(()),
                    (gc_game::MAIN_MENU_ID, gc_game::MAIN_DOWNLOAD_QUESTS, _) => {
                        out.send(s.lock().download_menu());
                    }
                    (menu, item, _) if is_download_menu(menu) => {
                        let choice = s.lock().download_select(menu, item);
                        match choice {
                            crate::ship::Download::Menu(p) => out.send(p),
                            crate::ship::Download::Quest(q) => {
                                info!(%peer, guild_card, quest = q.number, "download quest sent");
                                for p in crate::ship::start_download(&q) {
                                    out.send(p);
                                }
                                downloading = Some(q);
                            }
                            crate::ship::Download::Nothing => out
                                .send(gc_game::large_message_box(b"\tEThat quest does not exist.")),
                        }
                    }
                    (gc_game::MAIN_MENU_ID, gc_game::MAIN_CLEAR_LICENSE, _) => {
                        out.send(s.lock().clear_license_menu());
                        out.send(gc_game::ship_info(b"\tEAre you sure?"));
                    }
                    (gc_game::CLEAR_LICENSE_MENU_ID, gc_game::CLEAR_LICENSE_CANCEL, _) => {
                        out.send(s.lock().main_menu());
                    }
                    // The client forgets the licence on a "bad serial" answer, so the player can enter another
                    // (newserv `on_10_clear_license_confirmation`).
                    (gc_game::CLEAR_LICENSE_MENU_ID, gc_game::CLEAR_LICENSE_CONFIRM, _) => {
                        out.send(
                            gc::header_only(
                                gc::CMD_LICENSE_RESULT,
                                gc::LicenseResult::BadSerial as u8,
                            )
                            .to_vec(),
                        );
                        info!(%peer, guild_card, "licence cleared on request");
                        return Ok(());
                    }
                    (gc_game::INFO_MENU_ID, gc_game::INFO_GO_BACK, _) => {
                        in_info_menu = false;
                        out.send(s.lock().main_menu());
                    }
                    (gc_game::INFO_MENU_ID, i, _) if in_info_menu => {
                        let text = s.lock().information_text(i);
                        out.send(text.unwrap_or_else(|| {
                            gc_game::large_message_box(b"\tENo such information exists.")
                        }));
                    }
                    // Before the lobby only the large box works; its 0xD6 brings the menu back.
                    _ => out.send(gc_game::large_message_box(b"\tEIncorrect menu item.")),
                }
            }
            // A large message box was closed before the lobby: show the menu the player was in again (newserv on_D6).
            gc_game::CMD_LARGE_MESSAGE_CLOSED if s.place.is_none() && char_data.is_some() => {
                let ship = s.lock();
                out.send(if in_info_menu {
                    ship.information_menu()
                } else {
                    ship.main_menu()
                });
            }
            // Quests (in a game): menu, descriptions, choice, file acknowledgements, start barrier.
            gc_quest::CMD_QUEST_MENU => {
                if let Some(place) = s.place {
                    let reply = s.lock().quest_menu_open(place);
                    out.send(reply);
                }
            }
            gc_game::CMD_MENU_INFO if in_game => {
                let (menu, item) = gc_game::decode_menu_info(&payload)?;
                let place = s.place.expect("in game");
                if let Some(info) = s.lock().quest_menu_info(place, menu, item) {
                    out.send(info);
                }
            }
            gc_game::CMD_MENU_SELECT if in_game => {
                let (menu, item, _) = gc_game::decode_menu_select(h.flags, &payload)?;
                let place = s.place.expect("in game");
                let reply = s.lock().quest_menu_select(place, menu, item);
                if let Some(reply) = reply {
                    out.send(reply);
                } else {
                    info!(%peer, guild_card, quest = item, "quest chosen");
                }
            }
            gc_quest::CMD_QUEST_MENU_CLOSED if in_game => {
                s.lock().quest_menu_closed(s.place.expect("in game"));
            }
            gc_quest::CMD_FILE_CHUNK if in_game => {
                let name = gc_quest::decode_file_ack(&payload)?;
                s.lock()
                    .quest_chunk_ack(s.place.expect("in game"), name, h.flags);
            }
            // Download quest chunks are acknowledged one by one; each releases the chunk 4 places further on.
            gc_quest::CMD_DOWNLOAD_CHUNK if s.place.is_none() => {
                let name = gc_quest::decode_file_ack(&payload)?;
                if let Some(next) = downloading
                    .as_deref()
                    .and_then(|q| crate::ship::download_chunk(q, name, h.flags))
                {
                    out.send(next);
                }
            }
            gc_quest::CMD_OPEN_DOWNLOAD => {
                gc_quest::decode_file_ack(&payload)?;
            }
            // A quest asked for a file (Maximum Attack 2, Pioneer Warehouse). shortcut: no files are served (they
            // are GBA programs, game data); serve operator-supplied ones from the content dir if a quest needs them.
            gc_quest::CMD_FILE_REQUEST => {
                debug!(%peer, guild_card, "quest file request answered: not available");
                out.send(gc::header_only(gc_quest::CMD_FILE_REQUEST, 0).to_vec());
            }
            // The client confirms each 0x44; nothing to do but check its shape.
            gc_quest::CMD_OPEN_FILE => {
                gc_quest::decode_file_ack(&payload)?;
            }
            gc_quest::CMD_QUEST_BARRIER if in_game => {
                s.lock().quest_ready(s.place.expect("in game"))
            }
            // Item trades between two players in a game.
            gc_trade::CMD_TRADE_ITEMS if in_game => {
                let offer = gc_trade::decode_offer(&payload)?;
                s.lock().trade_offer(s.place.expect("in game"), offer);
            }
            gc_trade::CMD_TRADE_READY if in_game => {
                if s.lock().trade_ready(s.place.expect("in game")) {
                    info!(%peer, guild_card, "trade completed");
                }
            }
            gc_trade::CMD_TRADE_DONE if in_game => {
                s.lock().trade_cancel(s.place.expect("in game"));
            }
            // A quest reported a statistic and waits to be called back (newserv on_AA; no statistics are kept).
            gc_quest::CMD_QUEST_STATISTIC if in_game => {
                let label = gc_quest::decode_statistic(&payload)?;
                if s.lock().quest_loaded(s.place.expect("in game")) {
                    out.send(gc_quest::call_label(label));
                }
            }
            gc_game::CMD_MENU_SELECT if in_lobby => {
                let (menu, item, password) = gc_game::decode_menu_select(h.flags, &payload)?;
                if menu == gc_game::GAME_MENU_ID {
                    let place = s.place.expect("in lobby");
                    let result = s.lock().join_game(place, item, &password);
                    match result {
                        Ok(new) => {
                            info!(%peer, guild_card, place = ?new, "joined game");
                            s.place = Some(new);
                        }
                        Err(e) => out.send(gc_game::message_box(&e.message())),
                    }
                }
            }
            gc_game::CMD_DONE_LOADING => {
                if let Some(place) = s.place {
                    let joins_quest = s.lock().done_loading(place);
                    if joins_quest {
                        info!(%peer, guild_card, "joining a quest in progress");
                        out.send(gc::server_time(&server_time_text(SystemTime::now())));
                    }
                }
            }
            gc_game::CMD_LEAVE_GAME => {
                let data = gc_lobby::decode_player_data(&payload)?;
                save_character(db, (serial, guild_card), h.flags, &payload, &data, peer).await;
                s.count_play_time(Some(gc_lobby::char_name(&data)));
                s.lock()
                    .set_profile(guild_card, gc_lobby::char_name(&data), &payload);
                char_data = Some(data);
                if let Some(place @ (Room::Game(_), _)) = s.place {
                    s.lock().leave(place);
                    s.place = None; // the client sends 0x84 when it is ready to load a lobby
                }
            }
            gc_game::CMD_ROOM_NAME => {
                if let Some(place) = s.place {
                    out.send(s.lock().room_name(place));
                }
            }
            // Game commands: 0x60/0x6C to the whole room, 0x62/0x6D to the client in `flags`.
            // Every subcommand must pass `gc_subcmd::check` (framing, known id, room type, sender id, privacy,
            // indexes in range).
            0x60 | 0x6C | 0x62 | 0x6D => {
                if let Some(place) = s.place {
                    let private = matches!(h.command, 0x62 | 0x6D);
                    let sender = gc_subcmd::Sender {
                        client_id: place.1,
                        in_game: matches!(place.0, Room::Game(_)),
                        private,
                    };
                    match gc_subcmd::check(&payload, sender) {
                        Ok(()) => {
                            let mut ship = s.lock();
                            gc_sync::set_name_color(&mut payload, ship.is_marked(guild_card));
                            let mut packet = h.encode().to_vec();
                            packet.extend_from_slice(&payload);
                            let relay = ship.observe(place, guild_card, &payload, private);
                            for run in ship.take_finished_stages() {
                                save_stage(db, run);
                            }
                            if relay {
                                ship.relay(place, &packet, private.then_some(h.flags));
                            }
                            if let Some(floor) = gc_subcmd::reported_floor(&payload) {
                                ship.set_floor(guild_card, floor);
                            }
                            if let Some(at) = gc_subcmd::reported_position(&payload) {
                                ship.set_position(guild_card, at);
                            }
                            // A joiner made itself visible: now it takes arrow colours (newserv sends them here).
                            if !private && gc_lobby::SUB_SET_VISIBLE.contains(&payload[0]) {
                                ship.send_arrows(place.0);
                            }
                        }
                        Err(gc_subcmd::Reject::Malformed) => {
                            return Err(ConnError::MalformedGameCommand);
                        }
                        Err(reason) => debug!(%peer, guild_card, ?reason, "game command dropped"),
                    }
                }
            }
            other => debug!(%peer, command = other, size = h.size, "ignored command"),
        }
    }
}

/// Validate a 0xC1 and add server-side randomness. Err = message-box text for the player.
fn game_settings(c: gc_game::CreateGame) -> Result<GameSettings, &'static [u8]> {
    if c.name.is_empty() {
        return Err(b"\tEPlease enter a game name.");
    }
    if c.difficulty > 3 || !(1..=2).contains(&c.episode) {
        return Err(b"\tEInvalid game settings.");
    }
    // Battle wins if both flags are set (newserv `on_C1`).
    let mode = if c.battle != 0 {
        crate::quests::Mode::Battle
    } else if c.challenge != 0 {
        crate::quests::Mode::Challenge
    } else {
        crate::quests::Mode::Normal
    };
    let counts = &gc_game::VARIATION_COUNTS[usize::from(c.episode - 1)];
    let mut variations = [0u32; 32];
    for (v, &n) in variations.iter_mut().zip(counts) {
        if n > 1 {
            *v = random_u32() % n;
        }
    }
    Ok(GameSettings {
        name: c.name,
        password: c.password,
        difficulty: c.difficulty,
        episode: c.episode,
        variations,
        random_seed: random_u32(),
        mode,
    })
}

/// OS randomness for game layouts and seeds. These only shape gameplay, so a failed OS source is not fatal.
fn random_u32() -> u32 {
    getrandom::u32().unwrap_or_default()
}

/// Quest menu ids, which outside a game mean the download quest menus (newserv uses the same ids for both).
fn is_download_menu(menu: u32) -> bool {
    matches!(
        menu,
        gc_quest::CATEGORIES_EP1 | gc_quest::QUESTS_EP1 | gc_quest::QUESTS_EP2
    )
}

/// Address a "Meet" reconnect points at. The game sends whom to meet only after the ship listener's 0x02 greeting
/// (pso-decomp `TProtocol::handle_cmd_02`; `send_login_9e_extended`, used after 0x17, leaves it zero), so the port is
/// the ship listener's if there is one. The IP is the public address's, else the ship listener's own, else the one
/// the player connected to.
fn meet_address(
    public: Option<std::net::SocketAddrV4>,
    ship: Option<std::net::SocketAddr>,
    local: std::net::SocketAddr,
) -> std::net::SocketAddrV4 {
    let own = match ship {
        Some(s) if s.ip().is_unspecified() => std::net::SocketAddr::new(local.ip(), s.port()),
        Some(s) => s,
        None => local,
    };
    match (public, own.ip().to_canonical()) {
        (Some(a), _) if ship.is_some() => std::net::SocketAddrV4::new(*a.ip(), own.port()),
        (Some(a), _) => a,
        (None, std::net::IpAddr::V4(ip)) => std::net::SocketAddrV4::new(ip, own.port()),
        // The client has no IPv6; "Meet" cannot work, but the location is still useful.
        (None, std::net::IpAddr::V6(_)) => std::net::SocketAddrV4::new(0.into(), 0),
    }
}

/// Keep a mail for an offline player; false if it was not kept (no such account, mailbox full, database error).
async fn store_mail(db: &Db, to: u32, mail: crate::mailbox::Stored) -> bool {
    let db = db.clone();
    let stored = tokio::task::spawn_blocking(move || {
        crate::mailbox::store(&db.lock().unwrap_or_else(|e| e.into_inner()), to, &mail)
    })
    .await;
    match stored {
        Ok(Ok(kept)) => kept,
        Ok(Err(e)) => {
            warn!(error = %e, "mail store failed");
            false
        }
        Err(e) => {
            warn!(error = %e, "mail store task failed");
            false
        }
    }
}

/// Deliver mail kept while the player was offline, once they are in a lobby or game. Errors are logged; the mail
/// stays stored only if taking it failed.
async fn deliver_mailbox(db: &Db, s: &Session, guild_card: u32) {
    let db = db.clone();
    let taken = tokio::task::spawn_blocking(move || {
        crate::mailbox::take(
            &mut db.lock().unwrap_or_else(|e| e.into_inner()),
            guild_card,
        )
    })
    .await;
    match taken {
        Ok(Ok(mails)) if !mails.is_empty() => {
            debug!(guild_card, count = mails.len(), "delivering stored mail");
            s.lock().deliver_stored_mail(guild_card, &mails);
        }
        Ok(Ok(_)) => {}
        Ok(Err(e)) => warn!(guild_card, error = %e, "mailbox read failed"),
        Err(e) => warn!(guild_card, error = %e, "mailbox read task failed"),
    }
}

/// Keep an auto-reply changed with 0xC7/0xC8 for offline replies. A failed write is logged, never fatal.
async fn store_auto_reply(
    db: &Db,
    account_id: u32,
    name: Vec<u8>,
    text: Option<Vec<u8>>,
    peer: SocketAddr,
) {
    let db = db.clone();
    let stored = tokio::task::spawn_blocking(move || {
        let conn = db.lock().unwrap_or_else(|e| e.into_inner());
        characters::set_auto_reply(&conn, account_id, &name, text.as_deref())
    })
    .await;
    match stored {
        Ok(Ok(())) => {}
        Ok(Err(e)) => warn!(%peer, error = %e, "auto-reply save failed"),
        Err(e) => warn!(%peer, error = %e, "auto-reply save task failed"),
    }
}

/// (character name, auto-reply) last reported by an account; None if it has none or on a database error.
async fn stored_auto_reply(db: &Db, account_id: u32) -> Option<(Vec<u8>, Vec<u8>)> {
    let db = db.clone();
    let found = tokio::task::spawn_blocking(move || {
        characters::auto_reply(&db.lock().unwrap_or_else(|e| e.into_inner()), account_id)
    })
    .await;
    match found {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            warn!(error = %e, "auto-reply lookup failed");
            None
        }
        Err(e) => {
            warn!(error = %e, "auto-reply lookup task failed");
            None
        }
    }
}

/// Record the character server-side (`characters.rs`). A failed save is logged, never fatal to the session.
/// Also remembers the account's character name and auto-reply, for auto-replies while it is offline.
async fn save_character(
    db: &Db,
    (serial, account_id): (u32, u32),
    format: u8,
    payload: &[u8],
    data: &gc_lobby::CharData,
    peer: SocketAddr,
) {
    let db = db.clone();
    let stored = payload[..characters::STORED_LEN].to_vec(); // decode_player_data already checked the length
    let name = gc_lobby::char_name(data).to_vec();
    let auto_reply = gc_card::auto_reply(payload).map(<[u8]>::to_vec);
    let saved = tokio::task::spawn_blocking(move || {
        let conn = db.lock().unwrap_or_else(|e| e.into_inner());
        let src = characters::Source {
            serial,
            profile: PROFILE,
            sub_version: GC_PLUS_US,
            format,
        };
        characters::save_gc_character(&conn, &src, &stored)?;
        characters::set_auto_reply(&conn, account_id, &name, auto_reply.as_deref())
    })
    .await;
    match saved {
        Ok(Ok(())) => {}
        Ok(Err(e)) => warn!(%peer, error = %e, "character save failed"),
        Err(e) => warn!(%peer, error = %e, "character save task failed"),
    }
}

/// Keep a finished Challenge stage for the rankings.
fn save_stage(db: &Db, run: crate::challenge::Run) {
    info!(stage = %crate::challenge::stage_name(run.stage), seconds = run.seconds, players = run.players.len(),
        "Challenge stage finished");
    let db = db.clone();
    tokio::task::spawn_blocking(move || {
        let mut conn = db.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = crate::challenge::save(&mut conn, &run) {
            warn!(error = %e, "Challenge time not saved");
        }
    });
}

/// Stage 1: 0xDB → 0x9A. Returns the proven licence, or None after a rejection was sent.
async fn check_licence(
    sock: &mut TcpStream,
    send: &mut V3Cipher,
    recv: &mut V3Cipher,
    peer: SocketAddr,
    slot: &IpSlot,
    db: &Db,
) -> Result<Option<Licence>, ConnError> {
    // The only legal packet here is a fixed-size 0xDB: anything else is rejected before a body is read.
    let allowed = [(
        gc::CMD_VERIFY_LICENSE,
        (HEADER_LEN + gc::VERIFY_LICENSE_PAYLOAD) as u16,
    )];
    let (_, payload) = read_packet(sock, recv, &allowed, LOGIN_TIMEOUT).await?;
    let req = gc::VerifyLicense::decode(&payload)?;
    let (result, account) = verify_licence(
        db,
        &req.serial,
        &req.access_key,
        req.sub_version,
        peer,
        slot,
    )
    .await?;
    write_now(
        sock,
        send,
        &gc::header_only(gc::CMD_LICENSE_RESULT, result as u8),
    )
    .await?;
    Ok(account.map(|account_id| Licence {
        account_id,
        serial: req.serial,
        access_key: req.access_key,
    }))
}

/// Look a GC licence up (from 0xDB, or 0x9E on the ship port). Bad serials and keys count against the address.
async fn verify_licence(
    db: &Db,
    serial: &str,
    access_key: &str,
    sub_version: u32,
    peer: SocketAddr,
    slot: &IpSlot,
) -> Result<(LicenseResult, Option<i64>), ConnError> {
    let mut account = None;
    let result = if sub_version != GC_PLUS_US {
        info!(%peer, sub_version, "unsupported GameCube version");
        LicenseResult::ConnectionError
    } else if let Some(serial) = gc::parse_gc_serial(serial) {
        let db = db.clone();
        let key = access_key.to_owned();
        match tokio::task::spawn_blocking(move || identity::verify_gc_license(&db, serial, &key))
            .await??
        {
            GcCheck::Ok { account_id } => {
                account = Some(account_id);
                LicenseResult::Ok
            }
            GcCheck::UnknownSerial => LicenseResult::BadSerial,
            GcCheck::BadAccessKey => LicenseResult::BadAccessKey,
            GcCheck::Suspended => LicenseResult::Suspended,
        }
    } else {
        LicenseResult::BadSerial
    };
    if matches!(
        result,
        LicenseResult::BadSerial | LicenseResult::BadAccessKey
    ) {
        slot.login_failed();
    }
    match account {
        Some(account_id) => info!(%peer, account_id, "GameCube licence accepted"),
        None => info!(%peer, code = result as u8, "GameCube licence rejected"),
    }
    Ok((result, account))
}

/// A logged-in client. Dropping it (any exit path) removes the client from its lobby and the online set.
struct Session {
    ship: ShipHandle,
    guild_card: u32,
    place: Option<crate::ship::Place>,
    #[allow(dead_code)] // keeps the outbox alive until the session ends
    out: Outbox,
    save_enabled: bool,
    db: Db,
    serial: u32,
    /// The character in use (name as sent) and since when its time is not counted yet.
    playing: Option<(Vec<u8>, Instant)>,
}

impl Session {
    /// Add the time since the last call to the character played; `now` is the one played from here on.
    fn count_play_time(&mut self, now: Option<&[u8]>) {
        let next = now.map(|n| (n.to_vec(), Instant::now()));
        let Some((name, since)) = std::mem::replace(&mut self.playing, next) else {
            return;
        };
        let (db, serial, seconds) = (self.db.clone(), self.serial, since.elapsed().as_secs());
        tokio::task::spawn_blocking(move || {
            let conn = db.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(e) = characters::add_play_time(&conn, serial, &name, seconds) {
                warn!(error = %e, "play time not saved");
            }
        });
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, crate::ship::Ship> {
        self.ship.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let mut ship = self.lock();
        if let Some(place) = self.place {
            ship.leave(place);
        }
        ship.logout(self.guild_card);
        drop(ship);
        self.count_play_time(None);
    }
}

/// Send 0x1D whenever a whole `every` passed without a packet from the client (newserv
/// `reschedule_ping_and_timeout_timers`); the client's 0x1D answer keeps `IDLE_TIMEOUT` from firing.
async fn ping_when_quiet(out: Outbox, heard: Arc<AtomicBool>, every: Duration) {
    let mut tick = tokio::time::interval(every);
    tick.tick().await; // the first tick is immediate
    loop {
        tick.tick().await;
        if !heard.swap(false, Ordering::Relaxed) {
            out.send(gc::header_only(gc::CMD_PING, 0).to_vec());
        }
    }
}

/// Stops a background task when the session that owns it ends.
pub(crate) struct AbortOnDrop(pub(crate) tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Read one packet. `allowed` (if not empty) lists the only acceptable (command, size) pairs; anything else is
/// rejected before its body is read. `flags` is not checked: clients may set it (e.g. 0x9E "UDP disabled").
async fn read_packet<R: AsyncRead + Unpin>(
    rd: &mut R,
    recv: &mut V3Cipher,
    allowed: &[(u8, u16)],
    timeout: Duration,
) -> Result<(Header, Vec<u8>), ConnError> {
    let mut h = [0u8; HEADER_LEN];
    read_exact(rd, &mut h, timeout).await?;
    recv.apply(&mut h);
    let header = Header::decode(h)?;
    if !allowed.is_empty() && !allowed.contains(&(header.command, header.size)) {
        return Err(ConnError::Unexpected { got: header });
    }
    let mut payload = vec![0u8; header.payload_len()]; // bounded by MAX_PACKET
    read_exact(rd, &mut payload, timeout).await?;
    recv.apply(&mut payload);
    Ok((header, payload))
}

async fn read_exact<R: AsyncRead + Unpin>(
    rd: &mut R,
    buf: &mut [u8],
    timeout: Duration,
) -> Result<(), ConnError> {
    tokio::time::timeout(timeout, rd.read_exact(buf))
        .await
        .map_err(|_| ConnError::Timeout)??;
    Ok(())
}

/// Write one packet directly (before the connection is split into reader + writer task).
async fn write_now(
    sock: &mut TcpStream,
    send: &mut V3Cipher,
    packet: &[u8],
) -> Result<(), ConnError> {
    let mut buf = packet.to_vec();
    send.apply(&mut buf);
    sock.write_all(&buf).await?;
    Ok(())
}

/// Encrypts and writes queued packets in order; ends when every `Outbox` clone is dropped or the socket fails.
async fn writer(mut wr: OwnedWriteHalf, mut send: V3Cipher, mut rx: mpsc::Receiver<Vec<u8>>) {
    while let Some(mut p) = rx.recv().await {
        send.apply(&mut p);
        if wr.write_all(&p).await.is_err() {
            break;
        }
    }
}

/// Token bucket: `capacity` tokens, refilled at `per_sec`; each accepted event takes one.
struct TokenBucket {
    tokens: f64,
    capacity: f64,
    per_sec: f64,
    last: Option<Instant>,
}

impl TokenBucket {
    fn new(capacity: f64, per_sec: f64) -> Self {
        Self {
            tokens: capacity,
            capacity,
            per_sec,
            last: None,
        }
    }

    fn refill(&mut self, now: Instant) {
        if let Some(last) = self.last {
            let refill = now.saturating_duration_since(last).as_secs_f64() * self.per_sec;
            self.tokens = (self.tokens + refill).min(self.capacity);
        }
        self.last = Some(now);
    }

    /// Would `take` succeed now?
    fn ready(&mut self, now: Instant) -> bool {
        self.refill(now);
        self.tokens >= 1.0
    }

    fn full(&mut self, now: Instant) -> bool {
        self.refill(now);
        self.tokens >= self.capacity
    }

    fn take(&mut self, now: Instant) -> bool {
        self.refill(now);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// `"%Y:%m:%d: %H:%M:%S.000"` in UTC (newserv `CommandFormats.hh` B1).
fn server_time_text(now: SystemTime) -> String {
    let secs = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (y, m, d, h, mi, s) = crate::clock::utc(secs);
    format!("{y:04}:{m:02}:{d:02}: {h:02}:{mi:02}:{s:02}.000")
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn quiet_clients_are_pinged_and_busy_ones_are_not() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let out = super::Outbox {
            tx,
            kill: Default::default(),
        };
        let heard = std::sync::Arc::new(super::AtomicBool::new(true));
        let every = std::time::Duration::from_millis(200);
        let _p = super::AbortOnDrop(tokio::spawn(super::ping_when_quiet(
            out,
            heard.clone(),
            every,
        )));
        tokio::time::sleep(every * 3 / 2).await; // first check: a packet was heard, no ping
        assert!(rx.try_recv().is_err());
        let ping = tokio::time::timeout(every * 2, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ping, [0x1D, 0, 4, 0], "header-only 0x1D once quiet");
    }

    use super::*;

    #[test]
    fn token_bucket_bursts_then_refills() {
        let t0 = Instant::now();
        let mut b = TokenBucket::new(5.0, 1.0);
        assert_eq!((0..7).filter(|_| b.take(t0)).count(), 5);
        assert!(!b.take(t0 + Duration::from_millis(500)));
        assert!(b.take(t0 + Duration::from_millis(1600)));
        assert!(!b.take(t0 + Duration::from_millis(1700)));
        assert_eq!(
            (0..9)
                .filter(|_| b.take(t0 + Duration::from_secs(60)))
                .count(),
            5,
            "capped at burst size"
        );
    }

    #[test]
    fn ip_slots_count_connections_and_failures() {
        let table = IpTable::default();
        let limits = IpLimits {
            connections: 2,
            failed_logins: 2,
        };
        let (a, b): (IpAddr, IpAddr) = ("10.0.0.1".parse().unwrap(), "10.0.0.2".parse().unwrap());
        let now = Instant::now();
        let s1 = IpSlot::admit(&table, a, limits, now).unwrap();
        let s2 = IpSlot::admit(&table, a, limits, now).unwrap();
        assert!(
            IpSlot::admit(&table, a, limits, now).is_none(),
            "third from a"
        );
        assert!(
            IpSlot::admit(&table, b, limits, now).is_some(),
            "b is separate"
        );
        drop(s2);
        s1.login_failed();
        s1.login_failed();
        assert!(
            IpSlot::admit(&table, a, limits, Instant::now()).is_none(),
            "failures used up"
        );
        drop(s1);
        assert!(
            table.lock().unwrap().contains_key(&a),
            "kept while failures are recent"
        );
        assert!(
            !table.lock().unwrap().contains_key(&b),
            "idle clean address forgotten"
        );
        let later = Instant::now() + Duration::from_secs(61);
        assert!(
            IpSlot::admit(&table, a, limits, later).is_some(),
            "one more per minute"
        );
    }

    #[test]
    fn server_time_format() {
        let t = |s| server_time_text(SystemTime::UNIX_EPOCH + Duration::from_secs(s));
        assert_eq!(t(0), "1970:01:01: 00:00:00.000");
        assert_eq!(t(951_782_400 + 3_723), "2000:02:29: 01:02:03.000");
        assert_eq!(t(1_798_761_599), "2026:12:31: 23:59:59.000");
    }
}
