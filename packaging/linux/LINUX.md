# Running rappy-server on Linux

On Linux, rappy-server runs as a systemd service with every feature it has on Windows:
- the GameCube login and ship;
- the public site (Online, How to connect, Register);
- the web admin console;
- DNS;
- events, quests and item tracking.

Only the tray icon is Windows-only. On Linux, the web admin console and the commands below take its place.

Tested on Ubuntu 24.04 (x86_64).

## 1. Get the program

Download `rappy-server-<version>-linux-x86_64.tar.gz` and `SHA256SUMS.txt` from the
[releases page](https://github.com/ripcrispy/rappy-server/releases), and check the download:

```sh
sha256sum -c --ignore-missing SHA256SUMS.txt
```

Or build an archive from a checkout:

```sh
packaging/linux/package.sh        # needs Rust (rustup), gcc and Python 3; prints dist/<archive>
```

## 2. Install

```sh
tar xzf rappy-server-*-linux-*.tar.gz
cd rappy-server-*-linux-*/
sudo ./install.sh
```

This does four things:
- creates the `rappy` system user;
- installs `/usr/local/bin/rappy-server`;
- installs the `rappy-server` systemd service;
- on the first install only, writes `/var/lib/rappy-server/rappy.toml`.

Everything the server keeps lives in `/var/lib/rappy-server`:
- `rappy.toml`, the config;
- `data/`, the database, backups and logs;
- `content/`, quests and map data.

Running `install.sh` again with a newer archive updates the program and keeps all of these.

## 3. Configure

Edit `/var/lib/rappy-server/rappy.toml` (`sudo -u rappy nano /var/lib/rappy-server/rappy.toml`). For a server people
reach over the internet, the usual sections are:

```toml
[gc_login]
bind = "0.0.0.0:9103"
public_address = "203.0.113.5:9103"   # this machine's public IP; the Connect page's AR code is made from it
ship_bind = "0.0.0.0:9101"            # needed for the guild card "Meet" button

[web]
bind = "0.0.0.0:8080"                 # the public site; better behind an HTTPS reverse proxy

[admin]
bind = "127.0.0.1:8090"               # the admin console: this machine only (see "Admin console" below)
```

The example config explains every section (events, items, DNS for real consoles, and more). Before you start the
server, check the file:

```sh
sudo -u rappy rappy-server --config /var/lib/rappy-server/rappy.toml check-config
```

Set the admin console's password. It reads the password from the first line of input, at least 10 characters:

```sh
sudo -u rappy rappy-server --config /var/lib/rappy-server/rappy.toml admin set-password
```

## 4. Start

```sh
sudo systemctl enable --now rappy-server   # start now and at every boot
systemctl status rappy-server
journalctl -u rappy-server -f              # the log (also live in the admin console)
```

Stopping (`sudo systemctl stop rappy-server`) closes the database cleanly. Most edits to `rappy.toml` apply within a
few seconds without a restart. Listener addresses (`bind`) need `sudo systemctl restart rappy-server`.

## Firewall

Open only what players use:
- the login port, 9103/tcp;
- the ship port, 9101/tcp, for "Meet";
- the public site, 8080/tcp (or 443 behind a proxy);
- DNS, 53/udp, if `[dns]` is set.

Never open the admin port. The service may bind port 53 without running as root.

## Admin console

The console is plain HTTP, so it listens on the server itself. Reach it from your own PC through SSH:

```sh
ssh -L 8090:127.0.0.1:8090 you@your-server
```

Then open http://127.0.0.1:8090 on your PC. The public site's "Admin console" link uses the same address, so it works
while the tunnel is open.

## Commands

The Windows admin prompt's commands are the same program. A short alias saves typing:

```sh
alias rs='sudo -u rappy rappy-server --config /var/lib/rappy-server/rappy.toml'
rs account add <name>         # an account
rs gc-license add ...         # a GameCube licence (the access key on stdin)
rs backup create              # safe while the server runs
rs moderation --help          # bans, mutes, kicks; the running server applies them within seconds
rs --help                     # everything else
```

## Quests and map data

Quests and map data are operator-supplied and never part of a release. Copy newserv's `system` folder to the server,
then:

```sh
rs quest import /path/to/newserv/system/quests
rs data import /path/to/newserv/system
```

The running server picks them up within a few seconds.

## Moving the server

1. Stop the old server.
2. Copy `/var/lib/rappy-server` to the new machine.
3. Install the new machine from the archive.
4. Set `public_address` to the new IP.

The How to connect page then shows players an AR code for the new address.
