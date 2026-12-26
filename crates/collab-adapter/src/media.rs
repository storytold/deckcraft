//! The client half of media by id: an asset's route, a fetch behind the cabinet's ticket and the
//! payloads a replica installs into the document it restored.
//!
//! A [`Snapshot`](crate::Snapshot) names the embedded payloads of its base document and carries no
//! bytes; the room serves each by id at `GET /rooms/<room>/media/<id>` behind the same
//! `Authorization: Bearer` ticket a socket's first frame carries. [`MediaUrl`] derives that address
//! from the sync endpoint's, [`MediaFetch`] is the side-effect seam — native threads on the desktop,
//! the browser's `fetch` in the page — and a caller requests only the ids it does not already hold.
//! The ticket is never formatted into a message, a log line or an error.

use std::fmt;

use crate::transport::Token;

/// The client's cap on one asset: the same 32 MiB a listening room accepts by default.
pub const MAX_MEDIA_BYTES: usize = 32 * 1024 * 1024;

/// The type an asset is presented as when the room stored none.
const DEFAULT_TYPE: &str = "application/octet-stream";

/// The largest response head the client reads before it gives up on the answer.
#[cfg(not(target_arch = "wasm32"))]
const MAX_HEAD: usize = 16 * 1024;

/// How long one native fetch may take before the connection is dropped.
#[cfg(not(target_arch = "wasm32"))]
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// One byte stream a native fetch reads a single HTTP answer from: a plain socket, or a TLS
/// tunnel a caller opened (the deployment's own `wss` client). The fetch owns the HTTP framing;
/// the caller owns only the transport.
#[cfg(not(target_arch = "wasm32"))]
pub trait MediaLink: std::io::Read + std::io::Write + Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: std::io::Read + std::io::Write + Send> MediaLink for T {}

/// How a native fetch opens the room's authority. A plain `ws://` room passes the default socket
/// connector; a `wss://` room passes one that completes the deployment's TLS handshake first, so
/// `GET /rooms/<room>/media/<id>` travels inside the same tunnel as the room's socket.
#[cfg(not(target_arch = "wasm32"))]
pub type MediaConnect = Box<dyn Fn(&str, u16) -> Result<Box<dyn MediaLink>, MediaError> + Send + Sync>;

/// Why an asset did not arrive. The variants carry no ticket and no payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MediaError {
    /// The sync address cannot name an asset route: not a WebSocket endpoint, or no room.
    Url(String),
    /// The room answered a status other than `200`.
    Status(u16),
    /// The connection failed, or the answer did not arrive whole.
    Transport(String),
    /// The asset is larger than the client will hold ([`MAX_MEDIA_BYTES`]).
    TooLarge,
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MediaError::Url(reason) => write!(f, "the room's address names no media route: {reason}"),
            MediaError::Status(status) => write!(f, "the room answered {status}"),
            MediaError::Transport(reason) => write!(f, "the asset did not arrive: {reason}"),
            MediaError::TooLarge => write!(f, "the asset is larger than {MAX_MEDIA_BYTES} bytes"),
        }
    }
}

impl std::error::Error for MediaError {}

/// One asset as the room served it: the bytes and the type the uploader named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaBlob {
    pub bytes: Vec<u8>,
    pub content_type: String,
}

/// The room's asset route, derived from the sync endpoint's address. The scheme follows the socket
/// (`ws` → `http`, `wss` → `https`) and the path is the room's, not the socket's, so a cabinet that
/// terminates TLS on its own host fetches over the same authority it dials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaUrl {
    base: String,
    room: String,
}

impl MediaUrl {
    /// Derive the route from a `ws://` or `wss://` sync address and the room's id. An address that
    /// is not a WebSocket endpoint, or an empty room, names no route.
    pub fn from_sync(ws_url: &str, room: &str) -> Result<Self, MediaError> {
        let (scheme, rest) = if let Some(rest) = ws_url.strip_prefix("ws://") {
            ("http", rest)
        } else if let Some(rest) = ws_url.strip_prefix("wss://") {
            ("https", rest)
        } else {
            return Err(MediaError::Url("the sync address is not ws:// or wss://".into()));
        };
        let authority = rest.split(['/', '?', '#']).next().filter(|authority| !authority.is_empty());
        let Some(authority) = authority else {
            return Err(MediaError::Url("the sync address has no host".into()));
        };
        if authority.starts_with(':') {
            return Err(MediaError::Url("the sync address names no host before its port".into()));
        }
        if room.is_empty() || room.contains(['/', '?', '#']) {
            return Err(MediaError::Url("the room id is empty or not one path segment".into()));
        }
        Ok(MediaUrl { base: format!("{scheme}://{authority}"), room: room.to_string() })
    }

    /// The authority the route lives on, scheme included.
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The room the route serves.
    pub fn room(&self) -> &str {
        &self.room
    }

    /// The full address of one asset by id.
    pub fn asset(&self, id: u32) -> String {
        format!("{}/rooms/{}/media/{}", self.base, self.room, id)
    }
}

/// One fetch of a room's asset by id, and one upload to the room's media store by the same id.
/// `request`/`put` only start the exchange; `poll`/`poll_puts` take the answers that have arrived
/// since the last call, so the caller's own cadence decides when a payload is installed or a step
/// that names it is sent.
pub trait MediaFetch {
    /// Start a fetch of `id`. A request for an id already in flight is the caller's to avoid.
    fn request(&mut self, id: u32);

    /// The answers that arrived since the last call, in completion order.
    fn poll(&mut self) -> Vec<(u32, Result<MediaBlob, MediaError>)>;

    /// Start a `PUT` of one asset under `id` (`PUT /rooms/<room>/media/<id>`) with the content
    /// type the uploader named. The answer arrives through [`poll_puts`](Self::poll_puts); the
    /// payload and the ticket are never formatted into an error.
    fn put(&mut self, id: u32, content_type: String, bytes: Vec<u8>);

    /// Upload answers since the last call, in completion order: `200` is `Ok(())`, any other
    /// status is an explicit refusal.
    fn poll_puts(&mut self) -> Vec<(u32, Result<(), MediaError>)>;
}

/// The platform's fetch: native threads over plain HTTP, the browser's `fetch` in the page. A
/// `wss://` room on the desktop uses [`media_fetch_over`] instead, with the deployment's own TLS
/// connector, so the asset travels the same tunnel as the socket.
pub fn media_fetch(url: MediaUrl, token: Token) -> Box<dyn MediaFetch> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        Box::new(NativeFetch::plain(url, token))
    }
    #[cfg(target_arch = "wasm32")]
    {
        Box::new(PageFetch::new(url, token))
    }
}

/// A native fetch over the caller's transport: the HTTP framing and the ticket are this module's,
/// only the stream is the caller's. A deployment that terminates `wss://` itself hands its
/// [`MediaConnect`] straight to the `Tls` trust anchors, so one asset route and one ticket serve
/// both the socket and its pictures.
#[cfg(not(target_arch = "wasm32"))]
pub fn media_fetch_over(url: MediaUrl, token: Token, connect: MediaConnect) -> Box<dyn MediaFetch> {
    Box::new(NativeFetch::over(url, token, connect))
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::io::{Read, Write};
    use std::net::{TcpStream, ToSocketAddrs};
    use std::sync::Arc;
    use std::sync::mpsc::{self, Receiver, Sender};

    use super::{DEFAULT_TYPE, MAX_HEAD, MAX_MEDIA_BYTES, MediaBlob, MediaConnect, MediaError, MediaFetch, MediaLink, MediaUrl, TIMEOUT};
    use crate::transport::Token;

    type Connector = Arc<dyn Fn(&str, u16) -> Result<Box<dyn MediaLink>, MediaError> + Send + Sync>;

    /// The desktop fetch: one thread per asset, so the caller's frame never waits on a socket.
    pub struct NativeFetch {
        url: MediaUrl,
        token: Token,
        connect: Connector,
        /// Whether the fetch will read an `https://` route. The plain connector reads `http://`
        /// only and says so, exactly as before; the TLS connector reads either scheme.
        allow_secure: bool,
        sender: Sender<(u32, Result<MediaBlob, MediaError>)>,
        answers: Receiver<(u32, Result<MediaBlob, MediaError>)>,
        put_sender: Sender<(u32, Result<(), MediaError>)>,
        put_answers: Receiver<(u32, Result<(), MediaError>)>,
    }

    impl NativeFetch {
        /// The plain fetch: no TLS, so an `https://` asset route is a named refusal rather than a
        /// silent plain-text dial.
        pub fn plain(url: MediaUrl, token: Token) -> Self {
            Self::build(url, token, Box::new(plain_connect), false)
        }

        /// A fetch over the caller's transport. Only the stream is the caller's; the request and
        /// the answer parsing stay here.
        pub fn over(url: MediaUrl, token: Token, connect: MediaConnect) -> Self {
            Self::build(url, token, connect, true)
        }

        fn build(url: MediaUrl, token: Token, connect: MediaConnect, allow_secure: bool) -> Self {
            let (sender, answers) = mpsc::channel();
            let (put_sender, put_answers) = mpsc::channel();
            Self { url, token, connect: Arc::from(connect), allow_secure, sender, answers, put_sender, put_answers }
        }
    }

    impl MediaFetch for NativeFetch {
        fn request(&mut self, id: u32) {
            let url = self.url.asset(id);
            let token = self.token.expose().to_string();
            let sender = self.sender.clone();
            let connect = Arc::clone(&self.connect);
            let allow_secure = self.allow_secure;
            std::thread::spawn(move || {
                let result = http_get(&url, &token, allow_secure, &*connect);
                let _ = sender.send((id, result));
            });
        }

        fn poll(&mut self) -> Vec<(u32, Result<MediaBlob, MediaError>)> {
            self.answers.try_iter().collect()
        }

        fn put(&mut self, id: u32, content_type: String, bytes: Vec<u8>) {
            let url = self.url.asset(id);
            let token = self.token.expose().to_string();
            let sender = self.put_sender.clone();
            let connect = Arc::clone(&self.connect);
            let allow_secure = self.allow_secure;
            std::thread::spawn(move || {
                let result = http_put(&url, &token, &content_type, &bytes, allow_secure, &*connect);
                let _ = sender.send((id, result));
            });
        }

        fn poll_puts(&mut self) -> Vec<(u32, Result<(), MediaError>)> {
            self.put_answers.try_iter().collect()
        }
    }

    /// One HTTP PUT of an asset under the caller's transport. The answer's status is the verdict:
    /// `2xx` stored, any other status is a named refusal (the body is never quoted).
    fn http_put(
        url: &str,
        token: &str,
        content_type: &str,
        bytes: &[u8],
        allow_secure: bool,
        connect: &(dyn Fn(&str, u16) -> Result<Box<dyn MediaLink>, MediaError> + Send + Sync),
    ) -> Result<(), MediaError> {
        if bytes.len() > MAX_MEDIA_BYTES {
            return Err(MediaError::TooLarge);
        }
        let Route { authority, target, secure } = split(url, allow_secure)?;
        let (host, port) = host_port(authority, secure)?;
        let mut stream = connect(host, port)?;
        let head = format!(
            "PUT {target} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {token}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nAccept: */*\r\nConnection: close\r\n\r\n",
            bytes.len()
        );
        stream.write_all(head.as_bytes()).map_err(|error| MediaError::Transport(error.to_string()))?;
        stream.write_all(bytes).map_err(|error| MediaError::Transport(error.to_string()))?;
        let mut response = Vec::new();
        (&mut stream).take(MAX_HEAD as u64).read_to_end(&mut response).map_err(|error| MediaError::Transport(error.to_string()))?;
        status_of(&response)
    }

    /// The status of one short HTTP answer: `2xx` is `Ok`, anything else is the room's refusal.
    fn status_of(response: &[u8]) -> Result<(), MediaError> {
        let head = String::from_utf8_lossy(response);
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .ok_or_else(|| MediaError::Transport("the status line is not an HTTP status".into()))?;
        if (200..300).contains(&status) { Ok(()) } else { Err(MediaError::Status(status)) }
    }

    /// One HTTP GET of an asset over the caller's transport. Only `http://` is spoken by the plain
    /// fetch; a `wss://` room behind TLS hands in a connector that completes the handshake and
    /// reads the same `GET` inside the tunnel.
    fn http_get(
        url: &str,
        token: &str,
        allow_secure: bool,
        connect: &(dyn Fn(&str, u16) -> Result<Box<dyn MediaLink>, MediaError> + Send + Sync),
    ) -> Result<MediaBlob, MediaError> {
        let Route { authority, target, secure } = split(url, allow_secure)?;
        let (host, port) = host_port(authority, secure)?;
        let mut stream = connect(host, port)?;
        let request =
            format!("GET {target} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {token}\r\nAccept: */*\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).map_err(|error| MediaError::Transport(error.to_string()))?;
        let mut response = Vec::new();
        let cap = (MAX_HEAD + MAX_MEDIA_BYTES + 1) as u64;
        (&mut stream).take(cap).read_to_end(&mut response).map_err(|error| MediaError::Transport(error.to_string()))?;
        if response.len() > MAX_HEAD + MAX_MEDIA_BYTES {
            return Err(MediaError::TooLarge);
        }
        parse(&response)
    }

    /// One asset address split into the authority to reach, the request target and whether the
    /// route is secure. A secure route needs a connector that speaks it; the plain fetch refuses.
    struct Route<'a> {
        authority: &'a str,
        target: &'a str,
        secure: bool,
    }

    fn split(url: &str, allow_secure: bool) -> Result<Route<'_>, MediaError> {
        let (rest, secure) = if let Some(rest) = url.strip_prefix("http://") {
            (rest, false)
        } else if let Some(rest) = url.strip_prefix("https://") {
            (rest, true)
        } else {
            return Err(MediaError::Url("the asset address is not http:// or https://".into()));
        };
        if secure && !allow_secure {
            return Err(MediaError::Url("the native fetch speaks plain http:// only; a TLS room needs its deployment's connector".into()));
        }
        match rest.split_once('/') {
            Some((authority, _)) if !authority.is_empty() => Ok(Route { authority, target: &rest[authority.len()..], secure }),
            _ => Err(MediaError::Url("the asset address has no host".into())),
        }
    }

    /// The host and port of an authority, defaulting to the scheme's port when none is named. A
    /// bracketed IPv6 literal keeps its colons; everything else splits on the last colon.
    fn host_port(authority: &str, secure: bool) -> Result<(&str, u16), MediaError> {
        let default = if secure { 443 } else { 80 };
        if let Some(rest) = authority.strip_prefix('[') {
            let (host, tail) = rest.split_once(']').ok_or_else(|| MediaError::Url("the asset address's host is not bracketed".into()))?;
            let port = match tail.strip_prefix(':') {
                Some(port) => parse_port(port)?,
                None if tail.is_empty() => default,
                None => return Err(MediaError::Url("the asset address follows its host with something that is not a port".into())),
            };
            return Ok((host, port));
        }
        match authority.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => Ok((host, parse_port(port)?)),
            _ => Ok((authority, default)),
        }
    }

    fn parse_port(port: &str) -> Result<u16, MediaError> {
        port.parse().map_err(|_| MediaError::Url("the asset address's port is out of range".into()))
    }

    /// The default connector: a plain socket, defaulting the port from the route. It never speaks
    /// TLS, so the caller that reads `https://` must hand in its own connector.
    fn plain_connect(authority: &str, port: u16) -> Result<Box<dyn MediaLink>, MediaError> {
        let mut last = None;
        for address in (authority, port).to_socket_addrs().map_err(|error| MediaError::Transport(error.to_string()))? {
            match TcpStream::connect_timeout(&address, TIMEOUT) {
                Ok(stream) => {
                    let _ = stream.set_read_timeout(Some(TIMEOUT));
                    let _ = stream.set_write_timeout(Some(TIMEOUT));
                    return Ok(Box::new(stream));
                }
                Err(error) => last = Some(error),
            }
        }
        Err(MediaError::Transport(last.map_or_else(|| "the room's host did not resolve".into(), |error| error.to_string())))
    }

    /// The status line, the headers and the body of one answer. A non-`200` answer is a status, not
    /// a payload; a body shorter than its `Content-Length` is a broken answer, not a small asset.
    fn parse(response: &[u8]) -> Result<MediaBlob, MediaError> {
        let end = response.windows(4).position(|window| window == b"\r\n\r\n").ok_or_else(|| MediaError::Transport("no response head".into()))?;
        let head = String::from_utf8_lossy(&response[..end]);
        let mut lines = head.split("\r\n");
        let status = lines
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .ok_or_else(|| MediaError::Transport("the status line is not an HTTP status".into()))?;
        if status != 200 {
            return Err(MediaError::Status(status));
        }
        let mut content_type = DEFAULT_TYPE.to_string();
        let mut length = None;
        for line in lines {
            let Some((name, value)) = line.split_once(':') else { continue };
            let value = value.trim();
            if name.eq_ignore_ascii_case("content-type") {
                content_type = value.to_string();
            } else if name.eq_ignore_ascii_case("content-length") {
                length = value.parse::<usize>().ok();
            }
        }
        let bytes = response[end + 4..].to_vec();
        if let Some(length) = length {
            if length > MAX_MEDIA_BYTES {
                return Err(MediaError::TooLarge);
            }
            if length != bytes.len() {
                return Err(MediaError::Transport(format!("the answer ended at {} of {length} bytes", bytes.len())));
            }
        }
        Ok(MediaBlob { bytes, content_type })
    }
}

#[cfg(not(target_arch = "wasm32"))]
use native::NativeFetch;

#[cfg(target_arch = "wasm32")]
mod page {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    use wasm_bindgen::JsCast;
    use wasm_bindgen::JsValue;
    use wasm_bindgen_futures::{JsFuture, spawn_local};
    use web_sys::{Request, RequestInit, Response};

    use super::{DEFAULT_TYPE, MAX_MEDIA_BYTES, MediaBlob, MediaError, MediaFetch, MediaUrl};
    use crate::transport::Token;

    /// The page's fetch: a promise per asset, its answer queued for the next `poll`, so the pump
    /// stays synchronous and time-free.
    pub struct PageFetch {
        url: MediaUrl,
        token: Token,
        answers: Rc<RefCell<VecDeque<(u32, Result<MediaBlob, MediaError>)>>>,
        put_answers: Rc<RefCell<VecDeque<(u32, Result<(), MediaError>)>>>,
    }

    impl PageFetch {
        pub fn new(url: MediaUrl, token: Token) -> Self {
            Self { url, token, answers: Rc::new(RefCell::new(VecDeque::new())), put_answers: Rc::new(RefCell::new(VecDeque::new())) }
        }

        fn start(&self, id: u32) -> Result<(), MediaError> {
            let window = web_sys::window().ok_or_else(|| MediaError::Transport("the page has no window".into()))?;
            let headers = web_sys::Headers::new().map_err(describe)?;
            headers.set("Authorization", &format!("Bearer {}", self.token.expose())).map_err(describe)?;
            let init = RequestInit::new();
            init.set_method("GET");
            init.set_headers(&headers);
            let request = Request::new_with_str_and_init(&self.url.asset(id), &init).map_err(describe)?;
            let promise = window.fetch_with_request(&request);
            let answers = Rc::clone(&self.answers);
            spawn_local(async move {
                let result = answer(promise).await;
                answers.borrow_mut().push_back((id, result));
            });
            Ok(())
        }

        fn start_put(&self, id: u32, content_type: &str, bytes: Vec<u8>) -> Result<(), MediaError> {
            let window = web_sys::window().ok_or_else(|| MediaError::Transport("the page has no window".into()))?;
            let headers = web_sys::Headers::new().map_err(describe)?;
            headers.set("Authorization", &format!("Bearer {}", self.token.expose())).map_err(describe)?;
            headers.set("Content-Type", content_type).map_err(describe)?;
            let init = RequestInit::new();
            init.set_method("PUT");
            init.set_headers(&headers);
            init.set_body(&JsValue::from(js_sys::Uint8Array::from(bytes.as_slice())));
            let request = Request::new_with_str_and_init(&self.url.asset(id), &init).map_err(describe)?;
            let promise = window.fetch_with_request(&request);
            let answers = Rc::clone(&self.put_answers);
            spawn_local(async move {
                let result = answer_put(promise).await;
                answers.borrow_mut().push_back((id, result));
            });
            Ok(())
        }
    }

    /// Await one upload's answer: a `2xx` status stored the payload, anything else is the room's
    /// refusal.
    async fn answer_put(promise: js_sys::Promise) -> Result<(), MediaError> {
        let value = JsFuture::from(promise).await.map_err(describe)?;
        let response: Response = value.dyn_into().map_err(|_| MediaError::Transport("the page answered no response".into()))?;
        let status = response.status();
        if (200..300).contains(&status) { Ok(()) } else { Err(MediaError::Status(status)) }
    }

    /// Await one promise answer: its status, its type and its bytes, against the client's cap.
    async fn answer(promise: js_sys::Promise) -> Result<MediaBlob, MediaError> {
        let value = JsFuture::from(promise).await.map_err(describe)?;
        let response: Response = value.dyn_into().map_err(|_| MediaError::Transport("the page answered no response".into()))?;
        let status = response.status();
        if status != 200 {
            return Err(MediaError::Status(status));
        }
        let content_type = response.headers().get("content-type").ok().flatten().unwrap_or_else(|| DEFAULT_TYPE.to_string());
        let buffer = JsFuture::from(response.array_buffer().map_err(describe)?).await.map_err(describe)?;
        let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
        if bytes.len() > MAX_MEDIA_BYTES {
            return Err(MediaError::TooLarge);
        }
        Ok(MediaBlob { bytes, content_type })
    }

    /// A browser error as a transport reason. The value names the failure, never the ticket.
    fn describe(value: JsValue) -> MediaError {
        MediaError::Transport(format!("{value:?}"))
    }

    impl MediaFetch for PageFetch {
        fn request(&mut self, id: u32) {
            if let Err(error) = self.start(id) {
                self.answers.borrow_mut().push_back((id, Err(error)));
            }
        }

        fn poll(&mut self) -> Vec<(u32, Result<MediaBlob, MediaError>)> {
            self.answers.borrow_mut().drain(..).collect()
        }

        fn put(&mut self, id: u32, content_type: String, bytes: Vec<u8>) {
            if let Err(error) = self.start_put(id, &content_type, bytes) {
                self.put_answers.borrow_mut().push_back((id, Err(error)));
            }
        }

        fn poll_puts(&mut self) -> Vec<(u32, Result<(), MediaError>)> {
            self.put_answers.borrow_mut().drain(..).collect()
        }
    }
}

#[cfg(target_arch = "wasm32")]
use page::PageFetch;

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::{MediaError, MediaUrl};

    #[test]
    fn the_route_follows_the_socket_scheme_and_the_room() {
        let url = MediaUrl::from_sync("ws://127.0.0.1:8080/ws", "deck-1").expect("a route");
        assert_eq!(url.base(), "http://127.0.0.1:8080");
        assert_eq!(url.asset(7), "http://127.0.0.1:8080/rooms/deck-1/media/7");

        let secure = MediaUrl::from_sync("wss://cabinet.example/rooms/ws?token=x", "deck-1").expect("a route");
        assert_eq!(secure.base(), "https://cabinet.example", "the socket's path and query are not the asset's");
        assert_eq!(secure.room(), "deck-1");
        assert_eq!(secure.asset(1), "https://cabinet.example/rooms/deck-1/media/1");
    }

    #[test]
    fn an_address_that_names_no_route_is_refused() {
        for url in ["http://127.0.0.1/ws", "ws:///ws", "ws://:80/ws"] {
            assert!(matches!(MediaUrl::from_sync(url, "deck-1"), Err(MediaError::Url(_))), "{url}");
        }
        assert!(matches!(MediaUrl::from_sync("ws://host/ws", ""), Err(MediaError::Url(_))), "an empty room");
        assert!(matches!(MediaUrl::from_sync("ws://host/ws", "a/b"), Err(MediaError::Url(_))), "a room is one segment");
    }
}
