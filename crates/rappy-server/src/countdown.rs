//! A restart or shutdown announced to everyone online, with reminders (admin console, MOTD tab). It only warns: the
//! operator restarts or stops the server. Kept in memory, so it ends with the server.

use crate::gc::AbortOnDrop;
use crate::ship::ShipHandle;
use rappy_protocol::gc_game;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Minutes before the end at which players are reminded.
pub const REMINDERS: [u32; 4] = [30, 10, 5, 1];
pub const MINUTES_MAX: u32 = 24 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    Restart,
    Shutdown,
}

pub struct Countdown {
    pub what: What,
    /// Unix time it ends.
    pub at: i64,
    _task: AbortOnDrop,
}

/// During online play the game saves only equipped items; the rest are saved on Quit Game (pso-decomp
/// `export_state_to_record`), so a player who just closes the game loses them.
const SAVE_YOUR_ITEMS: &str = "Choose Quit Game to save\nyour items.";

fn text(what: What, minutes: u32) -> String {
    let (will, now) = match what {
        What::Restart => ("restart", "restarting"),
        What::Shutdown => ("shut down", "shutting down"),
    };
    match minutes {
        0 => format!("The server is {now} now."),
        1 => format!("The server will {will}\nin 1 minute.\n{SAVE_YOUR_ITEMS}"),
        n => format!("The server will {will}\nin {n} minutes.\n{SAVE_YOUR_ITEMS}"),
    }
}

fn announce(ship: &ShipHandle, text: &str) {
    let notice = gc_game::text_message(format!("\tE\tC6{text}").as_bytes());
    ship.lock()
        .unwrap_or_else(|e| e.into_inner())
        .announce(&notice);
}

/// Minutes left at each announcement: now, the reminders still ahead, and the end.
fn steps(minutes: u32) -> impl Iterator<Item = u32> {
    let ahead = REMINDERS.into_iter().filter(move |&r| r < minutes);
    std::iter::once(minutes).chain(ahead).chain([0])
}

impl Countdown {
    /// Warn players now and until the end. Dropping it stops the reminders.
    pub fn start(ship: ShipHandle, what: What, minutes: u32) -> Self {
        let begin = tokio::time::Instant::now();
        let task = tokio::spawn(async move {
            for left in steps(minutes) {
                let passed = Duration::from_secs(60 * u64::from(minutes - left));
                tokio::time::sleep_until(begin + passed).await;
                announce(&ship, &text(what, left));
            }
        });
        Self {
            what,
            at: crate::clock::now() + 60 * i64::from(minutes),
            _task: AbortOnDrop(task),
        }
    }

    /// Stop it and tell players.
    pub fn cancel(self, ship: &ShipHandle) {
        let what = match self.what {
            What::Restart => "restart",
            What::Shutdown => "shutdown",
        };
        announce(ship, &format!("The {what} is cancelled."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn players_are_reminded_on_the_way() {
        assert_eq!(steps(45).collect::<Vec<_>>(), [45, 30, 10, 5, 1, 0]);
        assert_eq!(steps(10).collect::<Vec<_>>(), [10, 5, 1, 0]);
        assert_eq!(steps(1).collect::<Vec<_>>(), [1, 0]);
        assert!(text(What::Restart, 5).contains("restart\nin 5 minutes"));
        assert!(text(What::Shutdown, 1).ends_with(SAVE_YOUR_ITEMS));
        assert_eq!(text(What::Shutdown, 0), "The server is shutting down now.");
    }
}
