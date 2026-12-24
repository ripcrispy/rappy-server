# Project status

**Current phase:** GameCube Ep I & II Plus works end to end and has been played live in Dolphin (one player). The newest
features have only run against simulated clients: see "Not tried live yet" below. Rappy, Dreamcast and Xbox clients are
planned.

## Done
- 2026-12-20 Phase 0 research baseline (`research/`) and Rappy read-only survey (`integration/`).
- 2026-12-20 Phase 1 skeleton: config, tracing, data dir, SQLite migrations/readiness/checkpoint, CI.
- 2026-12-20 Phase 2 slice 1: licence check (0x17 → 0xDB → 0x9A), Argon2id licence storage, admin commands.
- 2026-12-20 Phase 2 slice 2 (one connection, as newserv does):
  - 0x9E must repeat the checked licence; one session per licence (0x04 flag 2 otherwise).
  - 0x04 (guild card = account id) + 0x95; 0x96 → 0x97 flag 1 once; 0xB1 server time; 0x1D keeps the 120 s idle timer.
  - 0x61 → lobby: 15 lobbies × 12 players, 0x83 + full-size 0x67 to the joiner, 0x68 to others, 0x69 on leave,
    leader handover, 0x84 lobby change, 0x60/0x62/0x6C/0x6D relay.
  - Per-client writer task with a bounded queue; slow clients are disconnected; cleanup on every exit path.
- 2026-12-20 Phase 2 slice 3: lobby chat (0x06) to the whole lobby incl. the speaker, full-size packets, per-session
  rate limit (burst 5, then 1/s).
- 2026-12-20 Phase 3 slice 1: games. 0xC1 create (validated; random map variations within the reference counts),
  0x08 list, 0x10 join with password, loading lock until 0x6F, 0x64/0x65/0x66, in-game relay and chat, 0x8A room name,
  0x98 leave then 0x84 back to a lobby, empty games deleted. Battle/Challenge refused with a message.
- 2026-12-20 Phase 3 slice 2: game-command validation (`gc_subcmd.rs`): subcommand framing, GC-valid ids,
  game-only/lobby-only, sender id for player actions, sync data private-only. Malformed → disconnect.
- 2026-12-20 Phase 3 slice 3: character data sanitised on intake (`gc_char.rs`): inventory count (> 30 →
  disconnect), unused slots cleared, name ≤ 12 bytes, class/section/appearance ranges, class flags, proportions.
- 2026-12-20 Character persistence (save-only): every valid 0x61/0x98 is saved byte-exact per licence + name
  (migration 0003), and `character list --account <name>` shows a read-only summary.
- 2026-12-20 Moderation basics (migration 0004): `moderation ban|unban|mute|unmute|kick|audit`; timed or permanent;
  applied live within 5 s; every action audited. Also fixed: the configured server name now reaches the game list.
- 2026-12-20 Backup and restore: `backup create|list|restore --from <file> --yes`. Backups are consistent copies
  (`VACUUM INTO`) and work while the server runs; restore needs the server stopped (data-dir lock, which also stops a
  second server on the same data dir), checks the file and schema version, and first saves the current database as
  `pre-restore-…`. Times in CLI output are now readable UTC.
- 2026-12-21 Per-IP limits on the GC listener: at most 8 simultaneous connections per address, and 5 failed licence
  checks (bad serial/key) in a burst, then one per minute. Over the limit, connections close before the handshake
  (no Argon2 work). Both configurable under `[gc_login]`.
- 2026-12-21 IP bans (migration 0005): `moderation ip-ban --ip <addr or addr/prefix> [--hours N] --reason …`,
  `ip-unban`, `ip-bans`. IPv4 and IPv6, networks by prefix; new connections from a banned address close before the
  handshake and matching online players are disconnected with a message within 5 s. Audited like other actions.
- 2026-12-21 Main menu (as newserv): after the first 0x61 the client gets 0x07 with "Go to lobby" and "Disconnect";
  0x10 picks one, 0x09 shows the item text (players online, games) in 0x11. The lobby join now follows "Go to
  lobby". Rappy must answer the menu once it sends 0x61 (CR-7).
- 2026-12-21 Information menu: `[[information]]` entries in the config (title, summary, text; validated at load)
  add "Information" to the main menu. The submenu lists them with "Go back"; 0x09 shows the summary, choosing one
  shows the text in a 0xD5 large message box, and the client's 0xD6 on closing brings the menu back. Main-menu
  errors now use 0xD5 too (0x01 is the lobby box; newserv uses 0xD5 before the lobby).
- 2026-12-21 Guild cards (GC keeps the cards on the memory card; 6x06 exchange was already relayed): 0x81 simple
  mail to online players, rebuilt with the real sender; 0x40 search → 0x41 with location and a "Meet" reconnect;
  meet-user login (0x150 0x9E) lands in the target's lobby. The 0x61 blocked list stops mail and searches.
- 2026-12-21 Chat commands (newserv names): `$li` room info, `$si` server status, `$password [text]` (game leader
  locks/unlocks), `$help`; `$$` escapes a leading `$`. Replies go to the speaker only (0xB0); command lines never
  reach the room; they share the chat rate limit; a mute stops chat but not commands.
- 2026-12-21 Moderator roles (migration 0006): `moderation set-role --account <name> --role moderator|player`.
  Moderators get `$kick`, `$mute`/`$unmute`, `$ban`/`$unban` (target by guild card number or online character name;
  optional hours and reason) and `$ann`. Role checked in the database on every use; moderators cannot act on each
  other; actions are audited as `mod:<username>` and applied by the 5 s tick like CLI actions.
- 2026-12-21 `[gc_login] public_address = "a.b.c.d:port"`: the address "Meet" (0x41) sends players to, for servers
  behind NAT or port forwarding; validated at load (IPv4, not 0.0.0.0, port ≠ 0).
- 2026-12-24 Meet sends players to the ship listener's port (found by the Rappy project: after the login port's 0x17
  greeting the game leaves out whom to meet). Needs `ship_bind`; tested with simulated clients, not yet in the game.
- 2026-12-21 Word filter: `[chat] filtered_words` (2–32 printable ASCII characters each, up to 1000) are masked
  with `*` in lobby/game chat, simple mail and game names, case-insensitively, wherever they appear.
- 2026-12-21 Mail auto-reply (migration 0007): the auto-reply from 0x61/0x98 (flag at 0x674, text at 0x678, ≤ 0xAC
  bytes) answers simple mail: online, alongside delivery; offline, from the copy stored per account, before the
  "offline" notice. Not sent if the sender blocks the recipient; word filter applies.
- 2026-12-21 Online quests, slice 1 (normal mode): operator index `content/quests/quests.toml` + `.bin`/`.dat` files
  (never parsed, never committed). In a game 0xA2 shows categories, then quests (0xA3 descriptions); choosing one
  sends 0x44 + 0x13 chunks to every member (4 in flight, one more per 0x13 acknowledgement; files padded as newserv
  does), then 0xAC to all once everyone sent 0xAC. No joining while the menu is open (leader's 0xA9 unlocks) or a
  quest is loaded; a member leaving mid-load releases the barrier.
- 2026-12-21 Battle games: 0xC1 with the battle flag creates one (battle wins over challenge, as newserv); 0x64
  carries `battle_mode` (0x104), the game list flag 0x10, `$li` says so. Battle games offer only `mode = "battle"`
  quests (the rule sets) and normal games only normal ones.
- 2026-12-21 Challenge games: the challenge flag creates one; 0x64 `challenge_mode` (0x107), list flag 0x20, `$li`.
  Only `mode = "challenge"` quests are offered; an optional `stage` (Ep I 51-59, Ep II 61-65) goes in the 0xA3
  header so the client shows that stage's times window.
- 2026-12-21 Info board: 0xD8 returns the boards of everyone in the room (name + text, word filter applied; from
  0x61 at 0x550, rewritten with 0xD9). Auto-reply can now be changed mid-session too: 0xC7 sets it, 0xC8 clears it
  (kept in memory and in the account, as from 0x61).
- 2026-12-21 Lobby arrows: 0x89 (or `$arrow <colour>`) sets one's colour; the lobby gets 0x88 (full 16-entry size);
  re-sent when a joiner relays 6x22/6x23 (set visible), as newserv, so the joiner does not miss it. Lobbies only.
- 2026-12-21 Choice search: 0xC0 lists newserv's categories (level, class, game mode; no "Platform"), 0xC3 → 0xC4
  lists up to 32 players in lobbies or games who match, with class/level/section, location and a Meet reference.
  Players who turned choice search off (0x61 at 0x538, or 0xC2) or who block the searcher are not listed. 0xC6
  replaces the blocked-senders list mid-session.
- 2026-12-21 Technique levels in relayed characters are brought within the class caps the Rappy client enforces
  (pso-decomp table): Rappy drops the session on a record it rejects, and class (0–11) was already enforced. Fixed: the
  extra byte for levels above 14 was wiped in unused inventory slots, so others saw lower technique levels.
- 2026-12-21 Rappy `b2d5133` checked (session driver, new C→S sends): all sizes compatible. 0xA0/0xA1 (ship/block
  counter, which Rappy now sends) return to the main menu as newserv. Rappy's `LobbySession` starts at the 0x02 ship
  greeting, which this server never sends: CR-10.
- 2026-12-21 Optional ship port (`gc_login.ship_bind`, TD-29): greets with 0x02 and takes the licence from 0x9E
  (newserv `on_9D_9E`; refusals 0x04 flags 3/4), then the same session; shares the per-IP limits with the login port.
  Rappy's `LobbySession` codecs match it to 0x04; it then stops at 0x95 (CR-4). Smoke-run: both listeners bind and
  send their greetings.
- 2026-12-22 Linux service: `packaging/linux/` has a hardened systemd unit (own `rappy` user, writes only to
  /var/lib/rappy-server, may bind port 53), `install.sh` (install or update, keeps config and data) and `package.sh`
  (release archive: program, installer, unit, example config, LINUX.md, licences; no game data). The server now stops
  cleanly on SIGTERM and logs without colours outside a terminal. Checked in WSL Ubuntu 24.04: 187/187 tests
  (the tray test is Windows-only), clippy clean, the unit passes `systemd-analyze verify`, and a server run from the
  archive served the site, the Connect AR code and the admin console, then closed its database on SIGTERM.
  `install.sh` itself was not run (it needs root).
- 2026-12-22 Public site: the sign-up page became a Dracula-themed site with Online (players, teams, quests,
  lobbies; names only), How to connect (Dolphin steps and an Action Replay code generated from the login address,
  matching the code tested live) and Register tabs, plus a link to the admin console when `[admin]` is set.
- 2026-12-22 Event override: `[events] override = "<event>"` wins over the date schedule in every lobby until it is
  removed; applied on reload like the schedule.
- 2026-12-22 Web console Items tab: each team member's tracked inventory (names, type, count, ID, raw data;
  `/api/inventory/<guild card>`) and a suspicious-activity list of the last 200 failed item checks and trade offers
  (time, player, team, reason, blocked or logged). The Players tab's Items button opens it.
- 2026-12-22 Game data (slice 2, step 1): `data import <newserv system>` copies the GC maps (326 files: set tables,
  enemy/object/event files) and the item, drop, rare, level, mag and name tables into the gitignored content dir
  (operator-supplied, like quests); `data check` loads them. Item names (1262) now label `items <who>`.
- 2026-12-22 Item tracking, slice 1 of map and item tracking (TD-35): floor items and inventories per team from the
  item subcommands, IDs as the client numbers them, trades checked; mismatches logged and counted (web console
  warnings, `items <who>`), `[items] enforce` blocks them. Watch mode until checked live.
- 2026-12-22 `$solo` (leader, alone): a one-person game nobody can join (lobby, Meet), shown locked in the team list,
  in `$li` and the web console; `$solo` again opens it. The GC create-team menu has no "One Person" play mode (that
  is Blue Burst's client option; the GC C1 carries no solo flag), so the server keeps it instead.
- 2026-12-22 Quest audit against newserv's collection: 148 GC quests, 135 imported. Not imported: 4 Japanese-only
  (210, 295, 86, 87), 6 GC Trial Edition-only (154-156, 158, 159, 80), Lost HEAT SWORD (58; English only as newserv
  assembly source), 2 hidden internal ones. Scripts scanned for server-side needs: send_statistic (3 quests, handled)
  and file_dl_req (Maximum Attack 2, Pioneer Warehouse): 0xD7 is now answered "not available" (newserv `on_D7_GC`)
  instead of being ignored, which would have left those quests waiting.
- 2026-12-22 Web admin console (`[admin]`, TD-34, Dracula theme): live log (SSE), command line, players (character,
  lobby/team, map from 6x1F/6x21, team quest and loading state, address) with message/unstick/kick/mute/ban, teams
  and lobbies, config editor (validated, `.bak` kept). Admin password (migration 0009), session cookie, login limit,
  same-origin JSON POSTs. Tray: "Open web console". Client-sent 6x94 warps are now refused. The command line
  autocompletes command names and arguments (online players for <who>, event names, roles) from `console::COMMANDS`,
  the same table `help` prints; Tab completes, arrows pick, Esc closes.
- 2026-12-22 Found live: after a download quest the client asks for the ship list (0xA0) from the menus; it was
  ignored outside a lobby, leaving an empty ship select. Now answered with the main menu, as newserv `on_A0_A1`.
- 2026-12-22 Windows tray (`rappy-server-tray.exe`, TD-33) and the project icon (owner's artwork, embedded in both
  programs through `assets/rappy-server.rc`): runs the server without a console; menu with status (players online),
  server console (live log in PowerShell), sign-up page, config, data folder, restart (in process, config re-read)
  and exit. Server start-up moved from `main.rs` to `app.rs` (shared, with a stop signal). Checked: icon embedded,
  listeners and log file up with no console; Restart/Exit tested through the stop signal, the menu itself by hand only. Found live:
  relative paths from `--config` reached Explorer (opened Documents) and the console (no log); the tray now makes
  the config path absolute and logs the paths it uses; the console window stayed empty because a child took the
  tray's (missing) output handles, so PowerShell windows now open through `cmd /c start`. "Open admin prompt" opens
  PowerShell where `rs` runs `rappy-server.exe --config <same config>` (script checked in a test, incl. quoting).
- 2026-12-22 Reload without restart (`reload.rs`): every 10 s the server checks the config file and
  `content/quests/quests.toml` (written last by `quest import`); on a change it reloads quests, Information, the word
  filter, the Meet address and the event schedule while players stay connected. A change that does not load is
  logged and the running settings stay; listener settings apply at the next restart; running quests keep their files.
- 2026-12-22 Lobby holiday events (newserv `Lobby::event`, 0xDA, `$event`/`$allevent`): each lobby has an event,
  sent in its 0x67/0x68 joins (lobby flags byte 6) and changed live with 0xDA; a game keeps its lobby's event (0x64
  byte 0x105) and quests read it as `V_Event`. `[events]` schedules them by UTC date (ours; newserv sets them by
  hand); moderators override one lobby or all until the next scheduled change.
- 2026-12-22 Download quests (`mode = "download"`; newserv `create_download_quest`, `on_13_A7_V3_V4`): "Download
  quests" in the main menu opens 0xA4 categories and quests (0xA5 descriptions); a choice sends both files as 0xA6 +
  0xA7 chunks (4 in flight, one more per 0xA7 acknowledgement). Each file is the PRS data headed with its decompressed
  size and a random seed and encrypted with the PSO V2 cipher (new `cipher::V2Cipher`, checked against newserv's
  closed form for the first keystream word). `quest import` brings newserv's download folder (5 GC quests).
- 2026-12-22 Quest languages: `[quest.languages]` maps newserv's letters (j, e, g, f, s) to other .bin files; each
  player gets the script for the language they logged in with (0x9E), English (`bin`) otherwise. Menu names and
  descriptions stay the index's. `quest import` brings the other languages' scripts along.
- 2026-12-22 Quest unlock conditions (`available_if` / `enabled_if` in `quests.toml`, newserv's expression syntax
  and `quest_include_condition`): checked for every player in the game; a failed `available_if` hides the quest
  (and an emptied category), a failed `enabled_if` lists it but refuses to start it. Variables: `V_NumPlayers`,
  `V_V1Present` and `V_Event` (both 0 for now), `P_SID`, `CC_Ep1_1-9` / `CC_Ep2_1-5` (from each player's challenge
  times in 0x61). Quest flags and team rewards are refused. `quest import` copies the conditions from newserv's JSON.
- 2026-12-22 Mail to offline players (migration 0008 `mailbox`; newserv leaves it as a TODO): kept with the
  sender's name and filtered text, up to 20 per recipient, and delivered (oldest first, minus senders the recipient
  now blocks) when they next enter a lobby or game. The sender is told it will be delivered later.
- 2026-12-22 Meet into games: a search result for a player in a game carries a game reference (game menu id, game
  id); after reconnecting the player goes straight into that game under the normal join rules with no password
  (newserv `add_client_to_available_lobby`), or into a lobby if the game is gone, full, locked or in a quest.
- 2026-12-22 Clear license (main menu, newserv `CLEAR_LICENSE`): a confirmation menu, then 0x9A flag 4 (bad serial)
  and disconnect, so the client forgets its licence and asks for another. The licence itself is unchanged.
- 2026-12-22 Item trading (0xD0-0xD4, newserv `on_D0/D2/D4_V3_BB`): each side's 0xD0 list is kept; 0xD1 to the
  other side, then to both; once both send 0xD2, each gets 0xD3 with the other's items (ids 0xFFFFFFFF, unused
  entries zeroed) and 0xD4 1. 0xD4 from either cancels both; trades with oneself or an empty slot, and a partner who
  left, are cancelled instead of disconnecting. Traded items are not checked against inventories (none are kept).
- 2026-12-22 Quest import (`quest import <newserv system/quests>`, TD-32): copies GC English quests (.bin/.dat) into
  the content dir and writes `quests.toml` from each file's PRS-compressed header (name, descriptions; episode from
  the script's set_episode), newserv's category names and modes, and challenge stages from its `DescriptionFlag`.
  Local test: 130 quests imported, none skipped, all load. Quests that report a statistic (0xAA, opcode F92E) get
  0xAB calling their label1, as newserv `on_AA`, so they continue; no statistics are kept (3 imported quests use it).
- 2026-12-22 Sign-up page (`[web]`, TD-31): a name in, a new account with a GC licence out (random 10-digit serial,
  random 12-digit access key, shown once, stored as Argon2id), in one transaction. 3 accounts per IP a day, banned
  addresses refused, request size and time capped. Tested end to end over TCP; HTTPS is left to a reverse proxy.

- 2026-12-22 Map tracking (TD-35 slice 2, `map.rs`, `map_state.rs`): the server builds each game's enemies and boxes
  from the imported maps or the quest's own `.dat`, follows what is hit, defeated and opened, and reports drops that
  no enemy or box can have made. The final bosses' items, which no client asks for, are now requested by the server.
- 2026-12-22 Meseta: a running estimate per player; more than 999,999 in one drop or trade is refused in enforce mode,
  handing out more than a full bank could explain is reported only.
- 2026-12-22 Server-made drops (slice 3, `loot.rs`): `[drops] server`, `drop_rate`, `rare_rate`. Off by default.
- 2026-12-22 Joining a running quest (slice 4, `ship/join_quest.rs`, `gc_sync.rs`): quests marked `joinable` in the
  index (`quest import` sets it; an older index needs a re-import).
- 2026-12-22 Challenge: finished stages with team and time are kept (migration 0010) and ranked on the public site and
  with the console's `challenge` command.
- 2026-12-22 Public site: Players (characters, level, time played here), a page per character, Challenge rankings.
- 2026-12-22 Web console: Accounts tab (search, suspend, ban, mute, role, replace a lost access key); Items tab redone
  with type icons, item details and a Meseta estimate.

- 2026-12-22 Releases: a version tag builds, tests and publishes the Windows and Linux packages with SHA-256 hashes.
- 2026-12-22 Public site: Quests and Items pages with search; quests, items and map areas link to fan wiki articles
  (`wiki.rs`, `tools/wiki_links.py`: 797 links, each article confirmed to exist); news, drop rates and the next event
  on the Online page.
- 2026-12-22 Web console: Dashboard (problems, warnings, backups, news) and Moderation tabs; log level filter, pause and
  download. Automatic backups (`[backups]`, daily by default).

- 2026-12-22 Design pass on both sites: one type and colour system, readable contrast, side navigation and own dialogs in
  the console, notices after every action, phone layouts, keyboard tabs. `PRODUCT.md` records who the pages are for.
- 2026-12-22 Web console Items tab: the player's stats (without equipment) and equipped mag, following level-ups,
  materials, equipping, mag feeding and evolution (`growth.rs`). Mag cells are not followed until the player next joins.
- 2026-12-22 Public site: a character's page shows its stats, equipped items and mag as last saved (entering a lobby or
  leaving a team), never the rest of its inventory.
- 2026-12-22 Both sites: each area sits on its own darker panel (`.panel`), with boxes and fields inside one step lighter.
- 2026-12-22 Player page: every stat explains itself on hover, focus or tap. Both sites use Michroma, Orbitron and Oxanium, served by the server itself, with their line metrics corrected so text sits in the middle of buttons; sizes and gaps are whole pixels.
- 2026-12-22 Quests and Items are now two pages of the Hunter's Guide. The Players pages mark who is online and link the quest they are on.
- 2026-12-22 The default server name is `rappy-server`, on both sites, the tray and in the game, so it isn't mistaken for the
  Rappy client.
- 2026-12-22 Message of the day (`motd.rs`, migration 0012; newserv `WelcomeMessage`): a 0xD5 box after the first 0x61;
  its 0xD6 brings the main menu. Written on the console's MOTD tab with templates and a history. The limits, 480
  characters and 10 lines, come from the retail window and letter widths (pso-decomp); lines are broken between words
  because the game breaks them anywhere. Not tried live yet.
- 2026-12-22 MOTD extras (migration 0013): `{colours}` and `{live details}` in a text, start and end times (a timed
  message shows over the untimed one), a random tip when nothing is up, a preview in the console, and a restart or
  shutdown countdown for players online (`countdown.rs`; in memory, it only warns). Not tried live yet.
- 2026-12-22 Dashboard: whether each port can be reached from the internet (`port_check.rs`, asks portchecker.io on a
  button press, only for a public address; DNS is UDP and cannot be checked; HTTPS client: `ureq` with rustls), and a
  Copy button at each backup. `backup restore --from` takes a file name alone from the backups folder.
- 2026-12-22 Item history (`item_moves.rs`, migration 0014): the tracker's moves, saved every 5 s and on a clean stop, shown
  on the console's Items page for 30 days. Fixed with it: after 6x28 the client also sends a 6x29 for the fed item
  (newserv `on_feed_mag`), which the tracker counted as a second one. Tried live 2026-12-22: pick up, drop, feed, sell and bank.
- 2026-12-23 Found live: the game saves only equipped items during online play and the rest on Quit Game (pso-decomp
  `export_state_to_record`), so closing Dolphin early loses them. The Connect page, the countdown and the tips say so.
- 2026-12-23 Keeping items, off by default (`[items] keep_unequipped`, `keep_items.rs`): a small quest at login changes six
  instructions of the running game (newserv `ItemLossPrevention`), so its online saves keep every item and the carried
  Meseta. The quest checks the six old instructions first (they match the retail US Plus disc) and reports back with
  0xAA. It switches off the game's guard against copying items. A game that
  does not answer gets the normal login after 10 s, one that does not finish gets it at its next login.
  Tried live in Dolphin: joined a team with 4 items, picked up 2, closed Dolphin, came back with all 6 and the Meseta.
  The login fallback is only tested with simulated clients.
- 2026-12-23 Giving items from the console (`give <who> <item>`, Give item on the Items page, Give in the item history):
  a 6x5D at the player's last reported position (newserv `$item`), tracked, in the item history and audited.
  S-rank weapons cannot be made by name. Not tried live yet.
- 2026-12-23 Item picker and item sets (`catalog.rs`): the picker offers only what fits an item and warns about class and
  level; `[[items.sets]]` with a built-in Supply crate. All 767 items of the imported tables can be made at their limits
  and read back. Checked in a browser with sample answers (1280 px and 375 px). Not tried live yet. Mags cannot be given
  photon blasts.
- 2026-12-23 Chat commands `$exit` (6x73 in a quest, main menu from a lobby), `$matcount` (counters in the character's item
  slots 8-12, kept by the sanitiser, plus materials used in the team), `$minlevel` and `$maxlevel` (joining only, also for
  Meet; shown in `$li`). In a team without a quest `$exit` points to Quit Game: leaving there needs a change to the running
  game (newserv `ExitAnywhere`). Not tried live yet.
- 2026-12-23 Teams that stay open (`ship/open_teams.rs`; on for every new team, `$persist` turns it off): 30 minutes after everyone has left, one empty team per
  player, not kept once a quest starts or over a server restart. The next player leads it and gets its state from the
  server (enemies, boxes, doors, floor items, quest flags) the way a joiner of a running quest does; without imported
  maps only items and quest flags. An empty one-person team lets one player in, whoever comes first.
  The console counts down the time left and can close an empty team (`close <team number>`, audited; checked in a browser
  with sample answers). The in-game list has 64 places, teams with players first.
- 2026-12-23 `$ping` (0x1D, timed until the game answers). Optimisation pass: TCP_NODELAY on game connections, config
  reload off the async runtime, icon cached for a day, link-time optimisation for releases. Measured with 160 players:
  under 1 µs per game command, 0.15 ms per admin panel refresh, so the global ship lock stays.
- 2026-12-23 One switch opens doors for several players (`$swa`, chosen by the leader, not in quests; needs imported maps):
  6x0B for each door that lists the switch. The imported free-play maps have such doors in the Caves, Ruins and Episode 2.
  Neither command tried live yet.

## Tests run (Windows 11, MSVC, Rust 1.99.1)
- fmt ✔ · clippy `-D warnings` ✔ · `cargo test --workspace` ✔ 266/266 (66 protocol, 113 server unit, 2 program, 85 simulated GC
  sessions); the session suite passed 10 runs in a row. CLI smoke: moderation and IP-ban commands, audit output;
  backup while running, restore refused while running, restore + undo, second server refused.
- **Live (2026-12-21):** retail PSO Ep I&II Plus (US, rev 2) in Dolphin on the same PC: licence (0xDB), login, main
  menu, lobby, chat, `$li`, ship counter back to the main menu. Found and fixed: idle players dropped after 2 minutes
  (the server now pings); no drops from the leader's own kills, because private game commands addressed to the
  sender were not sent back (the leader's game rolls the drop when its own 6x60 returns, as newserv relays it); symbol chat dropped, because its sender id
  is at byte 4, not 2 (newserv `G_SymbolChat_6x07`; 6x7C likewise). Not yet tried live: games, guild cards, info board, quests, two clients.
- **Not tried live yet:** map checks, server-made drops, the final-boss items, joining a running quest, Challenge times.
  They follow newserv and pass simulated sessions, but no real game has seen them.
- **Not run:** Rappy client; Ctrl+C shutdown by a real signal. (The Linux build was run on 2026-12-22, see below.)

## Known limits (marked `shortcut:` in code)
- Game commands are checked structurally and for identity; characters are sanitised. Not checked: item contents,
  stats, game-command values other than table indexes (risk R5 remainder). Still not for a public server.
- Drops are made by the leader's game unless `[drops] server` is on; battle games always use the leader's. Items are not
  tracked in battle and Challenge quests (they hand out their own equipment). Quests: menu text in one language
  (scripts per language). Challenge times are what the game reports; the server's own clock is kept next to them.
- Per-IP limits key on the address seen by the socket (no proxy support); no per-account lockout.
  Only sub_version 0x36 accepted.
- Main menu: Go to lobby, Information (if configured), Disconnect, Clear license. Information text, quests, the word filter and events reload when the files change. Chat commands for players and moderators (no in-game IP bans or role changes); the word
  filter is plain substring matching (escapes or spacing get past it). Characters are recorded but never sent back to clients (save-only).

## Planned features
- Rare drop announcements: tell the team, or everyone online, when someone finds a rare. Who sees it is still open.
- Event rewards: a set of items for joining during an event or finishing a chosen quest. Needs saved gifts that wait until
  the player is in a team.
- Improvements menu (after the current features are tested live): optional changes to the running US Plus game, chosen by
  each player and applied at login the way `[items] keep_unequipped` is. The changes are in newserv's
  `system/client-functions`. Start with enemy HP bars, rare alerts, bug fixes, no rare selling and item details, one at a
  time and off by default. Check first: that they work together with `keep_unequipped`; and the shared bank and the four
  button layouts, which both keep data in temporary character slot 3. `$exit` without a quest needs it too.

## Next concrete task
More live testing with Dolphin (docs/guides/DOLPHIN.md): create and join games, guild cards, info board,
quests, then two clients at once. Rappy live runs still wait on CR-4/CR-7.
