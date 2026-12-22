//! DNS responder for GameCube clients: every A query is answered with one IPv4 address, so a console (or Dolphin's
//! HLE broadband adapter) whose DNS server is this one connects here whatever host name the disc looks up.
//! Answer layout as newserv `DNSServer::response_for_query` (@e37f12ab, MIT, see `LICENSES/newserv-MIT.txt`); the
//! bounds checks and refusing anything that is not a plain one-question query are ours.

use crate::ship::ShipHandle;
use std::net::Ipv4Addr;
use tokio::net::UdpSocket;
use tracing::{debug, warn};

/// Classic DNS over UDP; nothing larger is a query a console sends.
const MAX_QUERY: usize = 512;
const HEADER: usize = 12;

/// The answer to `query`, or None if it is not a standard one-question query (responses are never answered, so two
/// responders cannot bounce packets between themselves).
pub fn response(query: &[u8], address: Ipv4Addr) -> Option<Vec<u8>> {
    if !(HEADER + 5..=MAX_QUERY).contains(&query.len()) {
        return None;
    }
    let flags = u16::from_be_bytes([query[2], query[3]]);
    let questions = u16::from_be_bytes([query[4], query[5]]);
    if flags & 0xF800 != 0 || questions != 1 {
        return None; // a response, or an opcode other than QUERY
    }
    // The name: labels of 1-63 bytes up to the root label; no compression pointers in a question.
    let mut at = HEADER;
    loop {
        let len = usize::from(*query.get(at)?);
        at += 1;
        match len {
            0 => break,
            1..=63 => at += len,
            _ => return None,
        }
    }
    if at + 4 > query.len() {
        return None; // no room for type and class
    }
    let mut r = Vec::with_capacity(at + 16 + 4);
    r.extend_from_slice(&query[..2]); // id
    r.extend_from_slice(&[0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]); // response, recursion; 1 question, 1 answer
    r.extend_from_slice(&query[HEADER..at]);
    r.extend_from_slice(&[0, 1, 0, 1]); // A, IN
    r.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 0x3C, 0, 4]); // name → offset 12, A, IN, TTL 60 s, 4 bytes
    r.extend_from_slice(&address.octets());
    Some(r)
}

/// Answer queries forever. Banned addresses and malformed packets get no reply.
pub async fn serve(sock: UdpSocket, address: Ipv4Addr, ship: ShipHandle) {
    let mut buf = [0u8; MAX_QUERY + 1];
    loop {
        let (n, peer) = match sock.recv_from(&mut buf).await {
            Ok(x) => x,
            Err(e) => {
                // On Windows a reply to a closed port comes back as an error on the next receive; keep going.
                debug!(error = %e, "dns receive failed");
                continue;
            }
        };
        if ship
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_ip_banned(peer.ip().to_canonical())
        {
            continue;
        }
        let Some(reply) = response(&buf[..n], address) else {
            debug!(%peer, len = n, "dns packet ignored");
            continue;
        };
        debug!(%peer, name = %query_name(&buf[..n]), %address, "dns query answered");
        if let Err(e) = sock.send_to(&reply, peer).await {
            warn!(%peer, error = %e, "dns reply failed");
        }
    }
}

/// The question's name as text, for the log (only called on queries `response` accepted).
fn query_name(query: &[u8]) -> String {
    let mut labels = Vec::new();
    let mut at = HEADER;
    while let Some(&len) = query.get(at).filter(|&&l| l != 0) {
        let label = query
            .get(at + 1..at + 1 + usize::from(len))
            .unwrap_or_default();
        labels.push(String::from_utf8_lossy(label).into_owned());
        at += 1 + usize::from(len);
    }
    labels.join(".")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A query for "gc01.st-pso.games.sega.net"-like names: id 0x1234, recursion desired.
    fn query(name: &str) -> Vec<u8> {
        let mut q = vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.extend_from_slice(&[0, 0, 1, 0, 1]);
        q
    }

    #[test]
    fn every_name_resolves_to_the_server() {
        let q = query("ship.example.test");
        let r = response(&q, Ipv4Addr::new(10, 0, 0, 5)).unwrap();
        assert_eq!(&r[..12], &[0x12, 0x34, 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]);
        assert_eq!(&r[12..q.len()], &q[12..], "question echoed");
        assert_eq!(query_name(&q), "ship.example.test");
        assert_eq!(
            &r[q.len()..],
            &[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 0x3C, 0, 4, 10, 0, 0, 5]
        );
    }

    #[test]
    fn malformed_and_non_queries_get_no_answer() {
        let a = Ipv4Addr::LOCALHOST;
        let q = query("a.b");
        assert!(
            response(&q[..q.len() - 1], a).is_none(),
            "type/class cut off"
        );
        assert!(response(&q[..14], a).is_none(), "name cut off");
        let mut resp = q.clone();
        resp[2] |= 0x80;
        assert!(response(&resp, a).is_none(), "a response");
        let mut two = q.clone();
        two[5] = 2;
        assert!(response(&two, a).is_none(), "two questions");
        let mut ptr = q.clone();
        ptr[12] = 0xC0;
        assert!(response(&ptr, a).is_none(), "compression pointer");
        assert!(response(&vec![0; MAX_QUERY + 1], a).is_none());
    }
}
