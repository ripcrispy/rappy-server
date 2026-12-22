//! The history of players' items in teams (table of migration 0014): what the item tracker (`items`) saw, kept so an
//! operator can answer "where did my items go?" later. The ship collects the rows; a task saves them.

use crate::gc::Db;
use crate::items::Item;
use crate::ship::ShipHandle;
use rusqlite::{Connection, params};
use std::time::Duration;

/// Rows are deleted after this long, and beyond this many, so nobody can fill the disk by dropping an item for days.
pub const KEEP_DAYS: i64 = 30;
const KEEP_ROWS: i64 = 200_000;
/// How often the rows are saved; a crash loses at most this much.
pub const SAVE_PERIOD: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub at: i64,
    pub guild_card: u32,
    /// Character, team and floor for display; the floor is empty for joining and leaving.
    pub player: String,
    pub team: String,
    pub place: String,
    pub what: String,
    pub item: Option<Item>,
    pub note: String,
}

pub fn save(conn: &Connection, rows: &[Row]) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    {
        // An account deleted meanwhile has no history to keep.
        let mut add = tx.prepare(
            "INSERT INTO item_moves (at, account_id, name, team, place, what, item, note)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8 WHERE EXISTS (SELECT 1 FROM accounts WHERE id = ?2)",
        )?;
        for r in rows {
            let item = r.item.as_ref().map(<[u8; 0x14]>::as_slice);
            add.execute(params![
                r.at,
                r.guild_card,
                r.player,
                r.team,
                r.place,
                r.what,
                item,
                r.note
            ])?;
        }
    }
    tx.execute(
        "DELETE FROM item_moves WHERE at < ?1",
        [crate::clock::now() - KEEP_DAYS * 86_400],
    )?;
    tx.execute(
        "DELETE FROM item_moves WHERE id <= (SELECT max(id) FROM item_moves) - ?1",
        [KEEP_ROWS],
    )?;
    tx.commit()
}

/// The newest rows first, of one account or of everyone.
pub fn latest(
    conn: &Connection,
    guild_card: Option<u32>,
    limit: u32,
) -> rusqlite::Result<Vec<Row>> {
    let one = "SELECT at, account_id, name, team, place, what, item, note FROM item_moves
               WHERE account_id = ?1 ORDER BY id DESC LIMIT ?2";
    let all = "SELECT at, account_id, name, team, place, what, item, note FROM item_moves
               WHERE ?1 IS NULL ORDER BY id DESC LIMIT ?2";
    conn.prepare(if guild_card.is_some() { one } else { all })?
        .query_map(params![guild_card, limit], |r| {
            Ok(Row {
                at: r.get(0)?,
                guild_card: r.get(1)?,
                player: r.get(2)?,
                team: r.get(3)?,
                place: r.get(4)?,
                what: r.get(5)?,
                item: r.get(6)?,
                note: r.get(7)?,
            })
        })?
        .collect()
}

/// Everyone with a history: guild card and latest character name, by name.
pub fn players(conn: &Connection) -> rusqlite::Result<Vec<(u32, String)>> {
    conn.prepare(
        "SELECT account_id, name FROM item_moves
         WHERE id IN (SELECT max(id) FROM item_moves GROUP BY account_id) ORDER BY name COLLATE NOCASE, account_id",
    )?
    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
    .collect()
}

/// Save what the ship collected since the last call.
pub async fn flush(db: &Db, ship: &ShipHandle) {
    let rows = ship
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take_item_moves();
    if rows.is_empty() {
        return;
    }
    let db = db.clone();
    let saved = tokio::task::spawn_blocking(move || {
        save(&db.lock().unwrap_or_else(|e| e.into_inner()), &rows)
    });
    match saved.await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::error!(error = %e, "item history not saved"),
        Err(e) => tracing::error!(error = %e, "item history not saved"),
    }
}

pub async fn run(db: Db, ship: ShipHandle, period: Duration) {
    let mut ticks = tokio::time::interval(period);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        flush(&db, &ship).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_kept_per_player_and_old_ones_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.sqlite3")).unwrap();
        let ids: Vec<u32> = ["ash", "bea"]
            .iter()
            .map(|n| crate::identity::create_account(&conn, n).unwrap() as u32)
            .collect();
        let row = |guild_card, days: i64, note: &str| Row {
            at: crate::clock::now() - days * 86_400,
            guild_card,
            player: format!("P{guild_card}"),
            team: "Hunters".into(),
            place: "Forest 1".into(),
            what: "Dropped".into(),
            item: Some([7; 0x14]),
            note: note.into(),
        };
        let kept = [
            row(ids[0], 1, "a"),
            row(ids[1], 0, "b"),
            row(ids[0], 0, "c"),
        ];
        let mut all = kept.to_vec();
        all.push(row(ids[0], KEEP_DAYS + 1, "too old"));
        all.push(row(9999, 0, "no such account"));
        save(&conn, &all).unwrap();
        let [a, b, c] = kept;
        assert_eq!(latest(&conn, None, 9).unwrap(), [c.clone(), b, a.clone()]);
        assert_eq!(latest(&conn, Some(ids[0]), 9).unwrap(), [c.clone(), a]);
        assert_eq!(latest(&conn, Some(ids[0]), 1).unwrap(), [c]);
        assert_eq!(
            players(&conn).unwrap(),
            ids.iter()
                .map(|&i| (i, format!("P{i}")))
                .collect::<Vec<_>>()
        );
    }
}
