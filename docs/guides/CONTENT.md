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
# enabled_if = "CC_Ep1_1"              # listed, but startable only when true for every player
# [quest.languages]                    # scripts for other languages (j, e, g, f, s)
# j = "my-quest-j.bin"
```

`check-config` reports how many quests loaded.

## Map and item data

Item names, and later map tracking and server-made drops, use newserv's GameCube data:

```sh
rappy-server data import path/to/newserv/system
rappy-server data check
```

## Item tracking

The server follows every team's floor items and inventories.

- Item commands that don't add up are logged and shown in the [admin console](WEB.md#admin-console).
- `[items] enforce = true` blocks them too. It starts in watch mode.
- EXP, drop and rare rates are worked out by the GameCube itself, so they aren't server settings yet.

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
