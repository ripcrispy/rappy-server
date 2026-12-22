# Sylverant architecture notes

All AGPL-3.0: studied for behaviour only; no code copied. Commits in `REFERENCE_COMMIT_PINS.md`.

## Process topology
`login_server` (all client versions, one process) → reads ship list from MySQL → sends 0x19 redirect.
`ship_server` (one per ship, many blocks) ↔ `shipgate` over TLS (GnuTLS, CA-signed ship certs; `shipgate/src/shipgate.c`
`init_gnutls`) ↔ MySQL. `patch_server` separate (PC 10000/10001, BB 11000/11001). Lua scripting in ship and shipgate
(`ship_server/src/scripts.c`, `shipgate/src/scripts.c`).

## login_server
- Ports per client family (`src/login_server.c` L90–130): DC 9200/9201/9000, PC 9300, GC 9100/9001, Ep3
  9103/9003/9203/9002, BB separate, Xbox gateway.
- Per-connection key generation with `genrand_int32` (MT) and `CRYPT_CreateKeys(..., CRYPT_GAMECUBE)` (`src/login.c`).
- GC licence check `handle_gchlcheck` (`src/dclogin.c` L885): maps sub_version → client type/region, IP ban →
  `gamecube_clients` lookup by **first 8 serial chars + first 12 access-key chars**, guildcard ban, already-online,
  privilege level → 0x9A code.
- `handle_gclogine` (L1152): re-looks-up serial/key, skips 0xB2 version detection for Plus ("plus versions will
  immediately disconnect if they receive a packet 0xB2"), sends 0x04 with guildcard.
- Credentials compared as plaintext columns in MySQL; SQL built with `sprintf` + escaping.

## ship_server
- Welcome 0x02 + V3 cipher per client (`src/clients.c` ~L238).
- `gc_process_login` (`src/block.c` L1134): episode allow-flags, ban checks, **trusts guildcard from the 0x9E**,
  meet-user extension (0x150 size) selects a lobby, then 0x04 + 0x83 + 0x95.
- Player data handler copies inventory, renumbers item IDs `0x00210000|i`, then auto-joins a lobby and sends 0x67.
- `subcmd.c` validates/relays 0x60/0x62/0x6C/0x6D subcommands per version; `items.c`, `ptdata.c`, `rtdata.c`,
  `pmtdata.c` load item/drop tables from external files.

## Lessons for rappy-server
- Keep the role split (login / ship / shipgate) as internal boundaries; run in one process by default.
- Do not trust client-reported guild card numbers across the redirect.
- Parameterised SQL only; store a verifier, not plaintext, for access keys where the protocol allows (it does for GC:
  the key arrives in the 0xDB/0x9E body).
- Shipgate-style mutual TLS for inter-server links is a good precedent for Phase 9.
