//! A native RFC 6455 client over `std::net`: it masks its writes, answers pings and treats a close
//! as a disconnect. `wss://` is the host's TLS link; SHA-1 and base64 keep the dependency list
//! unchanged and have known-vector tests.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::Duration;

use super::handshake::{accept_key, base64, random_bytes};
use super::link::{Link, LinkError, LinkEvent};

const READ_POLL: Duration = Duration::from_millis(100);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

/// The native link. The worker thread owns the socket; this handle is the channel pair.
pub struct WsLink {
    outgoing: Option<Sender<Vec<u8>>>,
    incoming: Receiver<LinkEvent>,
    reported_close: bool,
}

impl WsLink {
    /// Dial `ws://host[:port]/path`; a refused connect is returned before any auth is written.
    pub fn connect(url: &str) -> Result<Self, LinkError> {
        let target = Target::parse(url)?;
        let (outgoing, out_rx) = mpsc::channel();
        let (in_tx, incoming) = mpsc::channel();
        let join = thread::Builder::new()
            .name("deckcraft-collab-ws".into())
            .spawn(move || worker(target, out_rx, in_tx))
            .map_err(|error| LinkError::Io(error.to_string()))?;
        std::mem::drop(join);
        Ok(WsLink { outgoing: Some(outgoing), incoming, reported_close: false })
    }
}

impl Link for WsLink {
    fn send(&mut self, bytes: Vec<u8>) -> Result<(), LinkError> {
        let Some(outgoing) = &self.outgoing else { return Err(LinkError::Closed) };
        outgoing.send(bytes).map_err(|_| LinkError::Closed)
    }

    fn poll(&mut self) -> Option<LinkEvent> {
        match self.incoming.try_recv() {
            Ok(event) => {
                if matches!(event, LinkEvent::Closed { .. }) {
                    self.reported_close = true;
                }
                Some(event)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => (!self.reported_close).then(|| {
                self.reported_close = true;
                LinkEvent::Closed { reason: "the socket worker stopped".into() }
            }),
        }
    }

    fn close(&mut self) {
        self.outgoing = None;
    }
}

struct Target {
    host: String,
    port: u16,
    path: String,
}

impl Target {
    fn parse(url: &str) -> Result<Self, LinkError> {
        let rest = url.strip_prefix("ws://").ok_or_else(|| LinkError::Url("only ws:// is dialed here".into()))?;
        let (authority, path) = match rest.find('/') {
            Some(index) => (&rest[..index], &rest[index..]),
            None => (rest, "/"),
        };
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (host, port.parse::<u16>().map_err(|_| LinkError::Url("the port is not a number".into()))?),
            None => (authority, 80),
        };
        if host.is_empty() {
            return Err(LinkError::Url("the host is empty".into()));
        }
        Ok(Target { host: host.to_string(), port, path: path.to_string() })
    }
}

#[allow(clippy::cognitive_complexity)]
fn worker(target: Target, outgoing: Receiver<Vec<u8>>, incoming: Sender<LinkEvent>) {
    let mut stream = match TcpStream::connect((target.host.as_str(), target.port)) {
        Ok(stream) => stream,
        Err(error) => {
            let _ = incoming.send(LinkEvent::Closed { reason: format!("connect failed: {error}") });
            return;
        }
    };
    let _ = stream.set_nodelay(true);
    if let Err(reason) = handshake(&mut stream, &target) {
        let _ = incoming.send(LinkEvent::Closed { reason });
        return;
    }
    let _ = stream.set_read_timeout(Some(READ_POLL));
    if incoming.send(LinkEvent::Open).is_err() {
        return;
    }
    loop {
        loop {
            match outgoing.try_recv() {
                Ok(payload) => {
                    if let Err(error) = write_frame(&mut stream, 0x2, &payload) {
                        let _ = incoming.send(LinkEvent::Closed { reason: error.to_string() });
                        return;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        match read_message(&mut stream) {
            Ok(Some((0x1 | 0x2, payload))) => {
                if incoming.send(LinkEvent::Bytes(payload)).is_err() {
                    return;
                }
            }
            Ok(Some((0x8, _))) => {
                let _ = write_frame(&mut stream, 0x8, &[]);
                let _ = incoming.send(LinkEvent::Closed { reason: "the room closed the socket".into() });
                return;
            }
            Ok(Some((0x9, payload))) => {
                if let Err(error) = write_frame(&mut stream, 0xA, &payload) {
                    let _ = incoming.send(LinkEvent::Closed { reason: error.to_string() });
                    return;
                }
            }
            Ok(_) => {}
            Err(error) => {
                let _ = incoming.send(LinkEvent::Closed { reason: error.to_string() });
                return;
            }
        }
    }
}

fn handshake(stream: &mut TcpStream, target: &Target) -> Result<(), String> {
    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let key = base64(&random_bytes(16));
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\n\r\n",
        target.path, target.host, target.port, key
    );
    stream.write_all(request.as_bytes()).map_err(|error| error.to_string())?;
    let mut response = Vec::new();
    let mut chunk = [0u8; 512];
    while !response.windows(4).any(|window| window == b"\r\n\r\n".as_slice()) {
        let read = stream.read(&mut chunk).map_err(|error| error.to_string())?;
        if read == 0 || response.len() > 16 * 1024 {
            return Err("the handshake response is incomplete".into());
        }
        response.extend_from_slice(&chunk[..read]);
    }
    let response = String::from_utf8_lossy(&response);
    if !response.lines().next().is_some_and(|line| line.contains(" 101 ")) {
        return Err("the server did not answer 101".into());
    }
    let accept = response.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim().eq_ignore_ascii_case("sec-websocket-accept").then(|| value.trim().to_string())
    });
    let expected = accept_key(&key);
    (accept.as_deref() == Some(expected.as_str())).then_some(()).ok_or_else(|| "the handshake accept key does not match".into())
}

fn write_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 14);
    frame.push(0x80 | opcode);
    let length = payload.len();
    if length < 126 {
        frame.push(0x80 | length as u8);
    } else if length <= usize::from(u16::MAX) {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(length as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(length as u64).to_be_bytes());
    }
    let mask = random_bytes(4);
    frame.extend_from_slice(&mask);
    frame.extend(payload.iter().enumerate().map(|(index, byte)| byte ^ mask[index % 4]));
    stream.write_all(&frame)
}

/// `None` means the poll window elapsed before a frame started. A fragmented data message is
/// refused: this protocol never sends one, and silently joining it would hide a broken peer.
fn read_message(stream: &mut TcpStream) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 2];
    if !read_or_idle(stream, &mut head)? {
        return Ok(None);
    }
    let fin = head[0] & 0x80 != 0;
    let opcode = head[0] & 0x0f;
    if head[1] & 0x80 != 0 || (!fin && opcode < 0x8) {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let length = match head[1] & 0x7f {
        126 => {
            let mut extended = [0u8; 2];
            read_full(stream, &mut extended)?;
            usize::from(u16::from_be_bytes(extended))
        }
        127 => {
            let mut extended = [0u8; 8];
            read_full(stream, &mut extended)?;
            usize::try_from(u64::from_be_bytes(extended)).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?
        }
        short => usize::from(short),
    };
    if length > MAX_MESSAGE {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let mut payload = vec![0u8; length];
    read_full(stream, &mut payload)?;
    Ok(Some((opcode, payload)))
}

fn read_or_idle(stream: &mut TcpStream, buffer: &mut [u8]) -> io::Result<bool> {
    loop {
        match stream.read(buffer) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
            Ok(read) => return read_full(stream, &mut buffer[read..]).map(|()| true),
            Err(error) if is_idle(&error) => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

fn read_full(stream: &mut TcpStream, buffer: &mut [u8]) -> io::Result<()> {
    let mut filled = 0;
    while filled < buffer.len() {
        match stream.read(&mut buffer[filled..]) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
            Ok(read) => filled += read,
            Err(error) if is_idle(&error) || error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn is_idle(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}
