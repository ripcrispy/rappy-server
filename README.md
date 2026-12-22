<p align="center">
  <img src="crates/rappy-server/assets/rappy-server.png" alt="rappy-server logo" width="160">
</p>

<h1 align="center">rappy-server</h1>

<p align="center">
  <img src="https://img.shields.io/badge/status-early%20development-yellow" alt="Status: early development">
  <img src="https://img.shields.io/badge/rust-1.99-orange?logo=rust" alt="Rust 1.99">
  <img src="https://img.shields.io/badge/platforms-Windows%20%7C%20Linux-blue" alt="Platforms: Windows and Linux">
  <img src="https://img.shields.io/badge/GameCube-Ep%20I%20%26%20II%20Plus-8A2BE2" alt="GameCube Ep I & II Plus">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-green" alt="License: MIT"></a>
</p>

<p align="center">A Phantasy Star Online server written in Rust.</p>

## Features

- **Online play**: login, lobbies, chat, teams, guild cards, mail, trading and symbol chat
- **Quests**: online, battle, challenge and download quests, imported from newserv-style folders
- **Lobby events**: scheduled by date, or forced from the config
- **Public site**: news, who's online and their quests, player stats and equipment, Challenge rankings and registration
- **Hunter's Guide**: the server's quests and items, with links to fan wiki guides
- **Admin console**: dashboard, news, message of the day, live log, moderation, accounts, player stats and items, and a config editor
- **Automatic backups**: every day, keeping the newest seven
- **Fair play**: items, Meseta, enemies and boxes are followed to spot cheating
- **Server drops**: optional, with drop and rare rates you choose
- **Moderation**: bans, IP bans, mutes, kicks, roles and an audit log
- **Live reload**: most config and content changes apply without a restart
- **Runs anywhere**: Windows (with a tray icon) and Linux (systemd service)

## Platform support

| Client | Status |
|---|---|
| GameCube: Ep I & II Plus | Supported (tested with the US disc in Dolphin) |
| Rappy (our own client) | Planned, in development |
| Dreamcast | Planned |
| Xbox | Planned |

Progress details: [docs/PROJECT_STATUS.md](docs/PROJECT_STATUS.md).

## System requirements

| | Needs |
|---|---|
| Windows | 64-bit Windows 10 or 11 |
| Linux | 64-bit (x86_64) with systemd: Ubuntu 22.04, Debian 12 or newer |
| Memory | 100 MB free |
| Disk | 100 MB free, plus your quests and backups |

To build it yourself, you also need [Rust](https://rustup.rs) and a C compiler.

## Download

Ready-made programs for Windows and Linux, with their SHA-256 hashes, are on the
[releases page](https://github.com/ripcrispy/rappy-server/releases). Each has a short guide inside.

## Build from source

```sh
cargo build --release
cp config/rappy.example.toml config/rappy.toml    # enable [gc_login], [web] and [admin]
./target/release/rappy-server check-config
./target/release/rappy-server run
```

On Windows, run `.\target\release\rappy-server-tray.exe` for the tray icon instead.

Players then open the public site's **How to connect** tab, or follow
[docs/guides/DOLPHIN.md](docs/guides/DOLPHIN.md).

## Documentation

| Guide | Covers |
|---|---|
| [Running the server](docs/guides/RUNNING.md) | Build, config, tray, backups |
| [Windows](packaging/windows/WINDOWS.md) | Install and run from a release |
| [Linux service](packaging/linux/LINUX.md) | Install and run with systemd |
| [Public site and admin console](docs/guides/WEB.md) | Each page, registration, AR codes, the web console |
| [Accounts and moderation](docs/guides/ACCOUNTS.md) | Accounts, licences, bans, roles |
| [Quests, events and game data](docs/guides/CONTENT.md) | Quests, item tracking, events, chat filter |
| [Connecting with Dolphin](docs/guides/DOLPHIN.md) | Player setup, the AR code, same-PC hosting |
| [Architecture](docs/architecture/OVERVIEW.md) | How the server is built |

## Project layout

```text
config/      example configuration (your own config is gitignored)
content/     your quests and game data (gitignored)
crates/      Rust workspace: protocol and server
docs/        guides, research, architecture and status
packaging/   Windows and Linux release scripts, Linux service
tools/       developer scripts (wiki links)
```

## License

[MIT](LICENSE). Bundled third-party notices are in [LICENSES/](LICENSES/).

## Credits

Thank you to these projects. Their years of work on how the game and its servers talk made this one possible:

- [newserv](https://github.com/fuzziqersoftware/newserv)
- [Sylverant](https://github.com/Sylverant)
- [pso-decomp](https://github.com/zeroz41/pso-decomp)

Quests, items and maps link to guides on the [Ephinea PSO Wiki](https://wiki.pioneer2.net/) and the
[Phantasy Star Wiki](https://phantasystar.fandom.com/). Thanks to everyone who writes them. This project is not
connected to any of the projects or sites named here.

## Legal

- This repository contains no game files. Quests and game data are supplied by each server's operator.
- A few small tables come from MIT-licensed projects (newserv, pso-decomp).
- Provenance: [docs/research/LICENSES_AND_PROVENANCE.md](docs/research/LICENSES_AND_PROVENANCE.md).
- Phantasy Star Online is a trademark of SEGA. This project is not affiliated with SEGA.
