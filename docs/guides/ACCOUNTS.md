# Accounts and moderation

## Accounts and GameCube licences

Players can make their own on the public site's [Register](WEB.md#public-site) tab. Or make one by hand:

```sh
rappy-server account add alice
"123456789012" | rappy-server gc-license add --account alice --serial 0A1B2C3D
rappy-server character list --account alice     # characters saved from play (read-only)
```

- The access key is read from stdin, so it stays out of shell history.
- Only an Argon2id hash of it is stored.
- A player lost their access key? Search for them in the admin console's Accounts tab and press **New access key**.

## Moderation

Actions reach a running server within a few seconds, and every action is audited.

```sh
rappy-server moderation ban --account alice --hours 24 --reason "spam"
rappy-server moderation mute --account alice
rappy-server moderation kick --account alice
rappy-server moderation ip-ban --ip 203.0.113.0/24 --hours 72 --reason "abuse"
rappy-server moderation ip-bans
rappy-server moderation audit
```

The [admin console](WEB.md#admin-console) has the same actions as buttons and commands.

## Roles

```sh
rappy-server moderation set-role --account alice --role moderator
```

Moderators get these in-game chat commands:

| Command | Does |
|---|---|
| `$kick`, `$mute`, `$unmute`, `$ban`, `$unban` | Moderate a player. Without hours, a mute or ban has no end |
| `$ann` | Announce to everyone |
| `$gm` | Tell everyone online that you are a GM |
| `$gm hide`, `$gm show` | Hide or show your GM arrow and name |
| `$event`, `$allevent` | Set this lobby's event, or every lobby's |

In lobbies, moderators have an orange arrow and an orange name. Nobody else can use orange. A change to the arrow shows
at once; the name follows when the moderator next enters a lobby.

The admin console's Help page lists every command, with examples.
