//! Moderation: bans, mutes, kicks and the audit log (migration 0004); IP/network bans (migration 0005).
//!
//! Admin commands only write to the database (each action and its audit row in one transaction). A running server
//! applies them by polling the moderation state of online accounts (`enforce`), so no network admin surface is needed.

use crate::gc::Db;
use crate::ship::ShipHandle;
use rappy_protocol::gc_game;
use rusqlite::{Connection, OptionalExtension, params};
use std::net::IpAddr;
use std::time::Duration;
use tracing::{info, warn};

/// Stored as `banned_until` for a permanent ban (year 9999).
pub const PERMANENT: i64 = 253_402_300_799;

#[derive(Debug, thiserror::Error)]
pub enum ModerationError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("no account named {0:?}")]
    NoAccount(String),
    #[error("no IP ban for {0}")]
    NoIpBan(IpNet),
    #[error("unknown role {0:?} (use player or moderator)")]
    BadRole(String),
}

pub const ROLES: [&str; 2] = ["player", "moderator"];

/// Give an account a role (migration 0006). Moderators may use the moderation chat commands.
pub fn set_role(
    conn: &mut Connection,
    actor: &str,
    username: &str,
    role: &str,
) -> Result<(), ModerationError> {
    if !ROLES.contains(&role) {
        return Err(ModerationError::BadRole(role.to_owned()));
    }
    apply(
        conn,
        actor,
        "set-role",
        username,
        role,
        "UPDATE accounts SET role = ?2 WHERE username = ?1",
        &[&role],
    )
}

/// Suspend an account (no logins until it is active again; an online player is disconnected) or lift that.
pub fn set_suspended(
    conn: &mut Connection,
    actor: &str,
    username: &str,
    suspended: bool,
) -> Result<(), ModerationError> {
    let (action, status) = if suspended {
        ("suspend", "suspended")
    } else {
        ("activate", "active")
    };
    let sql = "UPDATE accounts SET status = ?2 WHERE username = ?1";
    apply(conn, actor, action, username, "", sql, &[&status])
}

/// Replace a lost access key (`identity::replace_access_key`). Returns the account and the new key.
pub fn replace_access_key(
    conn: &mut Connection,
    actor: &str,
    serial: u32,
) -> Result<(String, String), crate::identity::IdentityError> {
    let tx = conn.transaction()?;
    let key = crate::identity::replace_access_key(&tx, serial)?;
    let username: String = tx.query_row(
        "SELECT a.username FROM accounts a JOIN gc_licenses l ON l.account_id = a.id WHERE l.serial = ?1",
        [serial],
        |r| r.get(0),
    )?;
    let detail = crate::identity::serial_text(serial);
    audit(&tx, actor, "replace-key", &username, &detail)?;
    tx.commit()?;
    Ok((username, key))
}

/// (username, role) of an account by id (= guild card number).
pub fn account(conn: &Connection, id: u32) -> rusqlite::Result<Option<(String, String)>> {
    conn.query_row(
        "SELECT username, role FROM accounts WHERE id = ?1",
        params![id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

/// An address or network (`203.0.113.7`, `203.0.113.0/24`, `2001:db8::/48`). Host bits are cleared, so one network
/// has one spelling. IPv4-mapped IPv6 addresses are treated as IPv4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpNet {
    addr: IpAddr,
    prefix: u8,
}

impl IpNet {
    pub fn contains(&self, ip: IpAddr) -> bool {
        mask(ip.to_canonical(), self.prefix) == Some(self.addr)
    }
}

/// `ip` with all but the first `prefix` bits cleared; None if the prefix is too long for the address family.
fn mask(ip: IpAddr, prefix: u8) -> Option<IpAddr> {
    let p = u32::from(prefix);
    Some(match ip {
        IpAddr::V4(a) if p <= 32 => {
            IpAddr::V4((u32::from(a) & u32::MAX.checked_shl(32 - p).unwrap_or(0)).into())
        }
        IpAddr::V6(a) if p <= 128 => {
            IpAddr::V6((u128::from(a) & u128::MAX.checked_shl(128 - p).unwrap_or(0)).into())
        }
        _ => return None,
    })
}

impl std::str::FromStr for IpNet {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let bad = || format!("{s:?} is not an IP address or network (like 203.0.113.0/24)");
        let (addr, prefix) = s.split_once('/').unwrap_or((s, ""));
        let addr = addr.parse::<IpAddr>().map_err(|_| bad())?.to_canonical();
        let prefix = match prefix {
            "" if !s.contains('/') => {
                if addr.is_ipv4() {
                    32
                } else {
                    128
                }
            }
            p => p.parse::<u8>().map_err(|_| bad())?,
        };
        let addr = mask(addr, prefix).ok_or_else(bad)?;
        Ok(Self { addr, prefix })
    }
}

impl std::fmt::Display for IpNet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix)
    }
}

/// Run one account update and its audit row in a single transaction. `sql` uses `?1` for the username.
fn apply(
    conn: &mut Connection,
    actor: &str,
    action: &str,
    username: &str,
    detail: &str,
    sql: &str,
    extra: &[&dyn rusqlite::ToSql],
) -> Result<(), ModerationError> {
    let tx = conn.transaction()?;
    let mut args: Vec<&dyn rusqlite::ToSql> = vec![&username];
    args.extend_from_slice(extra);
    if tx.execute(sql, args.as_slice())? == 0 {
        return Err(ModerationError::NoAccount(username.to_owned()));
    }
    audit(&tx, actor, action, username, detail)?;
    tx.commit()?;
    Ok(())
}

/// Ban until `until` (unix seconds), or permanently if None. Applies at the next login and, for an online player,
/// within one enforcement period.
pub fn ban(
    conn: &mut Connection,
    actor: &str,
    username: &str,
    until: Option<i64>,
    reason: &str,
) -> Result<(), ModerationError> {
    let until = until.unwrap_or(PERMANENT);
    let detail = format!("until={} reason={reason}", describe_until(until));
    let sql = "UPDATE accounts SET banned_until = ?2, ban_reason = ?3 WHERE username = ?1";
    apply(
        conn,
        actor,
        "ban",
        username,
        &detail,
        sql,
        &[&until, &reason],
    )
}

pub fn unban(
    conn: &mut Connection,
    actor: &str,
    username: &str,
    reason: &str,
) -> Result<(), ModerationError> {
    let sql = "UPDATE accounts SET banned_until = NULL, ban_reason = NULL WHERE username = ?1";
    apply(conn, actor, "unban", username, reason, sql, &[])
}

/// Mute until `until` (unix seconds), or permanently if None.
pub fn mute(
    conn: &mut Connection,
    actor: &str,
    username: &str,
    until: Option<i64>,
    reason: &str,
) -> Result<(), ModerationError> {
    let until = until.unwrap_or(PERMANENT);
    let detail = format!("until={} reason={reason}", describe_until(until));
    apply(
        conn,
        actor,
        "mute",
        username,
        &detail,
        "UPDATE accounts SET muted_until = ?2 WHERE username = ?1",
        &[&until],
    )
}

pub fn unmute(
    conn: &mut Connection,
    actor: &str,
    username: &str,
    reason: &str,
) -> Result<(), ModerationError> {
    apply(
        conn,
        actor,
        "unmute",
        username,
        reason,
        "UPDATE accounts SET muted_until = NULL WHERE username = ?1",
        &[],
    )
}

/// Ask the running server to disconnect the account's session (applied within one enforcement period).
pub fn kick(
    conn: &mut Connection,
    actor: &str,
    username: &str,
    reason: &str,
) -> Result<(), ModerationError> {
    apply(
        conn,
        actor,
        "kick",
        username,
        reason,
        "UPDATE accounts SET kick_requested = 1 WHERE username = ?1",
        &[],
    )
}

/// Ban an address or network until `until` (unix seconds), or permanently. Re-banning replaces the old entry.
/// The running server refuses new connections from it and disconnects matching players within one period.
pub fn ip_ban(
    conn: &mut Connection,
    actor: &str,
    net: IpNet,
    until: Option<i64>,
    reason: &str,
) -> Result<(), ModerationError> {
    let until = until.unwrap_or(PERMANENT);
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO ip_bans (network, until, reason) VALUES (?1, ?2, ?3)
         ON CONFLICT (network) DO UPDATE SET until = ?2, reason = ?3, created_at = unixepoch()",
        params![net.to_string(), until, reason],
    )?;
    let detail = format!("until={} reason={reason}", describe_until(until));
    audit(&tx, actor, "ip-ban", &net.to_string(), &detail)?;
    tx.commit()?;
    Ok(())
}

pub fn ip_unban(
    conn: &mut Connection,
    actor: &str,
    net: IpNet,
    reason: &str,
) -> Result<(), ModerationError> {
    let tx = conn.transaction()?;
    if tx.execute(
        "DELETE FROM ip_bans WHERE network = ?1",
        params![net.to_string()],
    )? == 0
    {
        return Err(ModerationError::NoIpBan(net));
    }
    audit(&tx, actor, "ip-unban", &net.to_string(), reason)?;
    tx.commit()?;
    Ok(())
}

fn audit(
    tx: &rusqlite::Transaction<'_>,
    actor: &str,
    action: &str,
    target: &str,
    detail: &str,
) -> rusqlite::Result<usize> {
    tx.execute(
        "INSERT INTO audit_events (actor, action, target, detail) VALUES (?1, ?2, ?3, ?4)",
        params![actor, action, target, detail],
    )
}

#[derive(Debug, PartialEq, Eq)]
pub struct IpBan {
    pub network: IpNet,
    pub until: i64,
    pub reason: String,
}

impl std::fmt::Display for IpBan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let net = self.network.to_string();
        write!(
            f,
            "{net:<24} until {:<25} {}",
            describe_until(self.until),
            self.reason
        )
    }
}

/// Bans in force now. Rows that no longer parse are skipped with a warning rather than blocking every ban.
pub fn active_ip_bans(conn: &Connection) -> rusqlite::Result<Vec<IpBan>> {
    let mut stmt = conn.prepare(
        "SELECT network, until, reason FROM ip_bans WHERE until > unixepoch() ORDER BY network",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (network, until, reason) = row?;
        match network.parse() {
            Ok(network) => out.push(IpBan {
                network,
                until,
                reason,
            }),
            Err(e) => warn!(error = %e, "ignoring unreadable IP ban row"),
        }
    }
    Ok(out)
}

fn describe_until(until: i64) -> String {
    if until >= PERMANENT {
        "permanent".into()
    } else {
        crate::clock::display(until)
    }
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct AuditEvent {
    pub at: i64,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub detail: String,
}

/// An account that is banned, muted or suspended now.
#[derive(Debug, serde::Serialize)]
pub struct Restricted {
    pub id: u32,
    pub username: String,
    pub suspended: bool,
    pub banned_until: Option<i64>,
    pub ban_reason: Option<String>,
    pub muted_until: Option<i64>,
}

pub fn restricted(conn: &Connection) -> rusqlite::Result<Vec<Restricted>> {
    conn.prepare(
        "SELECT id, username, suspended, banned, CASE WHEN banned IS NOT NULL THEN ban_reason END, muted
         FROM (SELECT id, username, ban_reason, status != 'active' AS suspended,
                      CASE WHEN banned_until > unixepoch() THEN banned_until END AS banned,
                      CASE WHEN muted_until > unixepoch() THEN muted_until END AS muted
               FROM accounts)
         WHERE suspended OR banned IS NOT NULL OR muted IS NOT NULL ORDER BY username",
    )?
    .query_map([], |r| {
        Ok(Restricted {
            id: r.get(0)?,
            username: r.get(1)?,
            suspended: r.get(2)?,
            banned_until: r.get(3)?,
            ban_reason: r.get(4)?,
            muted_until: r.get(5)?,
        })
    })?
    .collect()
}

/// Most recent audit events first.
pub fn audit_log(conn: &Connection, limit: u32) -> rusqlite::Result<Vec<AuditEvent>> {
    let mut stmt = conn.prepare(
        "SELECT at, actor, action, target, detail FROM audit_events ORDER BY id DESC LIMIT ?1",
    )?;
    stmt.query_map(params![limit], |r| {
        Ok(AuditEvent {
            at: r.get(0)?,
            actor: r.get(1)?,
            action: r.get(2)?,
            target: r.get(3)?,
            detail: r.get(4)?,
        })
    })?
    .collect()
}

/// What the running server must do for an online account right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LiveState {
    pub banned: bool,
    pub muted: bool,
    pub moderator: bool,
    /// A pending kick (cleared by this read, so it fires once).
    pub kick: bool,
}

/// Current state of the given accounts; consumes pending kicks.
pub fn live_state(
    conn: &mut Connection,
    account_ids: &[u32],
) -> rusqlite::Result<Vec<(u32, LiveState)>> {
    let tx = conn.transaction()?;
    let mut out = Vec::with_capacity(account_ids.len());
    {
        let mut get = tx.prepare(
            "SELECT banned_until > unixepoch() OR status != 'active', muted_until > unixepoch(), kick_requested,
                    role = 'moderator'
             FROM accounts WHERE id = ?1",
        )?;
        for &id in account_ids {
            let row: Option<(Option<bool>, Option<bool>, bool, bool)> = get
                .query_row(params![id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .optional()?;
            let Some((banned, muted, kick, moderator)) = row else {
                continue;
            };
            out.push((
                id,
                LiveState {
                    banned: banned.unwrap_or(false),
                    muted: muted.unwrap_or(false),
                    moderator,
                    kick,
                },
            ));
        }
    }
    tx.execute(
        &format!(
            "UPDATE accounts SET kick_requested = 0 WHERE kick_requested = 1 AND id IN ({})",
            account_ids
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",")
        ),
        [],
    )?;
    tx.commit()?;
    Ok(out)
}

/// Read one account's state off the async runtime (used at login and by `enforce`).
pub async fn fetch(db: &Db, ids: Vec<u32>) -> Option<Vec<(u32, LiveState)>> {
    let db = db.clone();
    match tokio::task::spawn_blocking(move || {
        live_state(&mut db.lock().unwrap_or_else(|e| e.into_inner()), &ids)
    })
    .await
    {
        Ok(Ok(v)) => Some(v),
        Ok(Err(e)) => {
            warn!(error = %e, "moderation state query failed");
            None
        }
        Err(e) => {
            warn!(error = %e, "moderation state task failed");
            None
        }
    }
}

/// Apply bans, kicks and mutes to online accounts every `period`. Runs until the runtime stops.
pub async fn enforce(db: Db, ship: ShipHandle, period: Duration) {
    let mut tick = tokio::time::interval(period);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        refresh_ip_bans(&db, &ship).await;
        let ids = ship.lock().unwrap_or_else(|e| e.into_inner()).online_ids();
        if ids.is_empty() {
            continue;
        }
        let Some(states) = fetch(&db, ids).await else {
            continue;
        };
        let mut ship = ship.lock().unwrap_or_else(|e| e.into_inner());
        for (id, st) in states {
            ship.set_muted(id, st.muted);
            ship.set_moderator(id, st.moderator);
            let message: Option<&[u8]> = if st.banned {
                Some(b"\tEYou have been banned.")
            } else if st.kick {
                Some(b"\tEYou have been disconnected\nby a moderator.")
            } else {
                None
            };
            if let Some(m) = message
                && ship.kick(id, gc_game::message_box(m))
            {
                info!(
                    account_id = id,
                    banned = st.banned,
                    "disconnected by moderation"
                );
            }
        }
    }
}

/// Load the bans in force into the ship (used by the accept loop) and disconnect online players they cover.
/// On a database error the previous list stays in force.
async fn refresh_ip_bans(db: &Db, ship: &ShipHandle) {
    let db = db.clone();
    let bans = match tokio::task::spawn_blocking(move || {
        active_ip_bans(&db.lock().unwrap_or_else(|e| e.into_inner()))
    })
    .await
    {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => return warn!(error = %e, "IP ban query failed"),
        Err(e) => return warn!(error = %e, "IP ban task failed"),
    };
    let mut ship = ship.lock().unwrap_or_else(|e| e.into_inner());
    ship.ip_bans = bans.into_iter().map(|b| b.network).collect();
    for id in ship.ip_banned_online() {
        if ship.kick(
            id,
            gc_game::message_box(b"\tEYour address has been banned."),
        ) {
            info!(account_id = id, "disconnected by IP ban");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Connection, u32) {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.sqlite3")).unwrap();
        let id = crate::identity::create_account(&conn, "alice").unwrap() as u32;
        (dir, conn, id)
    }

    #[test]
    fn ban_mute_kick_and_audit() {
        let (_d, mut conn, id) = setup();
        assert_eq!(
            live_state(&mut conn, &[id]).unwrap(),
            vec![(id, LiveState::default())]
        );

        ban(&mut conn, "ops", "alice", None, "cheating").unwrap();
        mute(&mut conn, "ops", "alice", Some(i64::MAX / 2), "spam").unwrap();
        kick(&mut conn, "ops", "alice", "").unwrap();
        let st = live_state(&mut conn, &[id]).unwrap()[0].1;
        assert_eq!(
            st,
            LiveState {
                banned: true,
                muted: true,
                moderator: false,
                kick: true
            }
        );
        assert!(
            !live_state(&mut conn, &[id]).unwrap()[0].1.kick,
            "a kick fires once"
        );

        unban(&mut conn, "ops", "alice", "appeal").unwrap();
        unmute(&mut conn, "ops", "alice", "").unwrap();
        assert_eq!(
            live_state(&mut conn, &[id]).unwrap()[0].1,
            LiveState::default()
        );

        assert!(matches!(
            ban(&mut conn, "ops", "nobody", None, "x"),
            Err(ModerationError::NoAccount(_))
        ));
        let log = audit_log(&conn, 10).unwrap();
        let actions: Vec<&str> = log.iter().map(|e| e.action.as_str()).collect();
        assert_eq!(
            actions,
            ["unmute", "unban", "kick", "mute", "ban"],
            "newest first; failed action not logged"
        );
        assert_eq!(
            (log[4].actor.as_str(), log[4].target.as_str()),
            ("ops", "alice")
        );
        assert!(log[4].detail.contains("permanent") && log[4].detail.contains("cheating"));
    }

    #[test]
    fn roles_are_set_checked_and_audited() {
        let (_d, mut conn, id) = setup();
        assert_eq!(
            account(&conn, id).unwrap(),
            Some(("alice".into(), "player".into()))
        );
        set_role(&mut conn, "ops", "alice", "moderator").unwrap();
        assert_eq!(account(&conn, id).unwrap().unwrap().1, "moderator");
        assert!(matches!(
            set_role(&mut conn, "ops", "alice", "admin"),
            Err(ModerationError::BadRole(_))
        ));
        assert!(matches!(
            set_role(&mut conn, "ops", "nobody", "player"),
            Err(ModerationError::NoAccount(_))
        ));
        assert_eq!(account(&conn, 999).unwrap(), None);
        let log = audit_log(&conn, 10).unwrap();
        assert_eq!(
            (log.len(), log[0].action.as_str(), log[0].detail.as_str()),
            (1, "set-role", "moderator")
        );
    }

    #[test]
    fn ip_networks_parse_canonically_and_match() {
        let n = |s: &str| s.parse::<IpNet>();
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(n("203.0.113.77/24").unwrap().to_string(), "203.0.113.0/24");
        assert_eq!(n("203.0.113.7").unwrap().to_string(), "203.0.113.7/32");
        assert_eq!(
            n("::ffff:203.0.113.7").unwrap().to_string(),
            "203.0.113.7/32"
        );
        assert_eq!(
            n("2001:db8:1:2::5/48").unwrap().to_string(),
            "2001:db8:1::/48"
        );
        for bad in [
            "",
            "1.2.3",
            "1.2.3.4/33",
            "::/129",
            "1.2.3.4/-1",
            "1.2.3.4/",
            "x/8",
        ] {
            assert!(n(bad).is_err(), "{bad:?}");
        }
        let net = n("203.0.113.0/24").unwrap();
        assert!(net.contains(ip("203.0.113.255")) && net.contains(ip("::ffff:203.0.113.1")));
        assert!(!net.contains(ip("203.0.114.0")) && !net.contains(ip("2001:db8::1")));
        assert!(n("0.0.0.0/0").unwrap().contains(ip("8.8.8.8")));
        assert!(n("2001:db8::/32").unwrap().contains(ip("2001:db8:ffff::1")));
        assert!(!n("2001:db8::/32").unwrap().contains(ip("2001:db9::1")));
    }

    #[test]
    fn ip_bans_store_expire_replace_and_audit() {
        let (_d, mut conn, _) = setup();
        let net: IpNet = "198.51.100.0/24".parse().unwrap();
        ip_ban(&mut conn, "ops", net, Some(1), "old").unwrap(); // expired in 1970
        assert!(active_ip_bans(&conn).unwrap().is_empty());
        ip_ban(&mut conn, "ops", net, None, "abuse").unwrap(); // replaces the expired row
        assert_eq!(
            active_ip_bans(&conn).unwrap(),
            vec![IpBan {
                network: net,
                until: PERMANENT,
                reason: "abuse".into()
            }]
        );
        ip_unban(&mut conn, "ops", net, "").unwrap();
        assert!(matches!(
            ip_unban(&mut conn, "ops", net, ""),
            Err(ModerationError::NoIpBan(_))
        ));
        let actions: Vec<String> = audit_log(&conn, 10)
            .unwrap()
            .into_iter()
            .map(|e| e.action)
            .collect();
        assert_eq!(actions, ["ip-unban", "ip-ban", "ip-ban"]);
    }

    #[test]
    fn expired_bans_and_mutes_are_inactive_and_licence_checks_follow_bans() {
        let (_d, mut conn, id) = setup();
        crate::identity::add_gc_license(&conn, "alice", 0x1234, "key").unwrap();
        ban(&mut conn, "ops", "alice", Some(1), "long ago").unwrap(); // expired in 1970
        mute(&mut conn, "ops", "alice", Some(1), "").unwrap();
        assert_eq!(
            live_state(&mut conn, &[id]).unwrap()[0].1,
            LiveState::default()
        );
        let db = std::sync::Mutex::new(conn);
        assert!(matches!(
            crate::identity::verify_gc_license(&db, 0x1234, "key").unwrap(),
            crate::identity::GcCheck::Ok { .. }
        ));

        let mut conn = db.into_inner().unwrap();
        ban(&mut conn, "ops", "alice", Some(PERMANENT - 1), "now").unwrap();
        let db = std::sync::Mutex::new(conn);
        assert_eq!(
            crate::identity::verify_gc_license(&db, 0x1234, "key").unwrap(),
            crate::identity::GcCheck::Suspended
        );
    }
}
