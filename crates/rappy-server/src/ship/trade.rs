//! Item trades between two players in a game (0xD0-0xD4; flow in `rappy_protocol::gc_trade`, behaviour as newserv
//! `on_D0/D2/D4_V3_BB`). Where newserv disconnects a client for an out-of-order command, this cancels the trade.
//!
//! Offered items are checked against the player's tracked inventory (`items`): a mismatch is logged and, with
//! `[items] enforce`, cancels the trade. Meseta may not be more than anyone can carry; what a player hands out in
//! all is followed too (`items`).

use super::{Place, Room, Ship};
use rappy_protocol::gc_trade::{self, Item, Offer};

/// One side of a trade, from its 0xD0 until the trade completes or is cancelled.
pub(super) struct Pending {
    partner: u8,
    items: Vec<Item>,
    confirmed: bool,
}

impl Ship {
    /// 0xD0: this player's item list.
    pub fn trade_offer(&mut self, (room, me): Place, offer: Offer) {
        let Room::Game(gid) = room else { return };
        let Some(g) = self.games.get_mut(&gid) else {
            return;
        };
        let Some(mine) = g.slots.slots[usize::from(me)]
            .as_ref()
            .map(|m| m.out.clone())
        else {
            return;
        };
        let partner = u8::try_from(offer.target).ok().filter(|&t| t != me);
        let target = partner.and_then(|t| g.slots.slots.get(usize::from(t))?.as_ref());
        let (Some(partner), Some(target)) = (partner, target) else {
            g.trades[usize::from(me)] = None;
            mine.send(gc_trade::done(false));
            return;
        };
        if let Some(bad) = offer.items.iter().find(|i| !g.items.owns(me, i)) {
            let guild_card = g.slots.guild_card(me);
            tracing::warn!(
                guild_card,
                item = %bad.iter().map(|b| format!("{b:02X}")).collect::<String>(),
                enforced = self.item_enforce,
                "trade offers an item the player does not have"
            );
            let reason = format!(
                "trade offers {} the player does not have",
                self.item_names.name(bad).unwrap_or("an item")
            );
            super::record_item_warning(
                &mut self.online,
                &mut self.item_log,
                guild_card,
                &g.settings.name,
                reason,
                self.item_enforce,
            );
            if self.item_enforce {
                g.trades[usize::from(me)] = None;
                mine.send(gc_trade::done(false));
                return;
            }
        }
        target.out.send(gc_trade::advance());
        g.trades[usize::from(me)] = Some(Pending {
            partner,
            items: offer.items,
            confirmed: false,
        });
        // The second list of the pair: both clients go on to remove their items and save.
        if g.trades[usize::from(partner)]
            .as_ref()
            .is_some_and(|t| t.partner == me)
        {
            mine.send(gc_trade::advance());
        }
    }

    /// 0xD2: this player has removed its items and saved. Once both have, each gets the other's items.
    /// Returns true when the trade completed.
    pub fn trade_ready(&mut self, (room, me): Place) -> bool {
        let Room::Game(gid) = room else { return false };
        let Some(g) = self.games.get_mut(&gid) else {
            return false;
        };
        let Some(partner) = g.trades[usize::from(me)].as_ref().map(|t| t.partner) else {
            return false;
        };
        let out = |id: u8| Some(g.slots.slots[usize::from(id)].as_ref()?.out.clone());
        let (Some(mine), theirs) = (out(me), out(partner)) else {
            return false;
        };
        let symmetric = g.trades[usize::from(partner)]
            .as_ref()
            .is_some_and(|t| t.partner == me);
        let Some(theirs) = theirs.filter(|_| symmetric) else {
            g.trades[usize::from(me)] = None;
            mine.send(gc_trade::done(false));
            return false;
        };
        g.trades[usize::from(me)]
            .as_mut()
            .expect("checked")
            .confirmed = true;
        if !g.trades[usize::from(partner)]
            .as_ref()
            .expect("checked")
            .confirmed
        {
            return false;
        }
        let a = g.trades[usize::from(me)].take().expect("checked");
        let b = g.trades[usize::from(partner)].take().expect("checked");
        for (from, items) in [(me, &a.items), (partner, &b.items)] {
            g.items
                .hand_out(from, items.iter().map(crate::items::meseta).sum());
            if let Some(notice) = g.items.take_notice() {
                let guild_card = g.slots.guild_card(from);
                super::record_item_warning(
                    &mut self.online,
                    &mut self.item_log,
                    guild_card,
                    &g.settings.name,
                    notice,
                    false,
                );
            }
        }
        mine.send(gc_trade::execute(me, &b.items));
        mine.send(gc_trade::done(true));
        theirs.send(gc_trade::execute(partner, &a.items));
        theirs.send(gc_trade::done(true));
        true
    }

    /// 0xD4 from a client: cancel its trade and its partner's. Ignored with none pending (a client whose partner left
    /// may send it repeatedly, newserv notes).
    pub fn trade_cancel(&mut self, (room, me): Place) {
        let Room::Game(gid) = room else { return };
        let Some(g) = self.games.get_mut(&gid) else {
            return;
        };
        let Some(mine) = g.trades[usize::from(me)].take() else {
            return;
        };
        for (id, m) in g.slots.members() {
            let partners_side = id == mine.partner
                && g.trades[usize::from(id)]
                    .as_ref()
                    .is_some_and(|t| t.partner == me);
            if id == me || partners_side {
                m.out.send(gc_trade::done(false));
            }
        }
        if g.trades[usize::from(mine.partner)]
            .as_ref()
            .is_some_and(|t| t.partner == me)
        {
            g.trades[usize::from(mine.partner)] = None;
        }
    }
}
