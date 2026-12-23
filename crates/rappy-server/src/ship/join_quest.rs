//! Joining a team that is already playing a quest marked `joinable` (newserv `on_6F`, `on_99`,
//! `on_joinable_quest_loaded`, `on_1D`): the joiner loads the game (0x6F), answers the server's 0xB1 with 0x99, gets
//! the quest files, says 0xAC when they are loaded, and gets 0x1D and 0xAC. Its answer to that 0x1D brings the game's
//! state, which on GameCube no other client sends: items, boxes, enemies, set and switch flags, quest flags, players.

use super::quest_play::{Joining, send_files};
use super::{Place, Room, Ship};
use rappy_protocol::gc_sync::{self, FloorItem};
use rappy_protocol::{gc, gc_quest};

impl Ship {
    /// 0x99 from a member that entered while a quest runs: the quest files.
    pub fn send_joined_quest(&mut self, (room, me): Place) {
        let Room::Game(gid) = room else { return };
        let Some(g) = self.games.get_mut(&gid) else {
            return;
        };
        let i = usize::from(me);
        // Still loading the game: this 0x99 answered another 0xB1.
        if g.quest.joining[i] != Joining::Entering || g.loading[i] {
            return;
        }
        let (Some(q), Some(Some(m))) = (&g.quest.quest, g.slots.slots.get(i)) else {
            return;
        };
        g.quest.joining[i] = Joining::Files;
        let language = self.online.get(&m.guild_card).map_or(1, |o| o.language);
        send_files(q, language, &m.out);
    }

    /// 0xAC from a member; true if it was joining a running quest and has loaded it.
    pub(super) fn joined_quest_loaded(&mut self, gid: u32, me: u8) -> bool {
        let i = usize::from(me);
        let Some(g) = self.games.get_mut(&gid) else {
            return false;
        };
        let Some(Some(m)) = g.slots.slots.get(i) else {
            return false;
        };
        if g.quest.joining[i] != Joining::Files {
            return false;
        }
        g.quest.joining[i] = Joining::Ready;
        m.out.send(gc::header_only(gc::CMD_PING, 0).to_vec());
        m.out.send(gc_quest::quest_barrier());
        true
    }

    /// 0x1D from a member that has loaded a running quest or entered an empty team: everything that happened so far.
    pub fn sync_joiner(&mut self, (room, me): Place) {
        let Room::Game(gid) = room else { return };
        let Some(g) = self.games.get_mut(&gid) else {
            return;
        };
        let i = usize::from(me);
        if g.quest.joining[i] != Joining::Ready {
            return;
        }
        g.quest.joining[i] = Joining::No;
        let g = &self.games[&gid];
        let Some(Some(m)) = g.slots.slots.get(i) else {
            return;
        };
        let items: Vec<FloorItem> = g
            .items
            .on_floors()
            .filter_map(|f| {
                Some(FloorItem {
                    floor: u8::try_from(f.floor).ok()?,
                    x: f.x,
                    z: f.z,
                    item: f.item,
                })
            })
            .collect();
        let mut packets = Vec::new();
        packets.extend(gc_sync::items(me, g.items.next_ids(), &items));
        if let Some(map) = &g.map {
            let (enemies, objects, flags) = map.sync();
            packets.push(Vec::from_iter(gc_sync::objects(me, &objects)));
            packets.push(Vec::from_iter(gc_sync::enemies(me, &enemies)));
            packets.push(Vec::from_iter(gc_sync::set_flags(me, &flags)));
        }
        let changed = g.quest_flags.iter();
        packets.push(gc_sync::quest_flags(
            me,
            changed.map(|(&(d, f), &on)| (d, f, on)),
        ));
        for (id, other) in g.slots.members().filter(|&(id, _)| id != me) {
            let floor = self
                .online
                .get(&other.guild_card)
                .and_then(|o| o.floor)
                .unwrap_or(0);
            // Missing if that player never announced itself; then it appears when it next moves.
            let own = g.player_syncs[usize::from(id)].as_deref();
            let sync = own.and_then(|p| gc_sync::player(me, p, id, other.guild_card, floor));
            packets.push(Vec::from_iter(sync));
        }
        for p in packets.into_iter().flatten() {
            m.out.send(p);
        }
    }
}
