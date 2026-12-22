//! Simple mail kept for offline players (migration 0008), delivered when they next enter a lobby.

use rusqlite::{Connection, params};

/// Mails kept per recipient; more are refused, so nobody can fill the database through one account.
pub const MAILBOX_MAX: i64 = 20;

/// One stored mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub sender: u32,
    pub sender_name: Vec<u8>,
    pub text: Vec<u8>,
}

/// Keep a mail for `recipient`. False if the account does not exist or its mailbox is full.
pub fn store(conn: &Connection, recipient: u32, mail: &Stored) -> rusqlite::Result<bool> {
    let added = conn.execute(
        "INSERT INTO mailbox (recipient, sender, sender_name, text)
         SELECT ?1, ?2, ?3, ?4 WHERE EXISTS (SELECT 1 FROM accounts WHERE id = ?1)
           AND (SELECT count(*) FROM mailbox WHERE recipient = ?1) < ?5",
        params![
            recipient,
            mail.sender,
            mail.sender_name,
            mail.text,
            MAILBOX_MAX
        ],
    )?;
    Ok(added == 1)
}

/// Remove and return `recipient`'s mails, oldest first.
pub fn take(conn: &mut Connection, recipient: u32) -> rusqlite::Result<Vec<Stored>> {
    let tx = conn.transaction()?;
    let mails = tx
        .prepare("SELECT sender, sender_name, text FROM mailbox WHERE recipient = ?1 ORDER BY id")?
        .query_map([recipient], |r| {
            Ok(Stored {
                sender: r.get(0)?,
                sender_name: r.get(1)?,
                text: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    tx.execute("DELETE FROM mailbox WHERE recipient = ?1", [recipient])?;
    tx.commit()?;
    Ok(mails)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_is_kept_capped_and_taken_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = crate::db::open(&dir.path().join("t.sqlite3")).unwrap();
        let bob = crate::identity::create_account(&conn, "bob").unwrap() as u32;
        let mail = |n: u8| Stored {
            sender: 7,
            sender_name: b"ALICE".to_vec(),
            text: vec![b'a' + n],
        };
        assert!(!store(&conn, 999, &mail(0)).unwrap(), "no such account");
        for n in 0..MAILBOX_MAX as u8 {
            assert!(store(&conn, bob, &mail(n)).unwrap());
        }
        assert!(!store(&conn, bob, &mail(99)).unwrap(), "mailbox full");
        let got = take(&mut conn, bob).unwrap();
        assert_eq!(
            (got.len(), got[0].clone(), got[1].text.clone()),
            (20, mail(0), b"b".to_vec())
        );
        assert!(take(&mut conn, bob).unwrap().is_empty(), "delivered once");
    }
}
