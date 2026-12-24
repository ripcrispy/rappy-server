# Protocol flow catalogue

Status labels: **confirmed** (two independent sources agree, or client-verified by Rappy),
**reference** (one server reference, not yet cross-checked), **hypothesis** (inferred; needs a test).
Commits: `REFERENCE_COMMIT_PINS.md`. "Rappy" = our own client. Abbreviations: SYL-L = Sylverant login_server,
SYL-S = ship_server, NS = newserv.

## 1. Common framing (DC / PC v2 / GC / Xbox — not BB)

| Fact | Status | Evidence |
|---|---|---|
| Header GC/DC: `{u8 command, u8 flags, u16 size LE}`; size includes header | confirmed | Rappy `analysis/network-protocol/login-packets.md` (binary: `handle_cmd_02` @0x801DAA70); SYL-L `login_packets.c` `send_dc_welcome` (`LE16(pkt_len)`) |
| Header PC v2: `{u16 size LE, u8 command, u8 flags}` (field order differs) | reference | SYL-L `login_packets.c` (`hdr.pc` vs `hdr.dc` branches) |
| BB header: 8 bytes, `{u16 size, u16 command, u32 flags}`; packets padded to 8 | reference | SYL-L `send_bb_welcome` (`LE16(BB_WELCOME_TYPE)`), `crypt_send` pads to `hdr_sizes[type]` |
| GC max packet 0x7C00 | confirmed (client buffer) | Rappy `header.rs` (`union packet`) |
| Sent packets padded to multiple of 4 (DC/GC/PC) before encryption | reference | SYL-L `crypt_send` |
| Most numeric fields LE on the wire even on big-endian GC; some GC fields stay BE (client_config, 0x64 quirks) | confirmed | Rappy `login-packets.md` endianness section; NS treats client_config as opaque bytes |

## 2. Encryption

| Profile | Cipher | Status | Evidence |
|---|---|---|---|
| GC (V3) | PSO V3 stream cipher: 522-word LFG, seed LCG ×0x5D588B65, two-pass XOR refill | confirmed (NS + Rappy client-verified KATs) | NS `src/PSOEncryption.cc` `PSOV3Encryption`; Rappy `crates/rappy-pso-protocol/src/crypt.rs` |
| DC / PC v2 / GC Ep1&2 Trial | PSO V2 cipher | reference | NS `CommandFormats.hh` 02 comment; SYL-L `CRYPT_PC` |
| BB | Blowfish-variant keyed by a BB key file | reference | NS `PSOBBEncryption` (key files are game data — not copied) |

Key schedule (GC): the welcome carries `server_key` @+0x44 and `client_key` @+0x48 (offsets incl. header).
**Server encrypts with `server_key`, decrypts with `client_key`**; client mirrors it. Welcome itself is plaintext;
everything after is encrypted. Evidence: SYL-L `login.c` (`server_cipher`←server_seed, `client_cipher`←client_seed),
NS 02 comment ("Key for data sent by server"), Rappy `handle_cmd_02` (recv←+0x44, send←+0x48). **confirmed**.

Note: NS runs `update_stream` 4× in the constructor; Rappy runs 3× then positions so the first `next()`
triggers the 4th. Expected equivalent — must be proven by a shared KAT in Phase 2 (`OPEN_QUESTIONS_AND_RISKS.md` Q3).

## 3. GameCube Ep I&II Plus (US, sub_version 0x36) — login to lobby

Ports: GC US clients connect to TCP **9100** (SYL-L `gcports`; NS `gc-us10: 9100 pc_console_detect`). PC v2 shares
9100 historically; SYL-L sends a "selective redirect" first so PC clients jump to 9300, NS uses a split 0x19.
rappy-server's first slice listens for GC only and does not need this trick (hypothesis: safe while no PC v2 client
dials 9100 — revisit in Phase 4).

**Confirmed live 2026-12-21 (retail GPOE8P rev 2 in Dolphin):** US Plus connects to `game04.st-pso.games.sega.net`
port **9103** (the client's server table: two entries, host pointer + 0x238F; pso-decomp `join_lobby_server_table`),
not 9100. A dotted IP written over the host name is used without DNS. The serial is typed as 10 decimal digits and
sent in 0xDB/0x9E as the same number in 8 hex digits; the access key is 12 characters. After 0xB1 the client sends
header-only 0x99 (server time accepted). It does not ping on its own: the server must send 0x1D (newserv pings after
30 s quiet). Flow 0x17 → 0xDB → 0x9A → 0x9E → 0x04 + 0x95 → 0x61 → 0x07 → 0x10 → lobby worked unchanged.

Ship port (optional, `gc_login.ship_bind`, TD-29): S→C 0x02 / 0x4C with `"DreamCast Lobby Server. Copyright SEGA
Enterprises. 1999"` (newserv `dc_lobby_server_copyright`, sent for non-initial connections), same keys and ciphers;
then C→S 0x9E directly (serial @0x38, access key @0x48, sub_version @0x10; newserv `on_9D_9E` checks these when no
0xDB came first); refusal → 0x04 flags 3 (wrong key) / 4 (no account), close. From 0x04 + 0x95 on, as below.

### Stage 1 — login server connection

| # | Dir | Cmd | Size | Content | Status | Evidence |
|---|---|---|---|---|---|---|
| 1 | S→C | (optional) selective redirect | — | PC-only redirect; GC ignores it | reference | SYL-L `login.c` `send_selective_redirect`; Rappy `gc_login.rs` skips ≤16 preface packets |
| 2 | S→C | 0x17 | 0x4C | copyright `"DreamCast Port Map. Copyright SEGA Enterprises. 1999"` (64 B field), server_key, client_key; plaintext | confirmed | SYL-L `login_packets.h:57`, NS 17; Rappy `PORT_MAP_GREETING_TEXT` + binary `handle_cmd_9B` strcmp → close on mismatch |
| 3 | C→S | 0xDB | 0xE0 | serial_v1, access_v1, serial, access_key (16 B each), hardware_id, **sub_version @+0x4C**, serial2/access2/password (48 B each) | confirmed | Rappy `login-packets.md` (binary `handle_cmd_9B`, fixed 0xE0); SYL-L `handle_gchlcheck` reads `version`, first 8 B serial, 12 B access key |
| 4 | S→C | 0x9A | 4 | header-only; result in `flags`: 0 ok, 1 register, 2 ok+save, 3 bad access key, 4 bad serial, 7 no HL, 14 conn error, 15 suspended, 19 maintenance | confirmed | NS 9A codes; SYL-L `LOGIN_DB_*`; Rappy `registration-commands.md` |
| 5 | C→S | 0x9E | 0xEC (0x150 with meet-user extension) | tag, hardware_id, sub_version, language, serials/keys, name, **client_config 0x20 (opaque, BE quirk)** | confirmed | Rappy `login-packets.md` (binary `bswap__10TSendLogin`); NS `C_Login_PC_GC_9E` 0xE8 / `C_LoginExtended_GC_9E` 0x14C payload |
| 6 | S→C | 0x04 | 0x2C | flags=0; player_tag 0x00010000, guild_card_number, client_config (0x20, echoed back by client later) | confirmed | NS `S_UpdateClientConfig_V3_04`; Rappy `RcvLogin` @0x801DDD84; SYL-L `send_dc_security` (sends 0x0C, no config) |
| 7 | C→S | 0x96 | — | character save info, only after the first 0x04 | reference (NS + SYL-L agree) | NS `on_96`; SYL-L `CHECKSUM_TYPE` case |
| 8 | S→C | 0x97 (+ 0x95) | 4 | SYL-L answers 0x97 flags=1 then 0x95 char-data request | reference | SYL-L `dclogin.c` ~L1859 |
| 9 | C→S | 0xB1 / 0x61 / 0xA0 | — | time request, player data, ship-list request — exact ordering **unverified** | hypothesis | SYL-L dispatch; NS `on_login_complete` |
| 10 | S→C | 0x07/0xA0 | menu | ship select menu | reference | NS 07/A0 |
| 11 | C→S | 0x10 | — | menu selection (ship) | reference | NS 10; SYL-L `handle_ship_select` |
| 12 | S→C | 0x19 | 0x0C | redirect: IPv4 (network order) + port LE16 → client reconnects, unencrypted | reference | SYL-L `send_redirect_dc`; NS 19 |

Sylverant GC ship port = registered ship base port + client-type offset (SYL-L `login_server.c` ~L424). Not adopted:
rappy-server assigns its own ports and advertises them.

### Single-connection variant (what rappy-server implements)

newserv's GC game-server ports run the whole flow on the connection that received 0x17 (`ReceiveCommands.cc`
`on_connect` → `send_server_init(IS_INITIAL_CONNECTION)` = 0x17; `on_DB_GC`; `on_9D_9E` → `on_login_complete` →
`start_login_server_procedure`: 0x04, B1, 0x95 → 0x61, then main menu or, with a preferred lobby, a direct join).
rappy-server: 0x17 → 0xDB → 0x9A → 0x9E → 0x04 + 0x95 → 0x61 → 0x07 main menu → 0x10 "Go to lobby" → 0x83 + 0x67
(others 0x68), then lobby loop. Main menu (newserv `send_main_menu`, `on_10_main_menu`, `Menu.hh`): 0x07 has the
0x08 layout (`S_MenuItemT`), menu id 0x11000011, items 0x11222211 Go to lobby / 0x11888811 Disconnect; 0x09
`{menu, item}` asks for an item's text, answered with 0x11 (0x01 format, lower-left box). Information submenu:
menu 0x22000022, Go back 0x22FFFF22, entries 0…n (`DataIndex.cc`). Message boxes before the lobby are 0xD5 (plain
NUL-terminated text, up to 0x1000); GC Plus answers 0xD6 when one is closed, and newserv re-sends the menu
(`on_D6_V3`; `CommandFormats.hh` D5/D6).

Guild cards on GC live on the memory card; players swap them with subcommand 6x06 (relayed). Server parts (newserv
`on_40`, `send_card_search_result_t`, `on_81`, `CommandFormats.hh` 40/41/81, `C_LoginExtended_GC_9E`): 0x40 search
→ 0x41 only if the target is in a room and does not block the searcher (blocked list: 30 guild cards at 0x5FC of the
0x61/0x98 payload); 0x41 embeds a 0x19 (BE address, LE port) and a meet extension (lobby ref, name); "Meet"
reconnects and sends the 0x150 form of 0x9E with that extension at 0xE8, but only after a 0x02 greeting: after 0x17
the extension is all zero (pso-decomp `handle_cmd_02`, `send_login_9e_extended`). 0x81 simple mail is forwarded to an online
recipient (unused bytes after the text are client garbage); offline → 0xB0 notice. Auto-reply: 0x61/0x98 u32 at
0x674 enables it, text at 0x678 (newserv reads ≤ 0xAC bytes); sent back to the sender when they mail the player,
online or offline (account copy), unless the sender blocks them. Mid-session: 0xC7 text sets it, 0xC8 clears it
(newserv `on_C7`/`on_C8`). Info board: 0x61 0xAC bytes at 0x550; 0xD9 rewrites it; 0xD8 request → 0xD8 list of
(name 0x10, message 0xAC) for the room (`send_info_board_t`; Rappy decodes 12 entries).

Lobby arrows (newserv `on_89`, `send_arrow_update`, `on_set_player_visible`; `CommandFormats.hh` 88/89): 0x89
`flags` = colour (1 red … 0x0C black); 0x88 to the whole lobby lists every member; clients joining a lobby may
ignore 0x88, so it is re-sent when the joiner's 6x22/6x23 arrives.

Ship/block counter (newserv `on_A0_A1`, `send_self_leave_notification`): 0xA0/0xA1 from the lobby → 0x69 to the
sender only (own client id, leader 0, 1) and the login procedure again, i.e. the main menu; the body is ignored.

Choice search (newserv `ChoiceSearch.cc`, `on_C0`/`on_C2`/`on_C3`; `CommandFormats.hh` C0/C2/C3/C4/C6): 0xC0 →
options (parent choice id, choice id, text); a category id with the high byte set may be changed at any time. 0xC2
sets one's own (disabled, 5 × (category, choice)), also carried in 0x61 at 0x538. 0xC3 → 0xC4 results with the
same reconnect/Meet data as 0x41. Level: own ±5 or fixed bands; class: hunter/ranger/force by class flags, or one
class (id = class + 1); game mode matches if the target's own setting is "any" or equal. 0xC6 replaces the blocked
list (30 guild cards).

Chat commands (newserv `on_06` → `on_chat_command`, `ChatCommands.cc`): after decoding the marker, a line starting
with the sentinel (`$` on GC) is a command, `$$` escapes it; answers are 0xB0 text messages to the speaker.

Online quests (newserv `on_A2`, `on_10_quest_menu`, `set_lobby_quest`, `send_open_quest_file`,
`send_quest_file_chunk`, `on_13_A7_V3_V4`, `on_AC_V3_BB`, `on_A9`; `CommandFormats.hh` A2/A3/44/13/AC): in a game
0xA2 → category menu → 0x10 → quest menu → 0x10 → for each member 0x44 (`PSO/name`, `questN.bin`, size) + 0x13
chunks (flags = index, 0x400 data + size), ≤ 4 in flight, the client acknowledges each with C→S 0x13; each client
sends 0xAC when parsed; the server answers 0xAC to all (never to a client not waiting: it crashes). 0xA9 = menu
closed. Battle/Challenge games may only load quests of their mode.
0x96 → 0x97 **flag 1** (flag 0 makes the client delete the character's items — newserv 97 comment); the client then
sends B1. Status: **reference** (newserv) + simulated; not yet seen with a real client.

Chat (0x06): client sends `{tag, 0, text}` with the text NUL-terminated and starting with a language marker
(`\tE`/`\tJ`; Sylverant `dc_process_chat`). Server sends `{0x00010000, sender guild card, "name\ttext"}` to the
whole lobby, speaker included (newserv `on_06`, Sylverant `send_dc_lobby_chat`). The client looks the sender up by
guild card among its lobby players (Rappy `handle_recv_chat` @0x8024AA08). Both servers send the used length;
rappy-server sends the full 0x20C (Rappy decodes exactly 0x20C).

Games (newserv `CommandFormats.hh` 64 notes; Sylverant `send_dc_game_join`): 0xC1 → server sends 0x64 to the
creator; others pick from 0x08 and send 0x10 → 0x64 to the joiner and 0x65 to members. The joiner loads; the leader
sends the game state (6x6B/6C/6D/6E/6F/71) and everyone sends 6x70 to the joiner via 0x62/0x6D; the leader's 6x72
resumes play; the joiner sends 0x6F when done. Leaving: 0x98 (character data) → server removes and sends 0x66; the
client then sends 0x84 to choose a lobby. 0x8A asks for the room name. 0x07/0x08 also set the client's interaction
mode, so they must not be sent inside a game (newserv).

Lobby join sizing: Sylverant (`ship_packets.c` `send_dc_lobby_join`) and newserv (`send_join_lobby_t`) send
`0x10 + n × 0x43C` with `flags = n`; Rappy's binary analysis shows the client copies a fixed 0x32E0. rappy-server
sends the full size (TD-10).

### Stage 2 — ship/block connection

| # | Dir | Cmd | Content | Status | Evidence |
|---|---|---|---|---|---|
| 1 | S→C | 0x02 | 0x4C, copyright `"DreamCast Lobby Server. Copyright SEGA Enterprises. 1999"`, new keys | confirmed | NS 02; Rappy `handle_cmd_02`; SYL-S `clients.c` |
| 2 | C→S | 0x9E | same as stage 1 #5; the client echoes the client_config set by 0x04 | confirmed | as above |
| 3 | S→C | 0x04, 0x83, 0x95 | security, lobby list, char-data request | reference | SYL-S `block.c` `gc_process_login` |
| 4 | C→S | 0x61 | player data (char + inventory) | reference | SYL-S `block.c` char-data handler |
| 5 | S→C | 0x67 | join lobby (to joiner); 0x68 add-player to others | reference | SYL-S `send_lobby_join`; Rappy `join-lobby-character-data-commands.md` (0x67 layout client-verified) |
| 6 | C↔S | 0x84 / 0x06 / 0x1D / 0x60… | room change, chat, ping, lobby broadcast subcommands | reference | NS; Rappy `lobby-commands.md` |

**Security note (design decision, not a reference behaviour):** SYL-S trusts `pkt->guildcard` from the stage-2
0x9E. rappy-server must instead bind stage 2 to stage 1 via a server-issued, MAC'd token inside the opaque
client_config (NS stores server state there) or by re-verifying serial/access key. See `../architecture/SECURITY_MODEL.md`.

### Lobby list (0x83) — discrepancy

| Source | Entry layout (0xC) | Count |
|---|---|---|
| NS | `{menu_id, item_id, player_count}` | GC expects **15** (DCv1 10, Ep3 20); `flags` = count |
| Rappy | `{tag (tag2+guildcard), smth}` | buffer of 16; `flags` = count, clamped to 16 |

Same bytes, different naming; both read `flags` as count. Plan: send 15 entries, `flags=15`. **Open** (Q5).

## 4. In-game commands transport — discrepancy

NS and SYL-S relay game subcommands 0x60/0x62/0x6C/0x6D **over the TCP session**. Rappy `docs/NETWORKING.md`
describes them riding a UDP `TPacket` socket. The 0x9E header flag = "UDP disabled" (NS). Server plan: TCP only,
as both servers do; confirm what Rappy will send (`../integration/RAPPY_CLIENT_CHANGE_REQUESTS.md` CR-2).

## 5. Other profiles (summary only; detailed in later phases)

| Profile | First greeting | Client identity cmd | Status |
|---|---|---|---|
| DC v1 | 0x17 (login) / 0x02 (ship) | 0x90 then 0x93 | reference (NS 17/90/93) |
| DC v2, PC v2 | 0x17 / 0x02 | 0x9A / 0x9D (PC latest: 0x9E) | reference |
| GC Ep I&II (non-Plus) | same as Plus; sub_version 0x30–0x35 | 0xDB → 0x9E | reference (SYL-L version switch) |
| BB | 0x03 (BB welcome, 48-byte vectors) | 0x93 | reference |
| Patch (PC/BB) | 0x02 patch welcome | 0x04 | reference (patch_server `patch_packets.h`, NS 02–15 patch section) |
