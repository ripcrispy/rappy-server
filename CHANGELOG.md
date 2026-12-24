# Changelog

The release workflow puts a version's section at the top of its release notes. Keep each point on one line.

## 0.3.9

- The enemy, object, item and switch data sent to someone joining a team must fit the game's memory, including the counts inside it. A modified game could use it to crash the joiner.

## 0.3.8

- Challenge mode: a game's request for the other players' records now reaches them. It was dropped before.
- Technique levels in the player data sent to someone joining a team are limited to what the class can learn, as at login.

## 0.3.7

- Player data sent to someone joining a team must be the sender's own and complete. A modified game could use it to crash the joiner or replace another player.
- The class and looks in that data are cleaned the same way as at login.

## 0.3.6

- A modified game can no longer put an NPC in a slot another player is using.

## 0.3.5

- Game commands with a floor, NPC or player number outside the game's tables are dropped. A modified game could use them to crash other players.

## 0.3.4

- The guild card "Meet" button takes players to their friend. It needs a second port: set `[gc_login] ship_bind`, and open it in your firewall. Before, it only led to the main menu.

## 0.3.3

- New chat commands: `$exit` leaves a quest, or a lobby for the main menu. `$matcount` shows the materials you have used. `$ping` shows the delay to the server. `$minlevel` and `$maxlevel` set who can join your team.
- Teams stay open for 30 minutes after everyone has left, with their enemies, doors and floor items; `$persist` turns that off for a team. The admin console counts down the time left and has a button to close an empty team. `$swa` lets one switch open doors made for several players. Neither applies during quests.
- Give a player an item from the admin console: search by name or kind, set grind, special, attributes, slots, mag stats or disk level, and see a warning if they can't equip it.
- Give a set of items at once. The Supply crate (10 of each healing and mag-feeding item) is built in; add your own with `[[items.sets]]`.
- Replace a lost item exactly as it was from the item history.
- Items show their special and bonus DFP and EVP in the console, and mags and technique disks their own names.
- New setting `[items] keep_unequipped`: a crash or closing the game early no longer loses unequipped items and Meseta (US Plus disc, off by default).
- The admin console's Items page has an item history: what each player picked up, dropped, sold, used or fed, and when.
- Players are told to choose Quit Game before closing the game, on the How to connect page, in the countdown and in the tips. Otherwise they lose unequipped items.
- Feeding a mag no longer counts the item twice, which raised a false warning (and was blocked with `[items] enforce`).
- The menus of the website and the admin console stay on screen while you scroll.
- The programs are smaller, packets are sent to players without waiting for earlier ones to be confirmed, and reloading the config no longer holds up the server.

## 0.3.2

- Moderators have an orange arrow and an orange name in lobbies, and nobody else can use orange.
- `$gm` tells everyone online that you are a GM. `$gm hide` and `$gm show` turn the arrow and name off and on.
- The admin console has a Help page with every in-game command.

## 0.3.1

- The Linux package runs on Ubuntu 22.04 and Debian 12 again (0.3.0 needed a newer system).
- The example config explains every setting, with its values, default and examples.
- The Items page of the admin console has a tidier layout.
- Credits for newserv, Sylverant and pso-decomp in the README.

## 0.3.0

**Message of the day** (admin console, MOTD tab)

- Players see your message in the game after they log in, before the main menu.
- Templates for events, maintenance, shutdowns, new features and more, or write your own.
- A live preview, a character counter (480 characters, 10 lines) and colours.
- Live details, filled in at login: players online, lobby event and drop rates.
- Start and end times, and a history to put earlier messages up again.
- Random tips when no message is up (off until you turn them on).
- A restart or shutdown countdown that warns everyone online. You restart the server yourself.

**Dashboard**

- See whether each port can be reached from the internet (asks portchecker.io when you press the button).
- A Copy button next to each backup's file name.

**Backups**

- `backup restore --from` accepts a file name alone and finds it in the backups folder.

**Updating from 0.2.0:** the database is updated at the first start. Make a backup first: 0.2.0 cannot open it afterwards.
