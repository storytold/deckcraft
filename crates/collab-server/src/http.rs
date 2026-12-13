//! The plain-HTTP half of the listener: one bounded request per connection, read before any
//! upgrade.
//!
//! The routes are the deployment's operating surface and carry no token: `/healthz` answers the
//! room's version, peer count and state, `/metrics` answers the counters in the Prometheus text
//! format. Everything else is a WebSocket upgrade or a 404; a request is capped before it is
//! parsed, so a header flood cannot grow without bound.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::TcpStream;

/// The default header cap; the listener's [`Limits`](crate::Limits) can lower it.
pub const MAX_HEADER: usize = 16 * 1024;

pub struct Request {
    pub method: String,
    pub target: String,
    headers: BTreeMap<String, String>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    /// A client's upgrade ask. The key is what the `101` answer is derived from.
    pub fn websocket_key(&self) -> Option<&str> {
        let upgrade = self.header("upgrade").is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
        let connection = self.header("connection").is_some_and(|value| value.to_ascii_lowercase().contains("upgrade"));
        (upgrade && connection).then(|| self.header("sec-websocket-key")).flatten()
    }
}

/// Read one request head. A body is never read: neither route takes one.
pub fn read_request(stream: &mut TcpStream, max: usize) -> io::Result<Request> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buffer.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > max {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the request head is too large"));
        }
    }
    let text = String::from_utf8_lossy(&buffer);
    let mut lines = text.split("\r\n");
    let mut start = lines.next().unwrap_or_default().split_whitespace();
    let method = start.next().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no method"))?.to_string();
    let target = start.next().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no target"))?.to_string();
    if start.next() != Some("HTTP/1.1") {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "only HTTP/1.1 is served"));
    }
    let mut headers = BTreeMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "a header has no colon"));
        };
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
    }
    Ok(Request { method, target, headers })
}

/// One response and the end of the connection. The body is small by construction: the health
/// summary and the counter text.
pub fn write_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) -> io::Result<()> {
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())
}
