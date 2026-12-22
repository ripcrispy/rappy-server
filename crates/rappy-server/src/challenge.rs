//! Challenge stages finished on this server and their rankings (tables of migration 0010).
//!
//! The time is what the quest script reports with 6x95 when a stage is done. A client could lie about it; the
//! server's own clock is kept next to it so an operator can compare.

use rusqlite::{Connection, params};
use serde::Serialize;

/// A finished stage, as `ship::drops` sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub stage: u8,
    pub seconds: u16,
    pub server_seconds: u32,
    /// (guild card, character name for display).
    pub players: Vec<(u32, String)>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Ranked {
    /// "1c4".
    pub stage: String,
    pub time: String,
    pub server_time: String,
    pub players: Vec<String>,
    pub at: i64,
}

/// "1c4" for stage 54, "2c1" for 61.
pub fn stage_name(stage: u8) -> String {
    match stage {
        51..=59 => format!("1c{}", stage - 50),
        61..=65 => format!("2c{}", stage - 60),
        _ => format!("stage {stage}"),
    }
}

/// `1:02:03`.
pub fn time_text(seconds: u32) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    format!("{h}:{m:02}:{s:02}")
}

pub fn save(conn: &mut Connection, run: &Run) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO challenge_runs (stage, seconds, server_seconds) VALUES (?1, ?2, ?3)",
        params![run.stage, run.seconds, run.server_seconds],
    )?;
    let id = tx.last_insert_rowid();
    for (account, name) in &run.players {
        tx.execute(
            "INSERT INTO challenge_run_players (run_id, account_id, name) VALUES (?1, ?2, ?3)",
            params![id, account, name],
        )?;
    }
    tx.commit()
}

/// The fastest `per_stage` runs of every stage, in stage order. Runs with a suspended or banned player are left out.
pub fn rankings(conn: &Connection, per_stage: u32) -> rusqlite::Result<Vec<Ranked>> {
    let mut runs = conn.prepare(
        "SELECT id, stage, seconds, server_seconds, at FROM (
             SELECT *, row_number() OVER (PARTITION BY stage ORDER BY seconds, id) AS place FROM challenge_runs r
             WHERE NOT EXISTS (
                 SELECT 1 FROM challenge_run_players p JOIN accounts a ON a.id = p.account_id
                 WHERE p.run_id = r.id AND (a.status != 'active' OR coalesce(a.banned_until, 0) > unixepoch())))
         WHERE place <= ?1 ORDER BY stage, place",
    )?;
    let mut names =
        conn.prepare("SELECT name FROM challenge_run_players WHERE run_id = ?1 ORDER BY rowid")?;
    let rows = runs.query_map([per_stage], |r| {
        let players = names
            .query_map([r.get::<_, i64>(0)?], |n| n.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(Ranked {
            stage: stage_name(r.get(1)?),
            time: time_text(r.get(2)?),
            server_time: time_text(r.get(3)?),
            players,
            at: r.get(4)?,
        })
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fastest_runs_per_stage_without_banned_players() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = crate::db::open(&dir.path().join("t.sqlite3")).unwrap();
        let ids: Vec<u32> = ["ash", "bea", "cheat"]
            .iter()
            .map(|n| crate::identity::create_account(&conn, n).unwrap() as u32)
            .collect();
        let mut run = |stage, seconds, who: &[usize]| {
            let players = who.iter().map(|&i| (ids[i], format!("P{i}"))).collect();
            let r = Run {
                stage,
                seconds,
                server_seconds: 4000,
                players,
            };
            save(&mut conn, &r).unwrap();
        };
        run(61, 900, &[0]);
        run(54, 3723, &[0, 1]);
        run(54, 600, &[1]);
        run(54, 700, &[0]);
        run(54, 1, &[0, 2]);
        crate::identity::set_account_status(&conn, "cheat", "suspended").unwrap();
        let top = rankings(&conn, 2).unwrap();
        let short: Vec<_> = top
            .iter()
            .map(|r| (r.stage.as_str(), r.time.as_str()))
            .collect();
        assert_eq!(
            short,
            [("1c4", "0:10:00"), ("1c4", "0:11:40"), ("2c1", "0:15:00")]
        );
        let all = rankings(&conn, 9).unwrap();
        assert_eq!((all[2].time.as_str(), all[2].players.len()), ("1:02:03", 2));
        assert_eq!(all[2].server_time, "1:06:40");
    }
}
