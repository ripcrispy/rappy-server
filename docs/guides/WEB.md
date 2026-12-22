# Public site and admin console

Both are plain HTTP. Put an HTTPS reverse proxy in front of the public site if it faces the internet.

## Public site

Enable it with `[web]`:

```toml
[web]
bind = "0.0.0.0:8080"
registrations_per_ip_per_day = 3
```

| Tab | Shows |
|---|---|
| Online | Players, teams, running quests, lobbies and the lobby event. Names only: no addresses or guild cards. Refreshes every 30 seconds. |
| Players | Characters by level, with a page for each: class, Section ID, time played here, Challenge times |
| Challenge | The fastest teams for each stage |
| How to connect | Dolphin steps and an Action Replay code for this server, with a Copy button |
| Register | Makes an account with a serial number and access key, shown once |

The AR code is made from the config at start-up, so a moved server shows its new address. It uses the first of
these that gives an address:
1. `gc_login.public_address`;
2. the `gc_login` bind address;
3. `dns.address`, when the login listens on all addresses.

It works with the US Ep I & II Plus disc (`GPOE8P`).

## Admin console

Enable it with `[admin]` and set a password (at least 10 characters):

```toml
[admin]
bind = "127.0.0.1:8090"     # this machine only, unless allow_remote = true
```

```sh
"<password>" | rappy-server admin set-password
```

| Tab | Has |
|---|---|
| Players & teams | Who is online: character, lobby or team, map, quest. Buttons to message, unstick, kick, mute and ban. |
| Items | A player's tracked inventory and Meseta, and suspicious item activity |
| Accounts | Search by account, character, serial or guild card. Suspend, ban, mute, make moderator, or replace a lost access key. |
| Console | The live log, and a command line with autocomplete and history. `help` lists the commands. |
| Config | The config file with Check and Save. The old file is kept as `.bak`. |

The public site links to the console when `[admin]` is set. To reach a remote server's console, use an SSH tunnel
(see [LINUX.md](../../packaging/linux/LINUX.md#admin-console)).
