# Repository inventory

What each reference is, where its relevant code lives, and how `rappy-server` uses it.
Commits: `REFERENCE_COMMIT_PINS.md`. Paths below are relative to each repo root.

| Repo | Language / build | Role for rappy-server | Key paths |
|---|---|---|---|
| ship_server | C, autotools | Gameplay ship: blocks, lobbies, games, subcommands, items, quests, GM, Lua scripts | `src/block.c` (per-version login + dispatch), `src/clients.c` (welcome + cipher setup), `src/lobby.c`, `src/subcmd.c`, `src/items.c`, `src/quests.c`, `src/scripts.c`, `src/shipgate.c`, `src/packets.h` |
| login_server | C, autotools | Per-version login, licence check, ship list, redirect; BB character server | `src/login_server.c` (ports), `src/login.c` (connection + key setup), `src/dclogin.c` (DC/PC/GC/Xbox handlers), `src/bblogin.c`, `src/bbcharacter.c`, `src/login_packets.c` |
| libsylverant | C | Shared: legacy encryption, DB wrapper, config, quest + item helpers, MT RNG | `src/encryption/`, `src/database/`, `src/utils/`, `include/sylverant/*.h` |
| shipgate | C, GnuTLS | Ship registration/heartbeat/relay hub; TLS with CA-signed ship certs | `src/shipgate.c` (TLS setup, accept loop), `src/ship.c`, `src/packets.{c,h}` |
| pso_tools | C | Format tools: `bmltool`, `prstool`, `pso_artool`, `qst_tool`, `quest_enemies`, `xboxdlqconv` | one directory per tool |
| pso_patcher | C, KallistiOS-derived | Dreamcast boot-disc runtime patcher (redirect, Ultimate map fix, HL-check disable, BGM table) | `patcher/`, `loader/`, `img-enc/`, `README` |
| Yggdrasill | C++/MFC, VS solution | Windows PSO PC v2 launcher (`Yggdrasill`) + injected proxy DLL (`Mithos`, d3d8/dinput8 wrapper) that patches the running PC v2 process | `Yggdrasill/YggdrasillDlg.cpp` (DetourCreateProcessWithDll of `pso.exe -online`), `Mithos/dllmain.cpp` (in-memory patches, server address) |
| patch_server | C | Legacy PC/BB patch protocol server (ports 10000/10001 PC, 11000/11001 BB) | `src/patch_server.c`, `src/patch_packets.{c,h}`, `src/patch_config.c` |
| newserv | C++20, CMake, asio | Independent all-in-one server + proxy + format tools; best-documented command catalogue | `src/CommandFormats.hh` (every command, all versions), `src/ReceiveCommands.cc`, `src/SendCommands.cc`, `src/PSOEncryption.cc`, `src/Compression.cc`, `src/Quest*.cc`, `src/DNSServer.cc`, `src/PatchFileIndex.cc`, `README.md`, `system/config.example.json` |

## Notes per repo

- **Sylverant is a multi-process system**: login_server ↔ MySQL; ship_server ↔ shipgate (TLS) ↔ MySQL.
  rappy-server keeps the same *roles* but runs them in one process by default (`../architecture/OVERVIEW.md`).
- **newserv ships game data** in `system/`. Nothing from `system/` is copied into rappy-server.
- **pso_patcher** targets Dreamcast discs only; it is a client-side boot disc, not a server component.
- **Yggdrasill** targets original PSO PC v2 (`pso.exe`, `option.exe`), not Blue Burst.
- **patch_server** is PC/BB only; Dreamcast and GameCube never talk to it.
