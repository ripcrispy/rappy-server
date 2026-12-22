# Running the server

Examples use `rappy-server`. On Windows that is `.\target\release\rappy-server.exe`, or `rs` in the tray's admin
prompt.

## Build

| System | Needs |
|---|---|
| Windows | [Rust](https://rustup.rs) and Visual Studio C++ Build Tools with a Windows SDK |
| Linux | [Rust](https://rustup.rs) and a C compiler (`gcc`) |

rustup installs the pinned Rust version (`rust-toolchain.toml`) by itself.

```sh
cargo test --workspace
cargo build --release
```

## Make a release

1. Write what is new in `CHANGELOG.md`. Set the new `version` in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, commit and push.
2. Tag it: `git tag v0.4.0`, then `git push origin v0.4.0`.

GitHub Actions tests and builds the Windows and Linux packages and publishes them with their SHA-256 hashes. A tag that
doesn't match the version stops the release.

## Configure

```sh
cp config/rappy.example.toml config/rappy.toml
rappy-server check-config
```

The example config explains every section:
- `[server] name` is the name players see on the website and in the game (up to 16 characters fit there).
- Enable `[gc_login]` to accept GameCube players.

| Option | Default |
|---|---|
| `--config <file>` | `config/rappy.toml` |
| `--data-dir <dir>` | `paths.data_dir` from the config |

## Run

```sh
rappy-server run       # Ctrl+C stops it and closes the database cleanly
rappy-server health    # exit 0 when the database is present, migrated and intact
```

- Only one server can use a data directory at a time.
- Most config and content changes load within about 10 seconds, without a restart. The log says what reloaded.
- Listener addresses and limits need a restart.

## Windows tray

`rappy-server-tray.exe` runs the server with an icon in the notification area instead of a console window.

```powershell
.\target\release\rappy-server-tray.exe                        # uses config\rappy.toml
.\target\release\rappy-server-tray.exe --config path\to\rappy.toml
```

| Menu item | Does |
|---|---|
| Status line | Players online |
| Open web console | The [admin console](WEB.md#admin-console) (if `[admin]` is set) |
| Open server console | The live log |
| Open admin prompt | PowerShell where `rs <command>` runs commands against this server |
| Open the public site | The [public site](WEB.md#public-site) (if `[web]` is set) |
| Edit config file / Open data folder | As named |
| Restart server | Restarts with the current config, listeners included |
| Exit | Stops the server cleanly |

The log is also written to `<data_dir>/logs/rappy-server.log`.

## Linux

See [packaging/linux/LINUX.md](../../packaging/linux/LINUX.md) to install it as a systemd service.

## Backups

The server makes a backup every day by itself and keeps the newest seven. Change that in the config:

```toml
[backups]
every_hours = 24            # 0 turns automatic backups off
keep = 7                    # backups made by hand are never deleted
```

They are on the same disk as the server, so copy one elsewhere now and then.

You can also make them by hand, from the admin console's Dashboard or here. Backups work while the server runs. Restoring needs it stopped, and saves the current database first.

```sh
rappy-server backup create      # data/backups/rappy-<UTC time>.sqlite3
rappy-server backup list
rappy-server backup restore --from rappy-20261220-120000.sqlite3 --yes
```
