//! Lobby holiday events by date (`[events]` in the config). newserv sets events per lobby by hand (`LobbyEvents`,
//! `$event`); the date schedule is ours. Dates are UTC month-day; a range may wrap over the new year.

use crate::config::EventsConfig;
use crate::ship::ShipHandle;
use rappy_protocol::gc_lobby;
use std::time::Duration;

/// (month, day).
type MonthDay = (u8, u8);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    default: u8,
    /// (event, first day, last day); the first range containing today wins.
    periods: Vec<(u8, MonthDay, MonthDay)>,
    /// `override`: wins over the date.
    forced: Option<u8>,
}

impl Schedule {
    pub fn from_config(c: &EventsConfig) -> Result<Self, String> {
        let event = |name: &str| {
            gc_lobby::event_for_name(name).ok_or_else(|| {
                format!(
                    "events: unknown event {name:?} (one of {})",
                    gc_lobby::EVENT_NAMES.join(", ")
                )
            })
        };
        let mut periods = Vec::new();
        for p in &c.schedule {
            periods.push((event(&p.event)?, month_day(&p.from)?, month_day(&p.to)?));
        }
        Ok(Self {
            default: event(&c.default)?,
            periods,
            forced: c.forced.as_deref().map(event).transpose()?,
        })
    }

    /// The event for a date.
    pub fn event_on(&self, month: u8, day: u8) -> u8 {
        if let Some(event) = self.forced {
            return event;
        }
        let today = (month, day);
        self.periods
            .iter()
            .find(|(_, from, to)| {
                if from <= to {
                    (from..=to).contains(&&today)
                } else {
                    today >= *from || today <= *to
                }
            })
            .map_or(self.default, |&(event, _, _)| event)
    }
}

impl Schedule {
    /// The next event after this date that differs from today's, and its first day; None if nothing changes (or an
    /// override holds). "No event" is not announced.
    pub fn next(&self, month: u8, day: u8) -> Option<(u8, MonthDay)> {
        let today = self.event_on(month, day);
        let mut at = (month, day);
        (0..366)
            .map(|_| {
                at = match at {
                    (12, 31) => (1, 1),
                    (m, d) if d >= DAYS[usize::from(m - 1)] => (m + 1, 1),
                    (m, d) => (m, d + 1),
                };
                (self.event_on(at.0, at.1), at)
            })
            .find(|&(event, _)| {
                event != today && gc_lobby::EVENT_NAMES[usize::from(event)] != "none"
            })
    }
}

/// Days in each month; 29 February exists in some years.
const DAYS: [u8; 12] = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

/// "MM-DD" with a day that exists in some year (29 February allowed).
fn month_day(text: &str) -> Result<MonthDay, String> {
    let bad = || format!("events: {text:?} is not a month-day like \"12-24\"");
    let (m, d) = text.split_once('-').ok_or_else(bad)?;
    let (m, d): (u8, u8) = (m.parse().map_err(|_| bad())?, d.parse().map_err(|_| bad())?);
    if !(1..=12).contains(&m) || d == 0 || d > DAYS[usize::from(m - 1)] {
        return Err(bad());
    }
    Ok((m, d))
}

/// Apply the ship's schedule now and whenever the scheduled event changes (by date or by a reloaded config). A lobby
/// changed with `$event` keeps its event until then. Without a schedule, nothing changes.
pub async fn run(ship: ShipHandle, period: Duration) {
    let mut ticks = tokio::time::interval(period);
    let mut applied = None;
    loop {
        ticks.tick().await;
        let (_, month, day, ..) = crate::clock::utc(crate::clock::now());
        let mut ship = ship.lock().unwrap_or_else(|e| e.into_inner());
        let Some(event) = ship
            .event_schedule
            .as_ref()
            .map(|s| s.event_on(month as u8, day as u8))
        else {
            continue;
        };
        if applied != Some(event) {
            ship.set_all_lobby_events(event);
            tracing::info!(
                event = gc_lobby::EVENT_NAMES[usize::from(event)],
                "lobby event set by the schedule"
            );
            applied = Some(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EventPeriod;

    fn schedule(default: &str, periods: &[(&str, &str, &str)]) -> Result<Schedule, String> {
        forced(default, periods, None)
    }

    fn forced(
        default: &str,
        periods: &[(&str, &str, &str)],
        forced: Option<&str>,
    ) -> Result<Schedule, String> {
        Schedule::from_config(&EventsConfig {
            forced: forced.map(Into::into),
            default: default.into(),
            schedule: periods
                .iter()
                .map(|&(event, from, to)| EventPeriod {
                    event: event.into(),
                    from: from.into(),
                    to: to.into(),
                })
                .collect(),
        })
    }

    #[test]
    fn dates_pick_the_first_matching_period() {
        let s = schedule(
            "none",
            &[
                ("xmas", "12-01", "12-26"),
                ("newyear", "12-27", "01-07"),
                ("val", "02-14", "02-14"),
            ],
        )
        .unwrap();
        assert_eq!(s.event_on(12, 1), 1);
        assert_eq!(s.event_on(12, 26), 1);
        assert_eq!(s.event_on(12, 31), 7, "wraps over the new year");
        assert_eq!(s.event_on(1, 7), 7);
        assert_eq!(s.event_on(1, 8), 0, "default");
        assert_eq!(s.event_on(2, 14), 3);
        assert_eq!(s.next(12, 24), Some((7, (12, 27))));
        assert_eq!(s.next(12, 31), Some((3, (2, 14))), "after the no-event gap");
        assert_eq!(s.next(2, 14), Some((1, (12, 1))));
        assert_eq!(schedule("summer", &[]).unwrap().event_on(6, 1), 8);
    }

    #[test]
    fn an_override_wins_over_the_dates() {
        let s = forced("none", &[("xmas", "12-01", "12-26")], Some("hallo")).unwrap();
        assert_eq!((s.event_on(12, 24), s.event_on(6, 1)), (5, 5));
        assert_eq!(s.next(6, 1), None);
        assert!(forced("none", &[], Some("party")).is_err());
    }

    #[test]
    fn bad_names_and_dates_are_refused() {
        assert!(schedule("party", &[]).is_err());
        for (from, to) in [
            ("13-01", "12-31"),
            ("02-30", "03-01"),
            ("1201", "12-31"),
            ("12-00", "12-31"),
        ] {
            assert!(
                schedule("none", &[("xmas", from, to)]).is_err(),
                "{from} {to}"
            );
        }
        assert!(
            schedule("none", &[("xmas", "02-29", "03-01")]).is_ok(),
            "leap day exists"
        );
    }
}
