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

const HELP: &str = "\tC6$li\tC7  this lobby or game\n\tC6$si\tC7  server status\n\
                    \tC6$password [text]\tC7  lock or unlock\n  your game (leader)\n\tC6$solo\tC7  one-person game (leader,\n  alone; again to open)\n\tC6$arrow <colour>\tC7  lobby arrow\n\tC6$$\tC7  say something starting with $\n\
                    Moderators: $kick, $mute,\n  $unmute, $ban, $unban, $ann,\n  $event, $allevent, $gm";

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
                if g.solo {
                    lines.push("One-person game".into());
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

    /// newserv `$password`: the leader sets (or with no text, clears) the game password. Other members are told the
    /// game was locked, not the password, so the command cannot carry text past a mute.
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
        assert_eq!(named.clone().count(), 15);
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
    fn uptime_format() {
        assert_eq!(uptime(59), "0h 00m");
        assert_eq!(uptime(3 * 3600 + 7 * 60), "3h 07m");
        assert_eq!(uptime(2 * 86_400 + 3600), "2d 1h 00m");
    }
}
