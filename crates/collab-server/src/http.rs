//! The plain-HTTP half of the listener: one bounded request per connection, read before any
//! upgrade.
//!
//! `/healthz` answers the room's version, peer count and state and `/metrics` answers the counters
//! in the Prometheus text format; both are the deployment's operating surface and carry no token.
//! `/rooms/<room>/media/<id>` carries one asset by id for the upload and the fetch and does require
//! the cabinet's ticket, because an asset is room content rather than an operating answer.
//! Everything else is a WebSocket upgrade or a 404; a request head is capped before it is parsed,
//! so a header flood cannot grow without bound, and a body is only read for a route that takes one,
//! against the caller's cap.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// The default header cap; the listener's [`Limits`](crate::Limits) can lower it.
pub const MAX_HEADER: usize = 16 * 1024;

/// How long one body may take to arrive. The read timeout is the socket loop's poll window, so a
/// body that trickles in is cut here rather than by a single read.
const BODY_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Request {
    pub method: String,
    pub target: String,
    headers: BTreeMap<String, String>,
    /// Bytes the client sent after the head in the same read; they belong to the body.
    prefix: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    /// The announced body length, when the request carries one.
    pub fn content_length(&self) -> Option<usize> {
        self.header("content-length").and_then(|value| value.parse().ok())
    }

    /// The media type the uploader named, or the blob default.
    pub fn content_type(&self) -> &str {
        self.header("content-type").unwrap_or(crate::media::DEFAULT_CONTENT_TYPE)
    }

    /// The bearer value on the `Authorization` header, when the request carries one. The value is
    /// wrapped in the wire's redacted token type by the caller; it is never formatted into an
    /// answer or a log.
    pub fn bearer(&self) -> Option<String> {
        let value = self.header("authorization")?;
        let (scheme, token) = value.split_once(' ')?;
        scheme.eq_ignore_ascii_case("bearer").then(|| token.trim().to_string()).filter(|token| !token.is_empty())
    }

    /// The body bytes already read with the head.
    pub fn body_prefix(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.prefix)
    }

    /// A client's upgrade ask. The key is what the `101` answer is derived from.
    pub fn websocket_key(&self) -> Option<&str> {
        let upgrade = self.header("upgrade").is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
        let connection = self.header("connection").is_some_and(|value| value.to_ascii_lowercase().contains("upgrade"));
        (upgrade && connection).then(|| self.header("sec-websocket-key")).flatten()
    }
}

/// Read one request head. Bytes a client sent past the head are kept on the request as the body's
/// prefix; a route that takes no body simply never asks for them.
pub fn read_request(stream: &mut TcpStream, max: usize) -> io::Result<Request> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let prefix = buffer[end + 4..].to_vec();
            buffer.truncate(end + 4);
            let request = parse_head(&buffer)?;
            return Ok(Request { prefix, ..request });
        }
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > max {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the request head is too large"));
        }
    }
}

fn parse_head(buffer: &[u8]) -> io::Result<Request> {
    let text = String::from_utf8_lossy(buffer);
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
    Ok(Request { method, target, headers, prefix: Vec::new() })
}

/// Read the rest of a body whose `length` bytes are announced. `prefix` holds what the head's read
/// already carried. A connection that stops mid-body, or a body that takes longer than
/// [`BODY_TIMEOUT`], is a failed request rather than a partial asset.
pub fn read_body(stream: &mut TcpStream, mut body: Vec<u8>, length: usize) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + BODY_TIMEOUT;
    let mut chunk = [0u8; 8192];
    while body.len() < length {
        match stream.read(&mut chunk) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
            Ok(read) => body.extend_from_slice(&chunk[..read]),
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                if Instant::now() >= deadline {
                    return Err(io::Error::from(io::ErrorKind::TimedOut));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    body.truncate(length);
    Ok(body)
}

/// Read and discard what a peer is still sending, up to `limit` bytes and the body's deadline, so
/// a refusal reaches the client instead of being lost when the socket closes over unread data.
pub fn drain(stream: &mut TcpStream, limit: usize) -> io::Result<usize> {
    let deadline = Instant::now() + BODY_TIMEOUT;
    let mut chunk = [0u8; 8192];
    let mut seen = 0;
    while seen < limit {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => seen += read,
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                if Instant::now() >= deadline {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    Ok(seen)
}

/// One response and the end of the connection. The body is small by construction: the health
/// summary and the counter text.
pub fn write_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) -> io::Result<()> {
    write_bytes(stream, status, content_type, body.as_bytes())
}

/// One response whose body is bytes: a media blob, or any route's short text.
pub fn write_bytes(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) -> io::Result<()> {
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)
}
