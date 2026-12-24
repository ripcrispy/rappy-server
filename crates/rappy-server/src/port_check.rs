//! Whether the server's ports can be reached from the internet, asked of <https://portchecker.io> (`POST /api/query`)
//! when the operator presses the button on the console's dashboard: it sends the server's address and port numbers.
//! TCP only, IPv4 only, one second per port.

use crate::config::Config;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

const URL: &str = "https://portchecker.io/api/query";
/// Less than the console's own request timeout.
const TIMEOUT: Duration = Duration::from_secs(8);
const ANSWER_MAX: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Port {
    pub name: &'static str,
    pub port: u16,
    /// Cannot be checked: portchecker.io only knows TCP.
    pub udp: bool,
    /// Listens on a loopback address (and has no public one), so only this computer should reach it.
    pub local: bool,
    /// The last answer.
    pub open: Option<bool>,
}

/// The ports in use, and the last answer about them.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Ports {
    /// The address players use; None when the config does not say.
    pub address: Option<Ipv4Addr>,
    /// It is a loopback or private address: there is nothing to check from outside.
    pub internal: bool,
    pub ports: Vec<Port>,
    /// When they were checked.
    pub at: Option<i64>,
}

/// Loopback, private (RFC 1918), link-local, unspecified or carrier-grade NAT (RFC 6598).
fn internal(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || (a == 100 && b & 0xC0 == 64)
}

impl Ports {
    pub fn from_config(cfg: &Config) -> Self {
        let login = crate::web::login_address(cfg);
        let port = |name, bind: SocketAddr, udp| Port {
            name,
            port: bind.port(),
            udp,
            local: match bind.ip() {
                IpAddr::V4(ip) => ip.is_loopback(),
                IpAddr::V6(ip) => ip.is_loopback(),
            },
            open: None,
        };
        let mut ports = Vec::new();
        if let Some(g) = &cfg.gc_login {
            let mut game = port("Game", g.bind, false);
            // Port forwarding may use another number outside.
            game.port = login.map_or(game.port, |a| a.port());
            game.local &= g.public_address.is_none();
            ports.push(game);
            ports.extend(g.ship_bind.map(|a| port("Ship", a, false)));
        }
        ports.extend(cfg.dns.as_ref().map(|d| port("DNS", d.bind, true)));
        ports.extend(cfg.web.as_ref().map(|w| port("Website", w.bind, false)));
        ports.extend(cfg.admin.as_ref().map(|a| port("Admin", a.bind, false)));
        let address = login.map(|a| *a.ip());
        Self {
            address,
            internal: address.is_some_and(internal),
            ports,
            at: None,
        }
    }

    /// Ask portchecker.io about every TCP port. Blocks for up to `TIMEOUT`.
    pub fn check(mut self) -> Result<Self, String> {
        self.ask(URL)?;
        Ok(self)
    }

    fn ask(&mut self, url: &str) -> Result<(), String> {
        let address = self
            .address
            .filter(|_| !self.internal)
            .ok_or("the server has no public address to check")?;
        let ports: Vec<u16> = self
            .ports
            .iter()
            .filter(|p| !p.udp)
            .map(|p| p.port)
            .collect();
        let answer = query(url, address, &ports)?;
        for p in self.ports.iter_mut().filter(|p| !p.udp) {
            p.open = answer.iter().find(|a| a.port == p.port).map(|a| a.status);
        }
        self.at = Some(crate::clock::now());
        Ok(())
    }
}

#[derive(Deserialize)]
struct Checked {
    port: u16,
    status: bool,
}

fn query(url: &str, address: Ipv4Addr, ports: &[u16]) -> Result<Vec<Checked>, String> {
    #[derive(Deserialize)]
    struct Answer {
        #[serde(default)]
        check: Vec<Checked>,
        /// Why not, in an error answer.
        detail: Option<String>,
    }
    let failed = |e: ureq::Error| format!("portchecker.io did not answer: {e}");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .build()
        .into();
    let body = serde_json::json!({ "host": address, "ports": ports }).to_string();
    let mut response = agent
        .post(url)
        .content_type("application/json")
        .send(body)
        .map_err(failed)?;
    let status = response.status();
    let text = response
        .body_mut()
        .with_config()
        .limit(ANSWER_MAX)
        .read_to_string()
        .map_err(failed)?;
    match serde_json::from_str::<Answer>(&text) {
        Ok(a) if status.is_success() => Ok(a.check),
        Ok(Answer {
            detail: Some(why), ..
        }) => Err(format!("portchecker.io: {why}")),
        _ => Err(format!(
            "portchecker.io gave an unexpected answer ({status})"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn ports(toml: &str) -> Ports {
        Ports::from_config(&Config::parse(&format!("[server]\nname = \"T\"\n{toml}")).unwrap())
    }

    /// A stand-in for portchecker.io: gives `answer` once, and returns the request it got.
    fn stand_in(answer: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/query", l.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut got = String::new();
            let mut buf = [0u8; 4096];
            while !got.ends_with('}') {
                let n = s.read(&mut buf).unwrap();
                assert!(n > 0, "{got}");
                got.push_str(std::str::from_utf8(&buf[..n]).unwrap());
            }
            s.write_all(answer.as_bytes()).unwrap();
            got
        });
        (url, served)
    }

    const PUBLIC: &str = "[gc_login]\nbind = \"0.0.0.0:9103\"\npublic_address = \"203.0.113.5:9200\"\nship_bind = \"0.0.0.0:9101\"\n\
                          [dns]\nbind = \"0.0.0.0:53\"\naddress = \"203.0.113.5\"\n\
                          [web]\nbind = \"0.0.0.0:8080\"\n[admin]\nbind = \"127.0.0.1:8090\"\n";

    #[test]
    fn only_public_addresses_are_checked() {
        for ip in [
            "127.0.0.3",
            "10.1.2.3",
            "172.31.0.1",
            "192.168.1.5",
            "169.254.1.1",
            "100.64.0.1",
        ] {
            let mut p = ports(&format!("[gc_login]\nbind = \"{ip}:9103\"\n"));
            assert!(p.internal && p.ask("http://127.0.0.1:1/").is_err(), "{ip}");
        }
        for ip in ["8.8.8.8", "172.32.0.1", "100.128.0.1"] {
            assert!(
                !ports(&format!("[gc_login]\nbind = \"{ip}:9103\"\n")).internal,
                "{ip}"
            );
        }
        let unknown = ports("[gc_login]\nbind = \"0.0.0.0:9103\"\n");
        assert!(unknown.address.is_none() && unknown.check().is_err());
    }

    #[test]
    fn each_port_gets_its_answer() {
        let (url, served) = stand_in(
            "HTTP/1.1 200 OK\r\nContent-Length: 171\r\nConnection: close\r\n\r\n\
             {\"error\":false,\"msg\":null,\"check\":[{\"port\":9200,\"status\":true},{\"port\":9101,\"status\":true},{\"port\":8080,\"status\":false},\
             {\"port\":8090,\"status\":false}],\"host\":\"203.0.113.5\"}",
        );
        let mut p = ports(PUBLIC);
        p.ask(&url).unwrap();
        let sent = served.join().unwrap();
        assert!(
            sent.contains(r#"{"host":"203.0.113.5","ports":[9200,9101,8080,8090]}"#),
            "{sent}"
        );
        let got: Vec<_> = p
            .ports
            .iter()
            .map(|p| (p.name, p.port, p.local, p.open))
            .collect();
        assert_eq!(
            got,
            [
                ("Game", 9200, false, Some(true)),
                ("Ship", 9101, false, Some(true)),
                ("DNS", 53, false, None),
                ("Website", 8080, false, Some(false)),
                ("Admin", 8090, true, Some(false)),
            ]
        );
        assert!(p.at.is_some());
    }

    #[test]
    fn a_refusal_says_why_and_changes_nothing() {
        let (url, _served) = stand_in(
            "HTTP/1.1 400 Bad Request\r\nContent-Length: 42\r\nConnection: close\r\n\r\n\
             {\"error\":true,\"detail\":\"no\",\"extra\":[{}]} ",
        );
        let mut p = ports(PUBLIC);
        assert_eq!(p.ask(&url).unwrap_err(), "portchecker.io: no");
        assert!(p.at.is_none() && p.ports.iter().all(|p| p.open.is_none()));
    }
}
