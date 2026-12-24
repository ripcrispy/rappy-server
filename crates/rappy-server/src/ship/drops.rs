//! Watching game commands for item and map changes, and making drops: the checks of `items` and `map_state`, the
//! server's own drops (`loot`, `[drops] server`), and the final bosses' items, which no client asks for.

use super::{Game, Place, Room, Ship, record_item_warning};
use crate::challenge::Run;
use crate::characters;
use crate::items::{Problem, race, subcommands, suspicious};
use crate::loot::Setup;
use crate::map::{Params, RawMap};
use crate::map_state::{DropRequest, MapState};
use crate::quests::Mode;
use rappy_protocol::{gc_char, gc_lobby, gc_subcmd, header};
use std::time::Instant;

fn map_state(raw: &RawMap, g: &Game) -> Option<MapState> {
    let params = Params {
        episode: g.settings.episode,
        difficulty: g.settings.difficulty,
        event: g.event,
        seed: g.settings.random_seed,
    };
    raw.layout(params)
        .inspect_err(
            |why| tracing::warn!(%why, "map not usable; drops are not checked in this game"),
        )
        .ok()
        .map(|l| MapState::new(l, g.settings.difficulty))
}

impl Ship {
    /// The map of a new game, from the imported files.
    pub(super) fn free_play_map(&self, g: &Game) -> Option<MapState> {
        let s = &g.settings;
        let raw = self
            .maps
            .as_ref()?
            .free_play(s.episode, s.difficulty, s.mode, &s.variations)
            .inspect_err(|why| tracing::warn!(%why, "no map; drops are not checked in this game"))
            .ok()?;
        map_state(&raw, g)
    }

    /// The quest starts for everyone: its map replaces the free-play one and the floors are empty (newserv
    /// `on_quest_loaded`).
    pub(super) fn quest_map_started(&mut self, gid: u32) {
        let Some(g) = self.games.get_mut(&gid) else {
            return;
        };
        let Some(q) = g.quest.quest.clone() else {
            return;
        };
        g.map = q.map.as_ref().and_then(|raw| map_state(raw, g));
        g.items.quest_started(q.mode != Mode::Normal);
        g.stage_started = q.stage.map(|_| Instant::now());
    }

    /// Challenge stages finished since the last call; the caller saves them (the ship has no database).
    pub fn take_finished_stages(&mut self) -> Vec<Run> {
        std::mem::take(&mut self.finished_stages)
    }

    /// The server makes this game's drops. Battle rules that limit drops are not known here, so battles do not.
    pub(super) fn makes_drops(&self, g: &Game) -> bool {
        self.drops.server
            && self.drop_tables.is_some()
            && g.map.is_some()
            && g.settings.mode != Mode::Battle
    }

    /// Follow a game command's changes to the map and items. Returns whether to relay it: a command that does not
    /// add up is logged (suspicious ones as warnings, counted for the console) and, with `[items] enforce`,
    /// dropped. When the server makes the drops, requests for them end here.
    ///
    /// shortcut: a payload is relayed whole or not at all; clients send drop requests alone. Relay per subcommand if
    /// one ever batches them.
    pub fn observe(
        &mut self,
        (room, id): Place,
        guild_card: u32,
        payload: &[u8],
        private: bool,
    ) -> bool {
        let Room::Game(gid) = room else { return true };
        let Some(mut g) = self.games.remove(&gid) else {
            return true;
        };
        // An NPC may not take a player's slot (newserv `on_npc_control`).
        if subcommands(payload)
            .filter_map(gc_subcmd::created_npc_slot)
            .any(|slot| g.slots.members().any(|(i, _)| i == slot))
        {
            tracing::debug!(guild_card, "game command dropped: NPC in a player's slot");
            self.games.insert(gid, g);
            return false;
        }
        let server_drops = self.makes_drops(&g);
        let mut relay = true;
        for sub in subcommands(payload) {
            let (request, problem) =
                follow(&mut g, id, sub, private, server_drops, self.item_enforce);
            relay &= !(server_drops && matches!(sub[0], 0x5F | 0x60 | 0xA2));
            super::note_moves(&mut self.item_moves, &self.online, &mut g, None);
            if let Some(problem) = problem {
                relay &= !self.item_enforce;
                self.report(&g, guild_card, problem, self.item_enforce);
                if self.item_enforce {
                    break;
                }
            }
            if let Some(notice) = g.items.take_notice() {
                self.report(&g, guild_card, suspicious(notice), false);
            }
            if server_drops && let Some(request) = request {
                self.drop_item(&mut g, &request);
            }
            if !private {
                super::open_teams::help_with_doors(&mut g, sub);
                self.finished_stages.extend(finished_stage(&mut g, sub));
            }
            if let Some(boss) = self.final_boss(&mut g, guild_card, sub) {
                if server_drops {
                    self.drop_item(&mut g, &boss);
                } else if let Some(Some(leader)) = g.slots.slots.get(usize::from(g.slots.leader)) {
                    let ask = header::packet(0x62, g.slots.leader, &boss.encode());
                    leader.out.send(ask);
                }
            }
        }
        self.games.insert(gid, g);
        relay
    }

    fn report(&mut self, g: &Game, guild_card: u32, problem: Problem, blocked: bool) {
        if problem.race {
            tracing::debug!(guild_card, reason = %problem.reason, "item command did not apply");
            return;
        }
        tracing::warn!(guild_card, reason = %problem.reason, blocked, "item check failed");
        if let Some((_, m)) = g.slots.members().find(|(_, m)| m.guild_card == guild_card) {
            self.item_moves.push(crate::item_moves::Row {
                at: crate::clock::now(),
                guild_card,
                player: characters::display_name(gc_lobby::char_name(&m.char_data)),
                team: characters::display_name(&g.settings.name),
                place: String::new(),
                what: if blocked { "Blocked" } else { "Suspicious" }.into(),
                item: None,
                note: problem.reason.clone(),
            });
        }
        record_item_warning(
            &mut self.online,
            &mut self.item_log,
            guild_card,
            &g.settings.name,
            problem.reason,
            blocked,
        );
    }

    /// A player set the quest flag that marks a final boss as beaten.
    fn final_boss(&self, g: &mut Game, guild_card: u32, sub: &[u8]) -> Option<DropRequest> {
        let &[0x75, _, _, _, lo, hi, 0, 0, ..] = sub else {
            return None;
        };
        let floor = u8::try_from(self.online.get(&guild_card)?.floor?).ok()?;
        let normal = g.settings.difficulty == 0;
        let flag = u16::from_le_bytes([lo, hi]);
        g.map.as_mut()?.final_boss_drop(floor, flag, normal)
    }

    /// Roll a drop and show it to everyone in the game.
    fn drop_item(&mut self, g: &mut Game, request: &DropRequest) {
        let Some(tables) = &self.drop_tables else {
            return;
        };
        let setup = Setup {
            mode: g.settings.mode,
            difficulty: g.settings.difficulty,
            section_id: g.section_id,
            drop_rate: self.drops.drop_rate,
            rare_rate: self.drops.rare_rate,
        };
        let Some((item, rare)) = tables.roll(&mut self.dice, &setup, request.source) else {
            return;
        };
        let floor = u32::from(request.floor);
        let item = g.items.server_drop(floor, request.x, request.z, item);
        if rare {
            let name = self.item_names.name(&item).unwrap_or("?");
            tracing::info!(item = name, source = ?request.source, "rare drop");
        }
        let packet = header::packet(0x60, 0, &request.answer(&item));
        for (_, m) in g.slots.members() {
            m.out.send(packet.clone());
        }
    }
}

/// 6x95, the time of a Challenge stage. Every client reports it, so only the first one after a start counts.
fn finished_stage(g: &mut Game, sub: &[u8]) -> Option<Run> {
    let &[0x95, _, _, _, _, _, _, _, a, b, c, d, ..] = sub else {
        return None;
    };
    let seconds = gc_char::challenge_time(u32::from_le_bytes([a, b, c, d]))?;
    let stage = g.quest.quest.as_ref()?.stage?;
    let started = g.stage_started.take()?;
    let players = g.slots.members().map(|(_, m)| {
        let name = characters::display_name(gc_lobby::char_name(&m.char_data));
        (m.guild_card, name)
    });
    Some(Run {
        stage,
        seconds,
        server_seconds: started.elapsed().as_secs() as u32,
        players: players.collect(),
    })
}

/// Apply one subcommand to the game's map and items: the drop it asks for, and what is wrong with it.
fn follow(
    g: &mut Game,
    id: u8,
    sub: &[u8],
    private: bool,
    server_drops: bool,
    enforce: bool,
) -> (Option<DropRequest>, Option<Problem>) {
    let leader = g.slots.leader == id;
    match *sub {
        [
            0x75,
            _,
            _,
            _,
            lo,
            hi,
            action @ (0 | 1),
            0,
            difficulty @ 0..=3,
            0,
            ..,
        ] => {
            let flag = u16::from_le_bytes([lo, hi]);
            if flag < 0x400 {
                g.quest_flags.insert((difficulty, flag), action == 0);
            }
        }
        [0x70, ..] if sub.len() == rappy_protocol::gc_sync::PLAYER_LEN => {
            g.player_syncs[usize::from(id)] = Some(sub.to_vec());
        }
        // The leader chose to try a Challenge stage again.
        [0x97, _, _, _, _, _, _, _, 1, 0, 0, 0, ..]
            if leader && g.settings.mode == Mode::Challenge && g.quest.quest.is_some() =>
        {
            g.items.quest_started(true);
            g.stage_started = Some(Instant::now());
            if let Some(m) = &mut g.map {
                m.reset();
            }
        }
        _ => {}
    }
    if server_drops && sub[0] == 0x5F {
        return (
            None,
            Some(suspicious(
                "a drop from a game although the server makes them",
            )),
        );
    }
    let mut request = None;
    let mut problem = None;
    match g.map.as_mut().map(|m| m.apply(sub, private)) {
        Some(Ok(asked)) => {
            request = asked;
            // The map's own kind counts, so with server drops there is nothing to gain and nothing to block.
            if let Some(why) = request.as_ref().and_then(|r| r.mismatch.clone()) {
                problem = Some(if server_drops {
                    race(why)
                } else {
                    suspicious(why)
                });
            }
        }
        Some(Err(p)) => problem = Some(p),
        None => {}
    }
    if enforce && problem.is_some() {
        return (request, problem);
    }
    // Logged only, the item exists for the clients, so it is followed even if the map disagrees.
    let items = g.items.apply_one(id, leader, sub);
    (request, problem.or(items.err()))
}
