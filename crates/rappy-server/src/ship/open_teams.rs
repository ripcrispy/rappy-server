//! Teams that stay open when everyone has left (all, unless `$persist` turns it off; newserv's do not by default) and switches that open doors made for several players
//! (`$swa`), as newserv (`ChatCommands.cc`, `Lobby.cc`, `ServerState.cc`, `on_switch_state_changed` @e37f12ab, MIT, see
//! `LICENSES/newserv-MIT.txt`). Both are the leader's choice, for teams without a quest.
//!
//! A player entering an empty team leads it, so no other client can send it the team's state: the server does, as for
//! a running quest (`join_quest`).

use super::{Game, Place, Room, Ship, ShipHandle};
use rappy_protocol::{gc_game, header};
use std::time::{Duration, Instant};

/// How long an empty team stays (newserv `PersistentGameIdleTimeout` in its example config).
pub(super) const EMPTY_MAX: Duration = Duration::from_secs(30 * 60);

impl Game {
    /// The last member left. False: the team is over.
    pub(super) fn stays_open(&mut self) -> bool {
        if self.kept_by.is_none() || self.quest.quest.is_some() {
            return false;
        }
        self.empty_since = Some(Instant::now());
        // Whoever had the quest menu open is gone.
        self.quest.selecting = false;
        true
    }

    /// Time left for an empty team.
    pub(super) fn closes_in(&self) -> Option<Duration> {
        Some(EMPTY_MAX.saturating_sub(self.empty_since?.elapsed()))
    }

    fn tell_others(&self, me: u8, text: &str) {
        let notice = gc_game::text_message(format!("\tE{text}").as_bytes());
        for (_, m) in self.slots.members().filter(|&(i, _)| i != me) {
            m.out.send(notice.clone());
        }
    }
}

impl Ship {
    fn led_game(&mut self, (room, me): Place) -> Result<&mut Game, &'static str> {
        let Room::Game(gid) = room else {
            return Err("\tC4Only in a game.");
        };
        let g = self.games.get_mut(&gid).ok_or("\tC4Only in a game.")?;
        if g.slots.leader != me {
            return Err("\tC4Only the game leader\ncan do that.");
        }
        if g.quest.quest.is_some() {
            return Err("\tC4Not during a quest.");
        }
        Ok(g)
    }

    /// `$persist`: close the team when everyone has left, or keep it after all.
    pub(super) fn toggle_stay_open(&mut self, place: Place) -> &'static str {
        let g = match self.led_game(place) {
            Ok(g) => g,
            Err(why) => return why,
        };
        let text = if g.kept_by.take().is_some() {
            "This team closes when\neveryone has left."
        } else {
            g.kept_by = Some(g.slots.guild_card(place.1));
            "This team stays open for\n30 minutes after everyone\nhas left. A quest ends that."
        };
        g.tell_others(place.1, text);
        text
    }

    /// `$swa`: one switch opens a door that needs several.
    pub(super) fn toggle_door_help(&mut self, place: Place) -> &'static str {
        let g = match self.led_game(place) {
            Ok(g) => g,
            Err(why) => return why,
        };
        if g.map.is_none() {
            return "\tC4This server has no map\ndata for that.";
        }
        g.door_help = !g.door_help;
        let text = if g.door_help {
            "One switch now opens\ndoors for several players."
        } else {
            "Doors need all their\nswitches again."
        };
        g.tell_others(place.1, text);
        text
    }

    /// Each player keeps one empty team: an older one closes when `gid` empties.
    pub(super) fn close_older_empty_team(&mut self, gid: u32) {
        let by = self.games.get(&gid).and_then(|g| g.kept_by);
        self.games
            .retain(|&id, g| id == gid || g.empty_since.is_none() || g.kept_by != by);
    }

    /// Close an empty team now (the console); returns its name.
    pub fn close_empty_team(&mut self, gid: u32) -> Result<String, String> {
        let name = |g: &Game| crate::characters::display_name(&g.settings.name);
        match self.games.get(&gid) {
            Some(g) if g.slots.count() > 0 => {
                Err(format!("somebody is in {}: it stays open", name(g)))
            }
            Some(g) => {
                let closed = name(g);
                self.games.remove(&gid);
                Ok(closed)
            }
            None => {
                let empty = self.games.iter().filter(|(_, g)| g.empty_since.is_some());
                let list: Vec<_> = empty.map(|(id, g)| format!("{id} ({})", name(g))).collect();
                Err(if list.is_empty() {
                    "no team is empty".into()
                } else {
                    format!("no such team; empty ones: {}", list.join(", "))
                })
            }
        }
    }

    pub(super) fn close_empty_teams(&mut self, max: Duration) {
        self.games
            .retain(|_, g| g.empty_since.is_none_or(|t| t.elapsed() < max));
    }
}

/// A member switched something on: open the doors of several switches it belongs to, for everyone.
pub(super) fn help_with_doors(g: &mut Game, sub: &[u8]) {
    if !g.door_help || g.quest.quest.is_some() {
        return;
    }
    let Some(map) = &mut g.map else { return };
    for (index, flags) in map.open_doors(sub) {
        let mut p = vec![0x0B, 3];
        p.extend_from_slice(&(index | crate::map_state::OBJECT_ID).to_le_bytes());
        p.extend_from_slice(&u32::from(flags).to_le_bytes());
        p.extend_from_slice(&u32::from(index).to_le_bytes());
        let p = header::packet(0x60, 0, &p);
        for (_, m) in g.slots.members() {
            m.out.send(p.clone());
        }
    }
}

/// Close teams that have been empty for too long.
pub async fn run(ship: ShipHandle, period: Duration) {
    let mut ticks = tokio::time::interval(period);
    loop {
        ticks.tick().await;
        ship.lock()
            .unwrap_or_else(|e| e.into_inner())
            .close_empty_teams(EMPTY_MAX);
    }
}
