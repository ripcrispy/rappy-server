# Rappy client compatibility status

Vocabulary shared with the client's `docs/SERVER_COMPATIBILITY.md`: untested → protocol-understood → locally
simulated → connection-tested → login-tested → lobby-tested → room-tested → gameplay-tested.

| Rappy snapshot | rappy-server | Protocol connectivity | Playable gameplay |
|---|---|---|---|
| `68502ce` (2026-12-20) | Phase 1 skeleton (no listeners) | **protocol-understood** (stage-1 + ship login flow documented both sides) | not applicable (client has no gameplay yet) |
| `2573543` (2026-12-20) | Phase 2 slice 1: stage-1 listener (0x17 → 0xDB → 0x9A) | **locally simulated** on the server side (own simulator, not the Rappy client); live run pending, see the contract's interop procedure | not applicable |
| `2573543` (2026-12-20) | Phase 2 slice 2: login + lobby on one connection | **locally simulated** (server simulator). Rappy can use stage 1 today; the lobby path needs Rappy to send 0x9E + 0x61 on the same connection (CR-4) | not applicable |
