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
| Online | News, drop rates and the next event. Players, teams, running quests, lobbies and the lobby event. Names only: no addresses or guild cards. Refreshes every 30 seconds. |
| Players | Who is online and the quest they are on, then other characters by level. A page for each: stats (point at one to see what it does), equipped items and mag as last saved, time played here, Challenge times |
| Hunter's Guide | Two pages. Quests: every quest, with a link to its guide and a mark on those you can join midway. Items: every item by type, with a link to its guide |
| Challenge | The fastest teams for each stage |
| How to connect | Dolphin steps and an Action Replay code for this server, with a Copy button |
| Register | Makes an account with a serial number and access key, shown once |

Guides are articles on the [Ephinea PSO Wiki](https://wiki.pioneer2.net/) and the
[Phantasy Star Wiki](https://phantasystar.fandom.com/), credited at the bottom of every page:
- They describe other versions of the game, so drops and rewards can differ from this server's.
- A few quests and items have no article, so their names have no link.
- After adding quests, developers can update the links with `python tools/wiki_links.py <content dir>` and a rebuild.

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
| Dashboard | Uptime, counts, problems, recent warnings, backups, and the news on the public site |
| Players & teams | Who is online: character, lobby or team, map, quest. Buttons to message, unstick, kick, mute and ban. |
| Items | A player's stats, equipped mag, tracked inventory and Meseta (players in teams), and suspicious item activity |
| Accounts | Search by account, character, serial or guild card. Suspend, ban, mute, make moderator, or replace a lost access key. |
| Moderation | Banned, muted and suspended accounts and banned addresses, each with a button to lift it, and the audit log |
| Console | The live log (filter, pause, download), and a command line with autocomplete and history. `help` lists the commands. |
| Config | The config file with Check and Save. The old file is kept as `.bak`. |

The public site links to the console when `[admin]` is set. To reach a remote server's console, use an SSH tunnel
(see [LINUX.md](../../packaging/linux/LINUX.md#admin-console)).
