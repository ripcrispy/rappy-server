# Licences and provenance (research)

Not legal advice. Flag anything uncertain for qualified review.

rappy-server itself is MIT-licensed (`LICENSE`, chosen by the owner on 2026-12-22). MIT notices of reused
third-party code are kept in `LICENSES/`.

| Source | Licence (verified at pinned commit) | rappy-server policy |
|---|---|---|
| Sylverant ship_server, login_server, libsylverant, shipgate, patch_server | AGPL-3.0 (`COPYING`) | behaviour study only; **no code copied** |
| Sylverant pso_patcher, Yggdrasill | GPL-3.0 (`COPYING`); pso_patcher also bundles KallistiOS-derived files | study only; no code copied |
| Sylverant pso_tools | **no root licence file**; file headers: 20 × "AGPL version 3", 1 × "GPL version 3" | treat as AGPL/GPL per file; no code copied |
| newserv | MIT (`LICENSE`, © 2026 Martin Michelsen) | code reuse allowed with notice; its `system/` folder holds game data → never copied |
| pso-decomp (github.com/zeroz41/pso-decomp) | MIT (`LICENSE`, © 2026 zeroz41 and contributors) | small numeric tables with notice; cloned ourselves, never taken from the Rappy client's copy |
| Rappy client | first-party, owner's project; README says it adapts MIT `pso-decomp` research | protocol facts only; no source copied |

Project artwork: `crates/rappy-server/assets/rappy-server.{ico,png}` is the owner's own icon (2026-12-22), cut from
the artwork they supplied; not derived from game or third-party assets.

## Code provenance log
Every port must add a row: origin repo, commit, file/function, licence, notice location.

| rappy-server file | Origin | Licence | Notice |
|---|---|---|---|
| `crates/rappy-protocol/src/cipher.rs` (`V3Cipher`) | newserv `src/PSOEncryption.cc` `PSOV3Encryption` @ `e37f12ab` — algorithm structure adapted to Rust | MIT | `LICENSES/newserv-MIT.txt`, file header |
| `crates/rappy-protocol/src/gc_game.rs` (`VARIATION_COUNTS`) | newserv `src/Map.cc` `counts_on` @ `e37f12ab` (numbers; Sylverant's AGPL copy not used as source) | MIT | `LICENSES/newserv-MIT.txt`, doc comment |
| `crates/rappy-protocol/src/gc_char.rs` (appearance limits, class flags) | newserv `src/PlayerSubordinates.hh` `enforce_lobby_join_limits_for_version` (V3 table) and `src/StaticGameData.cc` `class_flags_for_class` @ `e37f12ab` | MIT | `LICENSES/newserv-MIT.txt`, module doc |
| `crates/rappy-protocol/src/gc_subcmd.rs` (framing + rule table) | newserv `src/ReceiveSubcommands.cc` `on_subcommand_multi` and `subcommand_definitions` @ `e37f12ab`, classified by hand from each handler's checks | MIT | `LICENSES/newserv-MIT.txt`, module doc |
| `crates/rappy-server/src/map.rs`, `map_state.rs` (enemy and object layout, rare rolls, map state) | newserv `src/Map.cc`, `src/ReceiveSubcommands.cc` @ `e37f12ab`, rewritten in Rust | MIT | `LICENSES/newserv-MIT.txt`, module doc |
| `crates/rappy-server/src/keep_items.rs` (item-keeping change for the running game) | newserv `system/client-functions/ItemLossPrevention.s`, `system/quests/hidden/q88530-gc-e.bin.txt` @ `e37f12ab` | MIT | `LICENSES/newserv-MIT.txt`, module doc |
| `crates/rappy-server/src/catalog.rs` (item choices and names of specials; the tables are operator-supplied) | newserv `src/ItemData.hh`, `src/ItemNameIndex.cc`, `src/StaticGameData.cc` @ `e37f12ab`, rewritten in Rust | MIT | `LICENSES/newserv-MIT.txt`, module doc |
| `crates/rappy-server/src/loot.rs` (how drops are rolled; the tables are operator-supplied) | newserv `src/ItemCreator.cc` @ `e37f12ab`, rewritten in Rust | MIT | `LICENSES/newserv-MIT.txt`, module doc |
| `crates/rappy-server/src/growth.rs` (stats, mag layout, feeding and evolution; the tables are operator-supplied) | newserv `src/Items.cc` `apply_mag_feed_result`, `src/ItemData.cc`, `src/LevelTable.hh` @ `e37f12ab`; pso-decomp `TObjAction.cpp` `recalc_combat_stats`, `PlayerClassStats.cpp` HP/TP factors @ `5a79d15c`; rewritten in Rust | MIT | `LICENSES/newserv-MIT.txt`, `LICENSES/pso-decomp-MIT.txt`, module doc |
| `crates/rappy-protocol/src/gc_sync.rs` (state for players joining a quest) | newserv `src/SendCommands.cc` @ `e37f12ab`, rewritten in Rust | MIT | `LICENSES/newserv-MIT.txt`, module doc |

| `crates/rappy-protocol/src/gc_char.rs` (`TECH_CAPS`, technique-level split) | pso-decomp `src/pso/player/PlayerClassParams.cpp` `class_technique_cap_table`, `PlayerTechniqueStateLevels.cpp` `split_capped_value` @ `5a79d15c` (numbers; the owner approved this game-derived table on 2026-12-21) | MIT | `LICENSES/pso-decomp-MIT.txt`, doc comment |

Test vectors in `cipher.rs` are numeric facts taken from the Rappy client's KATs (cited in the test), not code.

## Runtime dependencies
Crates in `Cargo.lock` (tokio, clap, serde, toml, tracing, rusqlite + bundled SQLite (public domain), thiserror, argon2, getrandom)
are MIT and/or Apache-2.0. Run `cargo tree` for the full list; a `cargo deny` licence gate is an open task.

## Fonts
`crates/rappy-server/assets/fonts/`: Michroma, Orbitron and Oxanium, the Latin `.woff2` files that Google Fonts serves,
unchanged (downloaded 2026-12-22). SIL Open Font License 1.1: `LICENSES/{michroma,orbitron,oxanium}-OFL.txt`. Both sites
serve them themselves; no page contacts Google.

## Links to fan wikis
`crates/rappy-server/assets/wiki.tsv` holds names and article addresses on the Ephinea PSO Wiki (wiki.pioneer2.net) and
the Phantasy Star Wiki (phantasystar.fandom.com, CC BY-SA). No article text or images are copied. Both are credited in
the README and at the bottom of every public page. `tools/wiki_links.py` rebuilds the list from the first wiki's title
index; it lists the hand-checked exceptions.
