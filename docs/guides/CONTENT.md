# Quests, events and game data

Quests and game data are operator-supplied. Keep them in `content/` (gitignored), and never commit them.

## Quests

Import a newserv-style quest folder (its `system/quests`). The GameCube English quests are copied and
`content/quests/quests.toml` is written for them:

```sh
rappy-server quest import path/to/newserv/system/quests     # --replace overwrites quests.toml
```

Or list your own quest files in `content/quests/quests.toml`:

```toml
[[quest]]
number = 58                 # sent as quest58.bin / quest58.dat
episode = 1                 # 1 or 2
mode = "normal"             # normal, battle, challenge or download
# stage = 53                # challenge only: Ep I 51-59, Ep II 61-65
category = "Retrieval"      # up to 31 characters
name = "My quest"           # up to 31 characters
summary = "One line"        # up to 111 characters
description = "Shown when the cursor is on it"   # up to 285 characters
bin = "my-quest.bin"        # inside content/quests/
dat = "my-quest.dat"
# available_if = "V_NumPlayers == 1"   # hidden unless true for every player (newserv syntax)
# joinable = true                      # players may join a team while it plays this quest
# enabled_if = "CC_Ep1_1"              # listed, but startable only when true for every player
# [quest.languages]                    # scripts for other languages (j, e, g, f, s)
# j = "my-quest-j.bin"
```

- `check-config` reports how many quests loaded.
- `quest import` marks the joinable quests. If your `quests.toml` is older than that feature, import again with
  `--replace`.

## Map and item data

Item names, map tracking and server-made drops use newserv's GameCube data:

```sh
rappy-server data import path/to/newserv/system
rappy-server data check
```

## Item tracking

The server follows every team's items, Meseta, enemies and boxes.

- What doesn't add up is logged and shown in the [admin console](WEB.md#admin-console).
- `[items] enforce = true` blocks it too. It starts in watch mode.
- Without the imported map data, only items and Meseta are followed.
- Meseta is an estimate: the game doesn't report bank withdrawals and shop sales.

## Keep items after a crash

During online play the game saves only equipped items, so a crash or closing the game early loses the rest. The server
can prevent that:

```toml
[items]
keep_unequipped = true
```

- It works with the US Plus disc. Other games are left as they are and log in normally.
- The server changes the running game at each login. Nothing on the disc changes, and closing the game undoes it.
- Items picked up since the game's last save can still be lost, so **Quit Game** stays the safest way to leave.
- **It allows copying items**: a player can drop or trade an item, close the game early and still have it. Use it with
  players you trust.
- A game that doesn't answer logs in normally after 10 seconds. One that crashes on it logs in normally the next time.
- The log says for each login whether the items are protected.

## Drops

Normally the team leader's game decides what drops. The server can do it instead:

```toml
[drops]
server = true
drop_rate = 1.0             # times the usual chance that something drops
rare_rate = 1.0             # times the usual chance of each rare
```

- Needs the imported data.
- Battle games keep their own drops.
- EXP is still worked out by the GameCube itself.

## Lobby events

```toml
[events]
default = "none"
# override = "hallo"        # one event everywhere, whatever the date

[[events.schedule]]
event = "xmas"
from = "12-01"              # month-day, UTC
to = "12-26"
```

The example config lists every event name. Moderators can also use `$event` and `$allevent` in game.

## Chat and menus

| Setting | Does |
|---|---|
| `[chat] filtered_words` | Shown as `*` in chat, mail and team names |
| `[[information]]` | Entries in the Information menu (title, summary, text) |
