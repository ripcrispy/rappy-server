# Security model (initial)

## Trust boundaries
1. **Legacy client sockets** — untrusted. Legacy ciphers are obfuscation, not security: anyone on path can read
   serials/access keys. Public hosting must be documented as such; prefer LAN/VPN.
2. **Admin surfaces** — CLI on the host today; any future API binds to localhost by default and requires auth.
3. **Inter-server (shipgate)** — mutual TLS only (Sylverant precedent: GnuTLS with CA-signed certs).
4. **Content/mod packages** — untrusted archives: path traversal, symlinks, size bombs rejected.

## Decisions taken now
- Never log credentials, keys, cipher state, or full credential-bearing packets.
- Parameterised SQL only.
- GC access keys arrive in cleartext inside the (weakly) encrypted 0xDB/0x9E, so storing a **salted verifier**
  (not the key) is feasible — confirm in Phase 2 (Q4).
- Stage-2 (ship) login must be bound to stage-1 by a server-issued token in the opaque 0x20-byte client_config,
  authenticated with a server-side key; never trust a client-supplied guild card number (Sylverant does).
- Protocol decoders: size-checked before allocation, never panic on input, fuzzed (Phase 2).
- DNS role: authoritative for configured names only; never a recursive resolver.

## Data kept about players
- Accounts, licence serials (as integers) with Argon2id access-key verifiers, and characters (inventory, appearance,
  stats, game records) as the client sent them. Also, per account, the latest character name and mail auto-reply
  text (migration 0007, so offline players can auto-reply; cleared when the player switches it off). Info board and
  blocked senders are not stored (both are kept in memory while online; the info board is shown to the room).
- Backups (`<data_dir>/backups/`, gitignored with the data dir) hold all of the above, verifiers included: treat
  them like the live database (private storage, no sharing). Restore needs `--yes` and keeps a `pre-restore-…` copy.

## Moderation (2026-12-20)
- Timed or permanent account bans (login answer 0x0F "suspended"; online players are disconnected with a message),
  mutes (chat blocked, player told once), kicks. Applied by the running server within 5 s by polling the database;
  admin commands never talk to the server over the network.
- Every moderation action is written with its audit row in one transaction: time, actor (OS user or `--by`),
  action, target, detail/reason. `rappy-server moderation audit` lists them.

## Per-IP limits (2026-12-21)
- GC listener: at most `max_connections_per_ip` (8) simultaneous connections per address, plus the global cap (256).
- Brute force: each bad serial or bad access key takes one of `max_failed_logins_per_ip` (5) tokens, refilled one
  per minute. With none left, new connections from that address close before 0x17, so no Argon2 work is done.
  Concurrent connections already open may still each make one attempt (bounded by the connection limit).
- The optional ship port (`ship_bind`, TD-29) shares the cap and the per-IP table: a bad 0x9E licence there takes the
  same token, and a locked-out address is refused on both ports.
- Players behind one NAT share both limits. The address is the TCP peer; there is no proxy header support.

## IP bans (2026-12-21)
- `moderation ip-ban` stores an address or network (IPv4/IPv6 with prefix, host bits cleared; IPv4-mapped IPv6 is
  treated as IPv4) with an expiry and reason, audited. The server reloads bans every 5 s: new connections from a
  banned address close before 0x17; online players on it get a message and are disconnected.
- Players behind one NAT share a ban. Widening a ban (e.g. `/0`) is allowed and would lock everyone out: check
  `moderation ip-bans` after banning a network.

## Guild cards (2026-12-21)
- Simple mail is rebuilt by the server with the real sender (guild card and character name); the client's sender
  fields and the uninitialised bytes after the text are discarded. Mail shares the chat rate limit and the mute.
- A player's blocked list (from their own 0x61) stops mail and searches from those guild cards silently.
- A search reveals only lobby/game and character name of an online player who does not block the searcher.

## Chat commands (2026-12-21)
- Player commands only; nothing a command does needs privileges. Commands share the chat rate limit; arguments are
  not logged. `$password` is limited to the game leader and never echoes the password to others.

## Moderator role (2026-12-21)
- A game client proves its account only with the legacy GC licence (serial + access key over the weak V3 cipher),
  so in-game power is kept small: moderators can kick, mute, ban/unban accounts and announce; they cannot change
  roles, ban IPs, touch accounts, licences or backups (CLI only), and cannot act on other moderators.
- Every in-game action is audited with actor `mod:<username>`; the role is checked on every command.

## Word filter (2026-12-21)
- Operator-listed words are masked in chat, mail and game names. It is a courtesy filter, not a safety control:
  escapes and spacing get past it; moderation (mute, kick, ban) remains the real tool.

## Quests (2026-12-21)
- Quest files are operator-supplied game data in the gitignored content dir; the index rejects absolute paths and
  `..`, and caps file sizes at what the 0x13 chunk index can address. The server sends the bytes unchanged.
- Chunk acknowledgements only release the next chunk of the quest the game loaded, and only for a member still
  loading it, so a client cannot pull other files or loop transfers.

## DNS responder (2026-12-21)
- Optional (`[dns]`). It answers anyone who can reach it with the configured address, so bind it only where your
  players are. Replies are about the size of the query (no amplification beyond a few bytes); responses, malformed
  packets and banned addresses get no answer. Queried names are logged at debug level only.

## Sign-up page (2026-12-22)
- Optional (`[web]`). Anyone who reaches it can create accounts, so the only brake is the per-IP quota (default 3 a
  day, in memory, reset by a restart), the 64-connection cap and a 10 s limit per request; banned addresses are
  refused. Requests are capped (8 KiB head, 1 KiB body, no chunked bodies) and every value echoed back is
  HTML-escaped; pages carry a strict Content-Security-Policy, `no-store` and no cookies.
- The access key is generated from the OS random source, shown once and stored only as an Argon2id verifier; it is
  never logged (the log has the account name, serial and address). It travels in plain HTTP unless a TLS proxy is in
  front, so do not expose the port directly to the internet.
- Not done: CAPTCHA or e-mail checks, a way to see a lost key again (an operator adds a new licence instead).

## Stored mail (2026-12-22)
- Mail to an offline player is kept in the database until they next enter a lobby, at most 20 per recipient (more
  are refused) and only for accounts that exist; the normal mail rate limit and word filter apply first. Mail from
  a sender the recipient blocks at delivery time is dropped.

## Web admin console (2026-12-22)
- Optional (`[admin]`), its own listener, loopback-only unless `allow_remote = true`; plain HTTP, so remote use only
  behind HTTPS. One admin password (Argon2id, migration 0009, `admin set-password`); without one, nobody can log in.
- Sessions: 32 random bytes in an HttpOnly, SameSite=Strict cookie, 12 h, in memory (a restart logs everyone out).
  Login: 5 wrong passwords per address, then one try per 30 s. POSTs must be JSON and, if an Origin is sent, from the
  console's own host (no cross-site requests). Request heads 8 KiB, bodies 256 KiB, 32 connections.
- The page loads only its own script and style (CSP `default-src 'none'`, `script-src 'self'`) and inserts server data
  as text. Commands are logged by name only (a licence command carries an access key); moderation is audited as
  `console`. Config saves are validated first and keep the previous file as `.bak`.
- Found while building it: client-sent 6x94 (warp) was relayed, letting a modified client move other players; it is
  now refused (newserv `on_warp` does the same). Only the console sends warps, privately to one player.
- 2026-12-24 Six game commands carry a number the receiving game uses as an array index without checking it: 6x5C, 6x63,
  6x67 and 6x76 (floor), 6x69 (NPC type and slot) and 6x7D (player marked ready). A modified client could crash other
  players' games or change their memory. Out-of-range numbers are now dropped and logged (`gc_subcmd::in_range`). Found by the
  Rappy project. A 6x69 that creates an NPC in a slot a player is using is dropped too (newserv `on_npc_control`).
- 2026-12-24 6x70 (a player's data, sent to someone joining) was relayed with any client id: above 3 the joiner's game reads
  past a table, below that it replaces another player. It must now be the sender's own, complete, and hold at most 30
  items (the game trusts the count). Its class, looks and technique levels are cleaned as at login (`gc_sync::clean_players`).
- 2026-12-25 6x6B-6x6E (enemies, objects, floor items and flags for someone joining) are packed, and the joiner's game unpacks
  them without a limit and trusts the packed size in the command. A modified client could overwrite the joiner's memory.
  The packed size must now lie within the command and the result must fit the game's memory. The item counts in 6x6D and
  the sizes and positions in 6x6E are checked too (`floor_items_fit`, `set_flags_fit`), and the server itself sends at
  most 50 items per floor in a 6x6D, the rest one by one. Any member may still send them, not only the leader.

## Item tracking (2026-12-22)
- Each team's floor items and inventories are followed (TD-35). An item command or trade offer that does not add up
  is logged as a warning and counted per player (web console); `[items] enforce` drops the command or cancels the
  trade. Off by default until checked live. With imported maps, drops must also come from a real, unused enemy or box.
- Meseta is an estimate (withdrawals and shop sales are not reported); only impossible amounts can be blocked.
- With `[drops] server` clients cannot choose what drops at all: their own drop commands are refused.
- Partly closes R1/R5: item contents are not checked, and characters loaded from a memory card are taken as they are.
- Challenge times come from the game and can be forged; compare the server's clock (`challenge` command).

## Accounts and profiles (2026-12-22)
- The Accounts tab changes accounts through the same audited commands as the command line. A replaced access key is
  shown once, never logged or audited, and stored only as a hash.
- Public pages show character names, levels and times, never account names, serials, guild cards or addresses.
  Suspended and banned accounts are left out.

## Links to other sites (2026-12-22)
- Quest, item and map links come only from a list compiled into the program, never from content, players or the wikis.
  They open in a new tab without a referrer. The server itself never contacts those sites.
- News is plain text written by the admin and is shown as text, never as HTML.

## Not yet implemented
Per-account lockout; creating accounts and licences in the audit log (suspending and replacing keys in the web console
are audited).
