# Architecture overview

Modular monolith: one portable binary (`rappy-server`) runs every role; roles are internal boundaries that can
later run as separate processes. Rationale and alternatives: `../TECHNICAL_DECISIONS.md`.

```text
 GC Plus / Rappy   GC   DC v1/v2   PC v2      BB
        \           |      |        /         /
   per-profile adapters: handshake → framing → cipher → message codecs   (Phase 2+)
                          |
          session state machine + compatibility policy (data-driven)
                          |
   login role ── ship role (blocks, lobbies, games) ── content/quests ── admin
                          |
        SQLite (data dir) · content dir · logs        shipgate role (Phase 9, mTLS)
```

## Roles and boundaries (planned)

| Role | Owns | Talks to | Phase |
|---|---|---|---|
| login | greeting, licence check, account/identity lookup, ship menu, redirect | persistence, ship registry | 2 |
| ship | blocks, lobbies, games, chat, relaying 0x6x subcommands, char-data intake | persistence, compatibility policy | 2–3 |
| shipgate | ship registry, heartbeats, cross-ship messages | ships over mTLS | 9 |
| patch | legacy PC/BB patch protocol; optional HTTPS manifests | content dir | 7 |
| dns | authoritative answers for configured PSO hostnames only, no recursion | — | 2 (optional) |
| admin | CLI first, local-only API later | everything, audited | 1+ |

Concurrency plan (Phase 2): one tokio task per connection for I/O; each lobby/game owned by a single task that
receives commands over a bounded channel (no global lock). SQLite on a dedicated blocking thread.

## Workspace — deliberate deviation from the proposed 20-crate layout
Today: `crates/rappy-protocol` (pure: header, V3 cipher, GC login codecs; no I/O) and `crates/rappy-server`
(lib + bin: `config`, `db`, `identity`, `gc_login`). New crates are split out only when a real boundary appears. `rappyctl` will start as subcommands of the same binary.

## Data layout
`<root>/config/rappy.toml`, `<root>/data/rappy.sqlite3` (WAL), `<root>/content/`, `<root>/logs/`.
Relative config paths resolve against the config file's directory; `--data-dir` overrides.
