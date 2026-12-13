//! The server half of RFC 6455: the upgrade answer and the unmasked frame codec.
//!
//! A browser and this repository's native client both mask what they write and expect the server to
//! write plain frames; a fragmented message is refused for the same reason the client refuses one —
//! this protocol never sends one, and joining it silently would hide a broken peer. A size cap
//! applies before the payload is allocated, so a declared length cannot exhaust the process.

use std::io::{self, Read, Write};
use std::net::TcpStream;

use deckcraft_collab_adapter::accept_key;

pub const TEXT: u8 = 0x1;
pub const BINARY: u8 = 0x2;
pub const CLOSE: u8 = 0x8;
pub const PING: u8 = 0x9;
pub const PONG: u8 = 0xA;

/// The `101` answer to a client's upgrade request. The method, path and headers were checked.
pub fn upgrade_response(key: &str) -> String {
    format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", accept_key(key))
}

pub fn write_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 10);
    frame.push(0x80 | opcode);
    let length = payload.len();
    if length < 126 {
        frame.push(length as u8);
    } else if length <= usize::from(u16::MAX) {
        frame.push(126);
        frame.extend_from_slice(&(length as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(length as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    stream.write_all(&frame)
}

/// One whole client frame. `None` is the poll window elapsing before a frame started; a frame that
/// exceeds `max`, claims to be unmasked or is fragmented is an error, and the caller closes.
pub fn read_frame(stream: &mut TcpStream, max: usize) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 2];
    if !read_or_idle(stream, &mut head)? {
        return Ok(None);
    }
    let fin = head[0] & 0x80 != 0;
    let opcode = head[0] & 0x0f;
    if head[1] & 0x80 == 0 || (!fin && opcode < CLOSE) {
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
    if length > max {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let mut mask = [0u8; 4];
    read_full(stream, &mut mask)?;
    let mut payload = vec![0u8; length];
    read_full(stream, &mut payload)?;
    for (index, byte) in payload.iter_mut().enumerate() {
        *byte ^= mask[index % 4];
    }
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

#[cfg(test)]
mod tests {
    use super::upgrade_response;

    #[test]
    fn the_upgrade_answer_carries_the_rfc_accept_key() {
        let answer = upgrade_response("dGhlIHNhbXBsZSBub25jZQ==");
        assert!(answer.starts_with("HTTP/1.1 101 "));
        assert!(answer.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));
        assert!(answer.ends_with("\r\n\r\n"));
    }
}
