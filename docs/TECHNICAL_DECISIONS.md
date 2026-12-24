# Technical decisions

## TD-1 (2026-12-20) Single crate until a boundary is real
- Context: the initial plan proposed ~20 crates, but also said to consolidate where no real boundary exists.
- Decision: one `rappy-server` crate now; split `rappy-protocol` out when Phase 2 adds codecs.
- Consequences: faster builds and less ceremony; splits are mechanical later.

## TD-2 (2026-12-20) SQLite via `rusqlite` (bundled), synchronous, off the async runtime
- Alternatives: SQLx (async API, but SQLite I/O is blocking underneath and adds macros/offline-mode setup).
- Decision: rusqlite with bundled SQLite (portable, no system lib); schema version in `PRAGMA user_version`;
  migrations are ordered SQL files compiled into the binary; WAL; foreign keys on; checkpoint on shutdown.
- Consequences: a dedicated DB thread is needed once connections are concurrent (Phase 2).

## TD-3 (2026-12-20) Admin CLI = subcommands of the server binary for now
- `run`, `check-config`, `health`. A separate `rappyctl` appears when there are admin operations to host.

## TD-4 (2026-12-20) Research clones live in gitignored `research-refs/`
- Keeps AGPL/GPL sources out of the repository while making citations reproducible (`research/REFERENCE_COMMIT_PINS.md`).

## TD-5 (2026-12-20) Rappy uses the `gc_ep12_plus` adapter, no Rappy-specific wire protocol
- Evidence: Rappy targets GPOE8P and sends sub_version 0x36, identical to retail US Plus.

## TD-7 (2026-12-20) GC access keys stored as Argon2id verifiers; serial is the lookup key
- The client sends the key in the 0xDB body, so the server never needs it back. Default Argon2id parameters;
  verification runs on the blocking pool without holding the DB lock.
- Serials are parsed as up to 8 hex digits (newserv convention) and stored as integers.

## TD-8 (2026-12-20) 0x9A result codes follow newserv
- 0 ok (Sylverant's choice; newserv sends 2 "ok + save"), 3 bad access key, 4 unknown serial, 0x0F suspended,
  0x0E for an unsupported version. Distinct codes reveal whether a serial exists; accepted because guessing a
  32-bit serial plus a key over the network is impractical, and the client shows the matching message.

## TD-9 (2026-12-20) Whole GC flow on one connection, no ship redirect
- Evidence: newserv game-server ports handle 0x17 → 0xDB → 0x9E → 0x61 → lobby on one connection.
- Consequences: no 0x19/0x02/stage-2 token needed yet; the Rappy client works without redirect support. A separate
  ship process (Phase 9) will need the redirect and a MAC'd token in client_config.

## TD-10 (2026-12-20) Lobby join packets sent at full fixed size (0x32E0)
- References send `0x10 + n × 0x43C`; the retail client copies 0x32E0 regardless; Rappy rejects shorter packets.
  Full size satisfies both. Cost: ~13 KB per join per lobby member. Revisit once Rappy accepts both (CR-5).

## TD-11 (2026-12-20) Guild card number = account id; one session per licence
- Simple and stable. Duplicate logins get 0x04 flag 2 ("already logged in"), like Sylverant's online check.

## TD-12 (2026-12-20) Lobby state: one std mutex, per-client bounded outboxes
- Short non-async critical sections; packets to others are `try_send`; a client whose queue fills is disconnected
  rather than dropped-from (dropping lobby packets would desync it). Simplest correct design for one block.

## TD-13 (2026-12-20) Lobby chat relayed as bytes, rate-limited, not censored
- GC → GC needs no transcoding, so the message bytes (language marker included) are forwarded unchanged as
  `name TAB text`, like Sylverant and newserv. Token bucket: burst 5, refill 1/s per session; extra lines dropped.
- Not done: chat commands (`/…`, `$…`), word filter, mute. Add with moderation work.

## TD-14 (2026-12-20) Games: one room model, loading lock, references' choices for unknowns
- Lobbies and games share one slot structure; a game is 4 slots plus settings and a per-player loading flag.
  Nobody can join while anyone is loading (newserv locks the same way; the 64/65 sequence pauses the game).
- Map variations: random within newserv's per-floor counts (as copied into Sylverant); never outside them.
- Section id = creator's; leader = lowest remaining id; empty games are deleted at once.
- Battle and Challenge are refused (need rule sets / quests). Drops stay client-side (`client` mode, the retail
  default for non-BB): the leader generates items; the server only relays.

## TD-15 (2026-12-20) Game traffic: structural and identity validation, whole-command verdict
- Rule table derived from newserv's handlers, reviewed by hand (`gc_subcmd.rs` module doc lists the classes).
  Where newserv does not gate explicitly, item/warp/sync subcommands are treated as game-only (our call).
- A command is relayed only if every subcommand passes; broken framing disconnects (as newserv does by throwing),
  other failures drop silently (logged at debug). No semantic checks yet (no server-side item state).
- Risk accepted: a lobby subcommand we classified too strictly would silently stop working; watch for it in the
  first live runs (logs show `game command dropped reason=…`).

## TD-16 (2026-12-20) Character data sanitised at intake, stricter than newserv where crash risk is plausible
- Every 0x61/0x98 passes `gc_char::sanitize` before it is stored, so all join packets carry the cleaned copy (the
  sender's own 0x67 included, as newserv does).
- newserv's V3 lobby-join limits, plus: >30 items rejects the character (disconnect), unused item slots zeroed, NPC
  classes 12–18 → HUmar (newserv's own class-flag lookup rejects them), section id ≥ 10 → 0, NaN/inf proportions → 0.
- Not checked: item contents (needs the game's item tables), stats.
- 2026-12-21: technique levels brought within the class caps (pso-decomp table, the one the Rappy client checks every
  received record against; it drops the session on an over-cap level): over the cap → the cap; a technique the class
  cannot learn → not learned; "not learned" with an extra byte → extra cleared (the client adds with u8 wrap). An
  unused inventory slot keeps byte 2, which holds technique levels above 14 even without an item; clearing it hid real
  levels from other players (bug since TD-16).

## TD-17 (2026-12-20) Character persistence: save-only, byte-exact, per (licence, name)
- Every valid 0x61/0x98 upserts `gc_characters` keyed by licence serial + character name, tagged with profile,
  sub_version and the client's format byte. Stored bytes are the client's original (pre-sanitising) first 0x538
  bytes: inventory, display data, challenge/battle records.
- Not stored: info board, blocked senders, auto-reply text (user-written social data the server does not need).
- No restore and no cross-version conversion: GC Plus cannot receive a character without client-side code
  (newserv README), and conversion is opt-in future work.
- Known limit: two characters with the same name on one licence share a row.

## TD-18 (2026-12-20) Moderation through the database, enforced by polling
- Admin commands only write SQLite (action + audit row in one transaction). The server polls online accounts every
  5 s (`moderation::enforce`) and kicks banned/kicked players, refreshes mutes; at login it reads the mute at once.
- Alternatives: a local control socket or an admin HTTP API — both add an authenticated network surface; deferred
  until remote administration is needed. Cost: up to 5 s delay; one small query per tick per online player.
- Kicks are one-shot (cleared when read; a pending kick is discarded at login). Bans also gate the licence check.

## TD-19 (2026-12-20) Backup by `VACUUM INTO`, restore only with the server stopped
- `backup create` writes a single-file copy with SQLite's `VACUUM INTO` (consistent under WAL, safe while the server
  runs), switched to `journal_mode=DELETE`, then checked (`quick_check` + schema version). Default target:
  `<data_dir>/backups/rappy-<UTC stamp>.sqlite3`; an existing file is never overwritten.
- The server holds an OS lock on `<data_dir>/rappy.lock` while running; `restore` takes the same lock, so it cannot
  swap the database under a live server, and a second server on one data dir is refused.
- Restore checks the source, refuses a newer schema, saves the current database as `pre-restore-<stamp>` first, copies
  to a staging file, syncs, removes stale `-wal`/`-shm`, renames into place, then migrates and checks readiness.
  `--yes` is required. Alternatives: the online backup API (no gain here), copying files (unsafe under WAL).

## TD-20 (2026-12-21) Per-IP limits in the accept loop, failed logins as a token bucket
- One in-memory table per listener: open connections and a failed-login bucket per IP address. Checked right after
  `accept`, before any handshake, so refused connections cost no crypto or Argon2 work. Not persisted: a restart
  clears it (acceptable for a small server; IP bans will be in the database).
- Only bad serials and bad access keys count as failures (not suspended accounts or unsupported versions).
- Defaults 8 connections / 5 failures (+1 per minute) leave room for a household or LAN with several consoles or
  Dolphin instances; both are configurable. Idle entries are dropped when the address has no connections and a full
  bucket; above 1024 entries the table is pruned.

## TD-21 (2026-12-21) IP bans in SQLite, cached in memory by the moderation poller
- Table `ip_bans` keyed by the canonical network text; re-banning replaces the row. The 5 s `moderation::enforce`
  tick loads the bans in force into the ship; the accept loop checks that list (no database work per connection).
  A failed reload keeps the previous list. Linear scan: fine for the expected tens of bans.
- No CIDR crate: parsing and masking are ~30 lines over `std::net` (`to_canonical` handles IPv4-mapped IPv6).

## TD-22 (2026-12-21) Main menu before the lobby, newserv ids, two items
- Other servers (the originals, Sylverant, newserv) show a menu before the lobby; newserv sends it after 0x61 on the same
  connection, so rappy-server does the same instead of joining a lobby directly. The direct join stays only for the
  return from a game (0x98 → 0x84). Ids are newserv's (`Menu.hh`); the client only echoes them.
- Only Go to lobby and Disconnect: Information needs operator-managed text, quests and patches do not exist yet.
- No switch to skip the menu: Rappy needs 0x10 for games anyway (CR-6), so answering the menu (CR-7) is a small add.
- 0x07 is sent at the full 0x720 size like 0x08 (newserv sends only used entries; Rappy decodes the fixed size).

## TD-23 (2026-12-21) Information entries in the config; 0xD5 boxes before the lobby
- Entries live in `rappy.toml` (`[[information]]`), not the database: operator text that changes rarely, reviewed
  with the rest of the config, validated at load (ASCII, packet-size limits, ≤ 63 entries). Restart to apply.
- Before the lobby the GC client needs the large box 0xD5 and answers 0xD6 when it is closed; the server then
  re-sends the menu the player was in (newserv `send_message_box`, `on_D6_V3`). 0x01 is only for the lobby.
- Text is passed through as bytes with a `\tE` marker; operators write PSO escapes themselves (`\tC6`), so there is
  no `$`-escape translation as in newserv.

## TD-24 (2026-12-21) Guild cards: search, simple mail and meet, nothing stored
- GC keeps guild cards on the memory card, so the server only does what newserv does for GC: 0x40/0x41 search,
  0x81 mail to online players, meet-user via the 0x150 login. No offline mail (newserv does not store it either; a
  TODO in `on_81`). Auto-reply (2026-12-21; also 0xC7 set / 0xC8 clear mid-session): online from memory, offline from `accounts.auto_reply` (latest 0x61),
  as newserv's account `auto_reply_message`; only the sender's block list is checked for offline recipients
  (theirs is not stored).
- Mail is rebuilt from the server's view (sender guild card and name), never forwarded as sent: the client's sender
  fields are untrusted and its padding holds uninitialised memory. Blocked senders from the latest 0x61/0x98 apply
  to mail and search; the sender is not told, as in newserv.
- Meet into a game is not offered (lobby references only): joining a game needs the loading and password rules.
- The Meet address (2026-12-24): the port of the ship listener (`gc_login.ship_bind`), because the game sends whom to meet
  only after a 0x02 greeting (pso-decomp `TProtocol::handle_cmd_02`). The IP is `public_address`'s if set, else the ship
  listener's or the one the searcher connected to. `public_address` stays the login address, which the Connect page needs.
  Without `ship_bind`, Meet leads to the main menu; the server says so at startup and in `check-config`.
  IPv4 literal only: the client has no IPv6 and no DNS lookup here, and a hostname would need resolving at startup.

## TD-25 (2026-12-21) Chat commands: player commands only, `$` sentinel, replies as 0xB0
- `$` as newserv (its default on GC), checked after the `\tE`/`\tJ` marker; `$$` sends a literal `$`. Replies use
  0xB0 to the speaker (newserv `send_text_message`). Command lines count against the chat rate limit.
- Only commands that need no privileges: `$li`, `$si`, `$password`, `$arrow`, `$help`. Admin commands (kick, ban, announce)
  wait for account roles; until then moderation stays in the CLI (TD-18).
- `$password` tells other members only that the game was locked, never the text, so a muted leader cannot use it
  to talk to the room. Arguments are not logged.

## TD-26 (2026-12-21) One moderator role; in-game commands reuse the CLI moderation path
- `accounts.role` is `player` or `moderator`. Operators (CLI) stay the only admins: roles, IP bans, accounts and
  backups are never reachable from a game client, whose licence check is weak legacy crypto.
- The role is read from the database on every moderator command (no cache), so revoking works immediately.
- Commands call the same `moderation` functions as the CLI (one audit trail, actor `mod:<username>`) and rely on
  the enforcement tick to act on sessions: up to 5 s delay, but no second path that could disagree.
- Moderators cannot target moderators, so one compromised moderator licence cannot silence the others.

## TD-27 (2026-12-21) Word filter: masking, substring, applied inside the ship
- Matches are replaced by `*` of the same length (the message still arrives; nothing silently vanishes, and the
  speaker sees what others see). Applied in `Ship::chat`, `Ship::mail` and `Ship::create_game`, so every path that
  shows player text to others gets it; also the info board (0xD8, 2026-12-21). Not applied to character names.
- Plain ASCII case-insensitive substring matching: simple and predictable for operators; colour escapes or spacing
  inside a word evade it (marked `shortcut:` in `word_filter.rs`). Words need 2+ characters so the `\tE` marker is
  never hit.

## TD-28 (2026-12-21) Quests from an operator index; files sent as they are
- Battle and Challenge need quests of their mode (newserv `set_lobby_quest`: battle rules come in battle quests), so
  quest delivery comes first. Quest files are game data: operators supply them in `content/` (gitignored); the
  repository never contains any.
- The index is our own TOML (`content/quests/quests.toml`: number, episode, mode, category, name, texts, file
  paths) instead of parsing `.bin` headers: no PRS decompressor needed, names are under the operator's control, and
  the server never interprets game data. Files must already be in the client's online format.
- Transfer follows newserv: 0x44 then 0x13 chunks of 0x400, at most 4 in flight per file (GC crashes when flooded),
  one more per 0x13 acknowledgement; files whose size is a multiple of 0x400 get one zero byte. 0xAC barrier for all.
- Menu packets at the client's fixed sizes (Rappy `quest.rs`): 0xA2 0x11D4 with ≤ 30 entries, 0xA3 0x124; the index
  is validated against those limits at startup and by `check-config`.
- Only normal mode for now; `mode` is already in the index so battle/challenge entries need no format change.
- Battle (2026-12-21): the game's mode decides which quests the counter offers (battle ↔ battle quests only), as
  newserv `set_lobby_quest`. The server does not read battle rules: they live in the quest files the client runs.
- Challenge (2026-12-21): same mode rule; the index's optional `stage` is sent in the 0xA3 header flag. newserv's
  other challenge work (character/item overlays) serves its server-side item tracking, which this server does not
  have: on GC the client applies the challenge templates itself.

## TD-29 (2026-12-21) Optional ship port: 0x02 greeting, licence in 0x9E
- The Rappy client's `LobbySession` starts at the 0x02 ship greeting, which a GC only gets after a 0x19 redirect.
  The owner chose a second listener (`gc_login.ship_bind`, no default) over waiting for CR-10.
- Greeting: 0x02 with newserv's lobby-server copyright (newserv sends 0x02 for non-initial connections), same key
  layout and ciphers as 0x17. No 0xDB comes first, so the 0x9E's own serial, access key and sub_version are checked
  (newserv `on_9D_9E`); refusals are 0x04 with newserv's codes (3 wrong key, 4 no account or banned/suspended); an
  unsupported sub_version just closes, since newserv has no code for it. After 0x9E the session is the same.
- Both listeners share the global connection cap and the per-IP table, so the second port adds no extra connections
  or failed-login attempts. Not a Rappy-only protocol: a retail GC that is redirected to it would see the same packets.

## TD-30 (2026-12-21) DNS responder; the server keeps idle clients alive
- A GC with a broadband adapter finds its server through DNS; `[dns]` answers every A query with one configured IPv4
  address (newserv's design), so no host names need to be known. Malformed packets, responses and multi-question
  queries get no answer; banned addresses are ignored.
- First live client (Dolphin, retail Plus): the GC does not ping on its own; a player standing still was dropped by
  the old 120 s read timeout. Now, as newserv: a client quiet for 15-30 s gets a header-only 0x1D, which it answers;
  60 s without any packet closes the session.
- Same-PC Dolphin testing uses loopback addresses and an AR code instead of DNS (docs/guides/DOLPHIN.md).

## TD-35 (2026-12-22) Map and item tracking in slices; slice 1 tracks items without game data
- Order (each needs the one before): 1. items (floor items and inventories from the relayed item subcommands; no
  game data); 2. map state (enemies and boxes per floor, from map files the operator supplies) so drop requests and
  drops must come from a real, unused enemy or box; 3. server-side drops (operator-supplied drop tables; then drop and
  rare rates become settings); 4. joining quests in progress (needs 1 and 2 to build the joiner's state, as newserv
  does for non-BB clients).
- Slices 2 to 4 done the same day. Maps are laid out exactly as the client numbers them (enemy and object IDs must
  match), including rare enemies from the game's random seed. An impossible drop is a warning, blocked with
  `[items] enforce`; losing a race (two players asking for one box) is not.
- Server-made drops are opt-in: they change what players get, and the tables are the operator's. Item IDs for them start
  at 0xCC000000, clear of the clients' ranges. When a client names the wrong kind of enemy, the map's kind counts.
- Meseta is an estimate, because GameCube clients do not report bank withdrawals or shop sales. Only the impossible
  (over 999,999) can be blocked; more than a full bank handed out is a notice.
- Joining a running quest: only quests marked joinable, since a quest's own script must cope with it. The server sends
  the items, objects, enemies, flags and players itself; on GameCube no other client does.
- Slice 1 (`items.rs`, newserv's item handlers): IDs as the client gives them (per-slot counters from
  0x00010000 + id << 21, raised by every client-created ID); 6x25-2B, 59, 5C, 5D, 5E, 5F, 63 applied; trades checked
  against inventories. Not tracked: what using items or feeding mags does to item data, tekker.
- Watch mode by default, `[items] enforce` to drop what does not add up. newserv disconnects at once; a tracking slip
  here would then kick honest players, so it is turned on only after live sessions show no false warnings.
- Characters still come from the client (0x61): items a modified memory card brings in are not caught; tracking stops
  duplication and fabrication during a session.

## TD-34 (2026-12-22) Web admin console on the built-in HTTP subset
- `admin_web.rs` serves a static page (HTML/JS/CSS embedded, no framework or build step) and a JSON API; the live log
  is Server-Sent Events from `log_hub` (a tee on the tracing writer: 1000 recent lines plus a broadcast channel).
  The HTTP reader moved to `http.rs`, shared with the sign-up page (TD-31's "revisit if the site grows": a full
  framework still is not needed for one page and a handful of routes). `serde_json` is the one new dependency.
- Commands (`console.rs`) call the same functions as the CLI and in-game moderators; nothing new is reachable.
- Map names come from each player's 6x1F/6x21 (newserv tracks floors the same way); a quest may remap floors, so
  names can be wrong there. Unstick sends 6x94 privately to the player (newserv `send_warp`).
- Not offered: EXP, drop and rare rates. On GC the client computes EXP and the leader's client rolls drops; newserv's
  EXP multiplier is Blue Burst only. Drop rates become possible with server-side drops (map and item tracking).

## TD-33 (2026-12-22) Windows tray as a second, GUI-subsystem program
- `rappy-server-tray.exe` (`src/bin/rappy-server-tray.rs`, `windows_subsystem = "windows"`) runs the same server
  (`app::run`) with a tray icon; `rappy-server.exe` stays a console program, so command-line use and logs in a terminal
  keep working. On Linux the tray program only prints a notice.
- `tray-item` runs the Windows message loop on its own thread, so the project keeps `unsafe_code = "forbid"`
  (hiding a console window or pumping messages ourselves would need unsafe Win32 calls). Alternatives: `tray-icon`
  (needs our own message loop), a console program that hides its window (unsafe, and hides a terminal it shares).
- No console in tray mode: the log goes to `<data_dir>/logs/rappy-server.log` (no rotation yet); "Open server console"
  follows it in a PowerShell window. Restart stops the runtime through a watch channel and runs again in the same
  process with the config re-read.
- The icon is embedded with `embed-resource` (needs `rc.exe` from the Windows SDK, present with the MSVC tools).

## TD-32 (2026-12-22) Quests come from the operator, imported from a newserv-style folder
- Quest files are game data: never in this repository. The operator points `quest import` at a folder laid out
  like newserv's `system/quests` (for example newserv's own collection) and it fills the gitignored content dir.
- Only what the index needs is read: the header text and the episode, by decompressing the script (own PRS decoder,
  output capped) and finding set_episode in the code. Files are copied unchanged. A folder named for an episode
  overrides the scan. Challenge quests without a stage are skipped.
- Not used: newserv's `Joinable`, drop-mode and EXP overrides; joining is closed while a quest runs.
  `AvailableIf`/`EnabledIf` are imported (2026-12-22) as far as a GC game can evaluate them (`quest_condition.rs`).

## TD-31 (2026-12-22) Sign-up web page on a small built-in HTTP subset
- `[web]` serves one form: a name in, a new account plus a GC licence out (random serial of 10 decimal digits as the
  game shows it, random 12-digit access key), created in one transaction and shown once.
- Hand-written HTTP/1.1 subset (GET /, POST /register, one request per connection, Content-Length bodies only)
  instead of a web framework: two routes did not justify hyper/axum and their dependency tree. Revisit if the site
  grows (logins, admin pages, sessions).
- No password: nothing on the site needs one, and the game logs in with serial and key. Lost keys are replaced by an
  operator (`gc-license add`).
- Quota per IP address as the socket sees it: behind a reverse proxy every visitor shares the proxy's address, so
  raise `registrations_per_ip_per_day` there or add X-Forwarded-For support first.

## TD-6 (2026-12-20) Toolchain pinned to Rust 1.99.1, edition 2024
- Matches the installed stable toolchain on the dev machine; CI uses the same pin via `rust-toolchain.toml`.
