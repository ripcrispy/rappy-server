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
| Dashboard | Uptime, counts, problems, recent warnings, backups, the news on the public site, and whether each port can be reached from the internet. That check asks [portchecker.io](https://portchecker.io) when you press the button, and needs a public address (`public_address` under `[gc_login]`, then restart). Closed: check your router and firewall. Private: closed because it is for this computer only. Exposed: for this computer only, but open to the internet. No test: DNS uses UDP, which portchecker.io cannot test |
| Players & teams | Who is online: character, lobby or team, map, quest. Empty teams show the time until they close, and a button to close them now. Buttons to message, unstick, kick, mute and ban. |
| Items | A player's stats, equipped mag, tracked inventory and Meseta (players in teams), suspicious item activity, and the [item history](#item-history) |
| Accounts | Search by account, character, serial or guild card. Suspend, ban, mute, make moderator, or replace a lost access key. |
| Moderation | Banned, muted and suspended accounts and banned addresses, each with a button to lift it, and the audit log |
| MOTD | The message of the day: players see it in the game after login, before the main menu. Start from a template or write your own, up to 480 characters and 10 lines (what fits without scrolling). A preview shows it as in the game. Add colours, live details (players online, event, drop rates) and start and end times. Earlier messages are kept, to put up again. Also here: random tips for when no message is up, and a restart or shutdown countdown that warns everyone online (you restart the server yourself). |
| Console | The live log (filter, pause, download), and a command line with autocomplete and history. `help` lists the commands. |
| Config | The config file with Check and Save. The old file is kept as `.bak`. |
| Help | Every in-game command for players and moderators, with examples |

### Give an item

On the Items page, pick a player in a team and press **Give item**. The item drops at their feet, and the game tells
them what it is.

1. Search for a name, or choose a kind of item. **Rare only** hides the rest.
2. Set what fits the item, then check the line under its name: that is what they get.
3. Press **Give**.

| Item | What you can set |
|---|---|
| Weapon | grind, special, up to three attributes |
| Armor, shield | slots (armor), bonus DFP and EVP |
| Mag | stats (up to level 200 together), synchro, IQ, color |
| Technique disk | level |
| Tool, Meseta | how many, up to one stack |

An orange line warns when the player's class cannot equip the item or their level is too low. You can still give it.

- The list needs the [imported game data](CONTENT.md).
- To replace a lost item exactly as it was, press **Give** next to it in the item history.
- Everyone in the team sees the item, and anyone can pick it up.
- If the player just arrived on a floor, they must take a step first.
- A floor holds 48 items. The server refuses a gift that would not fit, because the game would delete the oldest ones.
- In the Console tab: `give Ash Monomate x5`, `give Ash Supply crate`, or the item's raw data. Names are suggested as
  you type. An item given by name is a plain one: no grind, attributes or slots.
- Each gift is in the item history as **Given by admin**, and in the audit log.

### Item sets

A set gives several items at once. The built-in **Supply crate** has 10 each of the mates, fluids, atomizers, Antidote,
Antiparalysis and Telepipe: enough to heal up before a quest or feed a mag. Ten is the most a player can carry, so
whatever does not fit stays on the floor.

Make your own with `[[items.sets]]` in the [config file](../../config/rappy.example.toml). Your sets replace the built-in
one, so copy the Supply crate there too if you want to keep it. Changes apply without a restart.

### Item history

At the bottom of the Items page: every item picked up, dropped, bought, received, sold, used or fed to a mag in a team,
with the time, place and team. Use it when a player says items are missing. Pick a player to see only theirs, also
when they are offline.

- **Joined team / Left team** show how many items the player had.
- **Sold or banked**: the game reports both the same way. A quest that takes an item on Pioneer 2 looks the same too.
- **Received**: a quest reward, a bank withdrawal, a tekked weapon or a trade.
- **Used up**: gone outside Pioneer 2, such as a Scape Doll.
- **Suspicious / Blocked**: an item command that did not add up.
- Kept for 30 days, up to 200,000 entries.
- Not recorded: offline play, and Challenge and battle quests, which hand out their own equipment.

The public site links to the console when `[admin]` is set. To reach a remote server's console, use an SSH tunnel
(see [LINUX.md](../../packaging/linux/LINUX.md#admin-console)).
