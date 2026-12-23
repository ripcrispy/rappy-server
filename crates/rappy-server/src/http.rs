//! A small HTTP/1.1 subset shared by the sign-up page (`web`) and the admin console (`admin_web`): one request per
//! connection, Content-Length bodies only (no chunked), the head capped at `MAX_HEAD`, the body at the caller's limit.

use tokio::io::{AsyncRead, AsyncReadExt};

pub const MAX_HEAD: usize = 8 * 1024;

pub struct Request {
    pub method: String,
    /// Without the query string.
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// A header's value (names are case-insensitive).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// The request, or the status to refuse it with.
pub async fn read_request<S: AsyncRead + Unpin>(
    stream: &mut S,
    max_body: usize,
) -> std::io::Result<Result<Request, u16>> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEAD {
            return Ok(Err(431));
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let (method, path, length, headers) = match parse_head(&buf[..head_end]) {
        Ok(x) => x,
        Err(status) => return Ok(Err(status)),
    };
    if length > max_body {
        return Ok(Err(413));
    }
    let mut body = buf.split_off(head_end + 4);
    while body.len() < length {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(length);
    Ok(Ok(Request {
        method,
        path,
        headers,
        body,
    }))
}

type Head = (String, String, usize, Vec<(String, String)>);

/// Method, path without query, Content-Length (0 if absent), headers.
pub fn parse_head(head: &[u8]) -> Result<Head, u16> {
    let head = std::str::from_utf8(head).map_err(|_| 400u16)?;
    let mut lines = head.split("\r\n");
    let mut parts = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(400);
    };
    if !version.starts_with("HTTP/1.") {
        return Err(505);
    }
    let mut length = None;
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(400u16)?;
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(501);
        }
        if name.eq_ignore_ascii_case("content-length") {
            let n: usize = value.trim().parse().map_err(|_| 400u16)?;
            if length.is_some_and(|l| l != n) {
                return Err(400);
            }
            length = Some(n);
        }
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    let path = target.split('?').next().unwrap_or_default();
    Ok((
        method.to_string(),
        path.to_string(),
        length.unwrap_or(0),
        headers,
    ))
}

pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        505 => "HTTP Version Not Supported",
        _ => "Internal Server Error",
    }
}

/// The fonts both sites use (SIL Open Font License, see `LICENSES/`). Browsers keep them for a week, so a changed
/// font needs a new file name.
pub fn font(path: &str) -> Option<Vec<u8>> {
    let body: &[u8] = match path {
        "/fonts/michroma.woff2" => include_bytes!("../assets/fonts/michroma.woff2"),
        "/fonts/orbitron.woff2" => include_bytes!("../assets/fonts/orbitron.woff2"),
        "/fonts/oxanium.woff2" => include_bytes!("../assets/fonts/oxanium.woff2"),
        _ => return None,
    };
    Some(response(200, "font/woff2", "", body))
}

/// A complete response with the common safety headers; `extra` is more header lines, each ending in CRLF.
pub fn response(status: u16, content_type: &str, extra: &str, body: &[u8]) -> Vec<u8> {
    let cache = match content_type {
        "font/woff2" => "public, max-age=604800",
        "image/png" => "public, max-age=86400", // the icon
        _ => "no-store",
    };
    let mut out = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\n\
         Referrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n{extra}Connection: close\r\n\r\n",
        reason(status),
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fonts_and_pictures_are_cached() {
        let head = |kind| String::from_utf8(response(200, kind, "", b"")).unwrap();
        assert!(head("image/png").contains("max-age=86400"));
        assert!(head("text/html; charset=utf-8").contains("no-store"));
        assert!(head("application/json").contains("no-store"));
    }

    #[test]
    fn request_heads() {
        let ok = b"POST /register?x=1 HTTP/1.1\r\nHost: a\r\nContent-Length: 12\r\nCookie: k=v";
        let (method, path, len, headers) = parse_head(ok).unwrap();
        assert_eq!(
            (method.as_str(), path.as_str(), len),
            ("POST", "/register", 12)
        );
        assert_eq!(headers[2], ("Cookie".into(), "k=v".into()));
        assert_eq!(parse_head(b"GET / HTTP/1.1").unwrap().2, 0);
        assert_eq!(parse_head(b"GET /"), Err(400));
        assert_eq!(parse_head(b"GET / HTTP/2"), Err(505));
        assert_eq!(parse_head(b"GET / HTTP/1.1\r\nbroken"), Err(400));
        assert_eq!(
            parse_head(b"POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2"),
            Err(400),
            "conflicting lengths"
        );
        assert_eq!(
            parse_head(b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked"),
            Err(501)
        );
        let r = Request {
            method: "GET".into(),
            path: "/".into(),
            headers: vec![("Origin".into(), "http://x".into())],
            body: vec![],
        };
        assert_eq!(r.header("origin"), Some("http://x"));
    }
}
