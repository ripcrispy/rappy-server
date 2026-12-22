//! News posts: written in the web admin console, shown on the public site (table of migration 0011). Plain text.

use rusqlite::Connection;
use serde::Serialize;

pub const TEXT_MAX: usize = 2000;

#[derive(Debug, Serialize)]
pub struct Post {
    pub id: i64,
    pub at: i64,
    pub text: String,
}

pub fn add(conn: &Connection, text: &str) -> Result<(), String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > TEXT_MAX {
        return Err(format!("news needs 1 to {TEXT_MAX} characters"));
    }
    conn.execute("INSERT INTO news (text) VALUES (?1)", [text])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Whether there was such a post.
pub fn delete(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM news WHERE id = ?1", [id])? > 0)
}

/// Newest first.
pub fn latest(conn: &Connection, limit: u32) -> rusqlite::Result<Vec<Post>> {
    conn.prepare("SELECT id, at, text FROM news ORDER BY id DESC LIMIT ?1")?
        .query_map([limit], |r| {
            Ok(Post {
                id: r.get(0)?,
                at: r.get(1)?,
                text: r.get(2)?,
            })
        })?
        .collect()
}
