//! Chat commands (newserv style): a chat line whose text starts with `$` (after the language marker) runs a command
//! instead of reaching the room; `$$` sends a line that starts with `$`. Replies go to the speaker only, as 0xB0.
//! Names follow newserv (`ChatCommands.cc`: `$li`, `$si`, `$password`); `$help` is ours.

use super::{Place, Room, Ship};
use rappy_protocol::gc_game;
use rappy_protocol::gc_lobby;
use std::borrow::Cow;

/// What a chat line is.
#[derive(Debug, PartialEq, Eq)]
pub enum Line<'a> {
    /// Text for the room (with `$$` turned into `$`).
    Chat(Cow<'a, [u8]>),
    Command {
        name: &'a [u8],
        args: &'a [u8],
    },
}

pub fn classify(text: &[u8]) -> Line<'_> {
    let marker = if text.len() >= 2 && text[0] == b'\t' && matches!(text[1], b'E' | b'J') {
        2
    } else {
        0
    };
    let body = &text[marker..];
    if body.starts_with(b"$$") {
        let mut t = text[..marker].to_vec();
        t.extend_from_slice(&body[1..]);
        return Line::Chat(Cow::Owned(t));
    }
    let Some(cmd) = body.strip_prefix(b"$") else {
        return Line::Chat(Cow::Borrowed(text));
    };
    let (name, args) = match cmd.iter().position(|&b| b == b' ') {
        Some(i) => (&cmd[..i], cmd[i + 1..].trim_ascii()),
        None => (cmd, &[][..]),
    };
    Line::Command { name, args }
}

/// Lobby arrow colours by number (newserv `S_ArrowUpdateEntry_88` / `$arrow`; 9-11 are all white).
const ARROW_COLORS: [&str; 13] = [
    "none", "red", "blue", "green", "yellow", "purple", "cyan", "orange", "pink", "white",
    "white2", "white3", "black",
];
/// Game passwords travel in a 16-byte field of 0x10 (menu select).
const PASSWORD_MAX: usize = 16;

pub const MAX_LEVEL: u32 = 200;

/// "20-80", "20 or higher", "80 or lower".
pub fn level_range(min: u32, max: u32) -> String {
    match (min, max) {
        (min, MAX_LEVEL) => format!("{min} or higher"),
        (1, max) => format!("{max} or lower"),
        (min, max) => format!("{min}-{max}"),
    }
}

/// At most 0x1FF bytes with the language marker (`gc_game::text_message`), so short.
const HELP: &str = "$li  this lobby or team\n$si  server status\n$ping  connection delay\n$exit  leave quest or lobby\n\
                    $matcount  materials used\n$arrow <colour>  lobby arrow\n$$  say something with $\n\
                    \tC6Team leader:\tC7\n$password [text]  lock, unlock\n$solo  one-person team\n\
                    $minlevel, $maxlevel <n>\n  who may join\n$persist  close when empty, or not\n\
                    $swa  one switch opens doors\n  for several players\n\
                    \tC6Moderators:\tC7\n$kick, $mute, $unmute, $ban,\n$unban, $ann, $event,\n$allevent, $gm";

impl Ship {
    /// Run a command for the player at `place`; returns the 0xB0 reply for the speaker.
    pub fn run_command(&mut self, place: Place, name: &[u8], args: &[u8]) -> Vec<u8> {
        let text = match name {
            b"help" => HELP.to_string(),
            b"li" => self.room_info(place),
            b"si" => format!(
                "Uptime: \tC6{}\tC7\nPlayers: \tC6{}\tC7\nGames: \tC6{}\tC7",
                uptime(self.started.elapsed().as_secs()),
                self.online.len(),
                self.games.len()
            ),
            b"password" => self.set_password(place, args).to_string(),
            b"solo" => self.toggle_solo(place).to_string(),
            b"persist" => self.toggle_stay_open(place).to_string(),
            b"swa" => self.toggle_door_help(place).to_string(),
            b"exit" => match self.exit_quest(place) {
                Ok(packet) => return packet,
                Err(why) => why.into(),
            },
            b"matcount" => self.material_count(place),
            b"minlevel" => self.set_level(place, args, true),
            b"maxlevel" => self.set_level(place, args, false),
            b"arrow" => self.arrow_command(place, args),
            _ => "\tC4Unknown command.\tC7\nTry $help".to_string(),
        };
        gc_game::text_message(format!("\tE{text}").as_bytes())
    }

    /// newserv `$li`: lobby number or game name and section ID, then the slots (self green, leader red, both
    /// yellow, empty dark).
    fn room_info(&self, (room, me): Place) -> String {
        let Some(slots) = self.slots(room) else {
            return "\tC4No lobby info".into();
        };
        let mut lines = vec![];
        match room {
            Room::Lobby(i) => lines.push(format!("Lobby \tC6{:02}\tC7", i + 1)),
            Room::Game(id) => {
                let Some(g) = self.games.get(&id) else {
                    return "\tC4No lobby info".into();
                };
                let name = &g.settings.name;
                let name = name
                    .strip_prefix(b"\tE")
                    .or(name.strip_prefix(b"\tJ"))
                    .unwrap_or(name);
                lines.push(format!("Game: \tC6{}\tC7", String::from_utf8_lossy(name)));
                let sid = crate::characters::SECTION_IDS
                    .get(usize::from(g.section_id))
                    .unwrap_or(&"?");
                lines.push(format!("Section ID: \tC6{sid}\tC7"));
                match g.settings.mode {
                    crate::quests::Mode::Battle => lines.push("Battle mode".into()),
                    crate::quests::Mode::Challenge => lines.push("Challenge mode".into()),
                    // A game is never in download mode.
                    crate::quests::Mode::Normal | crate::quests::Mode::Download => {}
                }
                if !g.settings.password.is_empty() {
                    lines.push("Locked".into());
                }
                if g.levels != (1, MAX_LEVEL) {
                    let levels = level_range(g.levels.0, g.levels.1);
                    lines.push(format!("Level: \tC6{levels}\tC7"));
                }
                if g.solo {
                    lines.push("One-person game".into());
                }
                if g.kept_by.is_none() {
                    lines.push("Closes when empty".into());
                }
                if g.door_help && g.quest.quest.is_none() {
                    lines.push("One switch opens doors".into());
                }
            }
        }
        let event = match room {
            Room::Lobby(i) => self.lobby_event(i),
            Room::Game(id) => self.games.get(&id).map_or(0, |g| g.event),
        };
        if event != 0 {
            let name = rappy_protocol::gc_lobby::EVENT_NAMES
                .get(usize::from(event))
                .unwrap_or(&"?");
            lines.push(format!("Event: \tC6{name}\tC7"));
        }
        let mut s = String::from("Slots: ");
        for (i, slot) in slots.slots.iter().enumerate() {
            let (is_self, is_leader) = (i == usize::from(me), i == usize::from(slots.leader));
            let color = match (slot.is_some(), is_self, is_leader) {
                (false, _, _) => "\tC0",
                (true, true, true) => "\tC6",
                (true, true, false) => "\tC2",
                (true, false, true) => "\tC4",
                (true, false, false) => "",
            };
            s.push_str(&format!("{color}{i:X}\tC7"));
        }
        lines.push(s);
        lines.join("\n")
    }

    /// newserv `$arrow`: a colour name or number (0 = none).
    fn arrow_command(&mut self, place: Place, args: &[u8]) -> String {
        let Room::Lobby(_) = place.0 else {
            return "\tC4Arrows are only\nshown in lobbies.".into();
        };
        let name = String::from_utf8_lossy(args).to_ascii_lowercase();
        let color = ARROW_COLORS
            .iter()
            .position(|&c| c == name)
            .map(|i| i as u32)
            .or_else(|| name.parse::<u32>().ok().filter(|&n| n <= 0x0C));
        let Some(color) = color else {
            let free = ARROW_COLORS[1..].iter().filter(|&&c| c != "orange");
            let free: Vec<&str> = free.copied().collect();
            return format!("Colours: {}\nor 0-12", free.join(", "));
        };
        let Some(guild_card) = self.slots(place.0).and_then(|s| {
            s.slots
                .get(usize::from(place.1))?
                .as_ref()
                .map(|m| m.guild_card)
        }) else {
            return "\tC4No lobby info".into();
        };
        if self.is_marked(guild_card) {
            return "You have the GM arrow.\nUse $gm hide first.".into();
        }
        if color == gc_lobby::ARROW_ORANGE {
            return "\tC4Orange is for\nmoderators.".into();
        }
        self.set_arrow(place, guild_card, color);
        "Arrow set.".into()
    }

    /// Leave a lobby for the main menu (0xA0/0xA1, `$exit`).
    pub fn exit_to_menu(&mut self, place: Place, out: &super::Outbox) {
        self.leave(place);
        out.send(gc_lobby::remove_player(place.1, 0)); // newserv send_self_leave_notification
        out.send(self.main_menu());
    }

    /// `$exit` in a quest: 0x6x73 makes the player's game leave as if they had quit (newserv `$exit`). With no quest
    /// loaded the game misbehaves on it.
    fn exit_quest(&self, (room, me): Place) -> Result<Vec<u8>, &'static str> {
        let Room::Game(id) = room else {
            return Err("\tC4Only in a quest\nor a lobby.");
        };
        let quest = self.games.get(&id).map(|g| &g.quest);
        let Some(quest) = quest.filter(|q| q.quest.is_some()) else {
            return Err("\tC4Only in a quest.\nHere, use Quit Game\nin the menu.");
        };
        if quest.loading.iter().any(|&l| l) || quest.is_joining(me) {
            return Err("\tC4The quest is still\nloading. Try again\nin a moment.");
        }
        Ok(rappy_protocol::header::packet(0x60, 0, &[0x73, 1, 0, 0]))
    }

    /// newserv `$matcount`. In a team as tracked, in a lobby as last sent by the game.
    fn material_count(&self, (room, me): Place) -> String {
        let tracked = match room {
            Room::Game(id) => self.games.get(&id).and_then(|g| g.items.character(me)),
            Room::Lobby(_) => None,
        };
        let sent = || {
            let m = self.slots(room)?.slots.get(usize::from(me))?.as_ref()?;
            Some(crate::growth::Character::new(&m.char_data))
        };
        let Some(c) = tracked.cloned().or_else(sent) else {
            return "\tC4No character info".into();
        };
        let lines = c
            .materials()
            .map(|(name, n)| format!("{name}: \tC6{n}\tC7"));
        format!("Materials used\n{}", lines.join("\n"))
    }

    /// newserv `$minlevel` / `$maxlevel`: who may join from now on; those already in stay. No number lifts the limit.
    fn set_level(&mut self, (room, me): Place, args: &[u8], lowest: bool) -> String {
        let Room::Game(id) = room else {
            return "\tC4Only in a game.".into();
        };
        let Some(g) = self.games.get_mut(&id) else {
            return "\tC4Only in a game.".into();
        };
        if g.slots.leader != me {
            return "\tC4Only the game leader\ncan do that.".into();
        }
        let level = match std::str::from_utf8(args).map(|a| (a, a.parse::<u32>())) {
            Ok(("", _)) if lowest => 1,
            Ok(("", _)) => MAX_LEVEL,
            Ok((_, Ok(n @ 1..=MAX_LEVEL))) => n,
            _ => return format!("\tC4Give a level from\n1 to {MAX_LEVEL}."),
        };
        let (min, max) = if lowest {
            (level, g.levels.1)
        } else {
            (g.levels.0, level)
        };
        if min > max {
            return "\tC4The lowest level is\nabove the highest.".into();
        }
        g.levels = (min, max);
        let text = if g.levels == (1, MAX_LEVEL) {
            "Any level may join.".to_string()
        } else {
            format!("Level to join:\n\tC6{}\tC7", level_range(min, max))
        };
        let notice = gc_game::text_message(format!("\tE{text}").as_bytes());
        for (i, m) in g.slots.members() {
            if i != me {
                m.out.send(notice.clone());
            }
        }
        text
    }

    /// `$solo` (leader, alone in the game): make it a one-person game nobody can join; again to open it.
    fn toggle_solo(&mut self, (room, me): Place) -> &'static str {
        let Room::Game(id) = room else {
            return "\tC4Only in a game.";
        };
        let Some(g) = self.games.get_mut(&id) else {
            return "\tC4Only in a game.";
        };
        if g.slots.leader != me {
            return "\tC4Only the game leader\ncan do that.";
        }
        if g.solo {
            g.solo = false;
            return "One-person mode off:\nothers may join again.";
        }
        if g.slots.count() > 1 {
            return "\tC4One-person mode needs\nyou to be alone in\nthe game.";
        }
        g.solo = true;
        "One-person mode on:\nnobody else can join.\n$solo again to open it."
    }

    /// newserv `$password`: the leader sets (or with no text, clears) the game password. Other members are told the
    /// game was locked, not the password, so the command cannot carry text past a mute.
    fn set_password(&mut self, (room, me): Place, password: &[u8]) -> &'static str {
        let Room::Game(id) = room else {
            return "\tC4Only in a game.";
        };
        let Some(g) = self.games.get_mut(&id) else {
            return "\tC4Only in a game.";
        };
        if g.slots.leader != me {
            return "\tC4Only the game leader\ncan do that.";
        }
        if password.len() > PASSWORD_MAX {
            return "\tC4Passwords are at most\n16 characters.";
        }
        g.settings.password = password.to_vec();
        let (note, reply) = if password.is_empty() {
            (&b"\tEThe leader unlocked\nthis game."[..], "Game unlocked.")
        } else {
            (
                &b"\tEThe leader locked\nthis game."[..],
                "Game password set.",
            )
        };
        let notice = gc_game::text_message(note);
        for (i, m) in g.slots.members() {
            if i != me {
                m.out.send(notice.clone());
            }
        }
        reply
    }
}

fn uptime(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60);
    if d > 0 {
        format!("{d}d {h}h {m:02}m")
    } else {
        format!("{h}h {m:02}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The console's Help page has every command `$help` names.
    #[test]
    fn the_help_page_lists_every_command() {
        let page = include_str!("../../assets/console.html");
        let is_word = |c: char| c == '$' || c.is_ascii_lowercase();
        let named = HELP
            .split(|c| !is_word(c))
            .filter(|w| w.starts_with('$') && w.len() > 1);
        assert_eq!(named.clone().count(), 22);
        assert!(HELP.len() + 2 <= 0x1FF, "cut off: {}", HELP.len());
        for command in named {
            assert!(page.contains(&format!("<td><code>{command}")), "{command}");
        }
    }

    #[test]
    fn lines_are_classified() {
        let cmd = |name: &'static [u8], args: &'static [u8]| Line::Command { name, args };
        assert_eq!(classify(b"\tE$li"), cmd(b"li", b""));
        assert_eq!(classify(b"$password  secret "), cmd(b"password", b"secret"));
        assert_eq!(
            classify(b"\tEhello"),
            Line::Chat(Cow::Borrowed(&b"\tEhello"[..]))
        );
        assert_eq!(
            classify(b"\tE$$5 off"),
            Line::Chat(Cow::Owned(b"\tE$5 off".to_vec()))
        );
        assert_eq!(classify(b"\tE"), Line::Chat(Cow::Borrowed(&b"\tE"[..])));
        assert_eq!(classify(b"$"), cmd(b"", b""));
    }

    #[test]
    fn level_ranges() {
        assert_eq!(level_range(20, MAX_LEVEL), "20 or higher");
        assert_eq!(level_range(1, 80), "80 or lower");
        assert_eq!(level_range(20, 80), "20-80");
    }

    #[test]
    fn uptime_format() {
        assert_eq!(uptime(59), "0h 00m");
        assert_eq!(uptime(3 * 3600 + 7 * 60), "3h 07m");
        assert_eq!(uptime(2 * 86_400 + 3600), "2d 1h 00m");
    }
}
