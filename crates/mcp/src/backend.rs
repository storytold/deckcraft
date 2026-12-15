//! Where MCP tool calls end up: a control-channel method call.

#[cfg(not(target_arch = "wasm32"))]
use std::net::ToSocketAddrs;

#[cfg(not(target_arch = "wasm32"))]
use craft::automation::args::{ControlOptions, EnvNames, FlagNames};
#[cfg(not(target_arch = "wasm32"))]
use craft::automation::client::{ConnectError, ControlClient};
#[cfg(not(target_arch = "wasm32"))]
use craft::automation::security::client_token;
use serde_json::Value;

/// Something that answers control-channel methods (`engine.execute`, `document.inspect`,
/// `ui.pointer`, `ui.render`, …). See `deckcraft_ui_egui::control` for the full list.
pub trait Backend {
    /// Call one method. `Ok` carries the `result`, `Err` the error message.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String>;
    /// True when a real UI is attached (`ui.screenshot`, `ui.click`, dialogs… work).
    fn has_ui(&self) -> bool;
    /// Short human description ("headless", "connected to 127.0.0.1:7979").
    fn describe(&self) -> String;
}

#[cfg(not(target_arch = "wasm32"))]
/// Where a Remote gets the token for each new connection.
#[derive(Clone)]
enum TokenSource {
    /// A token the caller already has. It is kept as given.
    Explicit(String),
    /// `--control-token` / `--control-token-file` (or their environment fallbacks), resolved
    /// again before every connection: an app that restarted may have written a new token file.
    Control(ControlOptions),
}

#[cfg(not(target_arch = "wasm32"))]
impl TokenSource {
    fn resolve(&self) -> Result<String, String> {
        match self {
            TokenSource::Explicit(token) => Ok(token.clone()),
            TokenSource::Control(flags) => {
                let names = EnvNames::for_app("DECKCRAFT");
                let options = ControlOptions::resolve_tokens(flags.clone(), &names).map_err(|error| error.to_string())?;
                client_token(options.token.as_deref(), options.token_file.as_deref(), &FlagNames::default(), &names)
                    .map_err(|error| error.to_string())
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// A running DeckCraft app, reached through its authenticated loopback control port.
pub struct Remote {
    addr: String,
    source: TokenSource,
    client: Option<ControlClient>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Remote {
    /// Authenticate with `token` at `addr` (`127.0.0.1:7979`), failing fast when nothing is listening.
    pub fn connect(addr: &str, token: &str) -> std::io::Result<Self> {
        let mut remote = Self { addr: addr.to_string(), source: TokenSource::Explicit(token.to_string()), client: None };
        remote.client = Some(remote.connect_client()?);
        Ok(remote)
    }

    /// Authenticate at `addr` with control token options. A token read from the environment or a
    /// token file is looked up again for every new connection, so an app that restarted with a
    /// fresh per-launch token does not leave this client using the old one.
    pub fn connect_with_options(addr: &str, options: ControlOptions) -> std::io::Result<Self> {
        let mut remote = Self { addr: addr.to_string(), source: TokenSource::Control(options), client: None };
        remote.client = Some(remote.connect_client()?);
        Ok(remote)
    }

    /// The control-channel address used for connections.
    pub fn addr(&self) -> &str {
        &self.addr
    }

    fn connect_client(&self) -> std::io::Result<ControlClient> {
        let token = self.source.resolve().map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
        let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, format!("cannot resolve {}", self.addr));
        for address in self.addr.to_socket_addrs()? {
            match ControlClient::connect(address, &token) {
                Ok(client) => return Ok(client),
                Err(ConnectError::Refused(error)) => return Err(refusal(error)),
                Err(error) => last = std::io::Error::other(error.to_string()),
            }
        }
        Err(last)
    }

    /// Why a connection could not be made, keeping a full server (`busy`) distinct from a refused
    /// token and from missing token configuration.
    fn connect_error(&self, error: std::io::Error) -> String {
        match error.kind() {
            std::io::ErrorKind::InvalidInput | std::io::ErrorKind::PermissionDenied => error.to_string(),
            std::io::ErrorKind::ConnectionRefused => format!("DeckCraft app at {} refused the connection: {error}", self.addr),
            _ => format!("DeckCraft app at {} is not reachable: {error}", self.addr),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// A refusal at the auth handshake: a full app says `busy: …`, a wrong or missing token gets the
/// token hint. Any other refusal is an authentication failure too.
fn refusal(error: String) -> std::io::Error {
    // The app is up but has no room. Retrying or freeing a slot is the fix, not the token.
    if error == "busy" || error.starts_with("busy:") || error == "connection limit reached" {
        std::io::Error::new(std::io::ErrorKind::ConnectionRefused, error)
    } else {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{error}; check DECKCRAFT_CONTROL_TOKEN or the app's token file (an app restart may have replaced the token)"),
        )
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Backend for Remote {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if method == crate::headless::FOLDERS_METHOD {
            return Err(format!(
                "the app at {} was started with --control, so agent folders don't apply: nothing confines the files it opens and saves",
                self.addr
            ));
        }
        // Replacing an unusable connection before sending cannot replay a mutation.
        if self.client.as_ref().is_none_or(|client| !client.is_usable()) {
            self.client = None;
            self.client = Some(self.connect_client().map_err(|error| self.connect_error(error))?);
        }
        let client = self.client.as_mut().ok_or_else(|| format!("DeckCraft app at {} is not connected", self.addr))?;
        match client.call(method, params) {
            Err(error) if client.is_broken() => {
                // Once sent, a lost reply leaves the outcome unknown; replay could apply the edit twice.
                self.client = None;
                Err(format!(
                    "lost the reply from the DeckCraft app at {} ({error}); the command may or may not have run, check the document before retrying",
                    self.addr
                ))
            }
            result => result,
        }
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        format!("connected to the DeckCraft app at {}", self.addr)
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn authenticate(stream: TcpStream) -> BufReader<TcpStream> {
        authenticate_with(stream, TOKEN)
    }

    fn authenticate_with(stream: TcpStream, token: &str) -> BufReader<TcpStream> {
        stream.set_read_timeout(Some(Duration::from_secs(5))).expect("read timeout");
        stream.set_write_timeout(Some(Duration::from_secs(5))).expect("write timeout");
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).expect("auth request");
        let auth: Value = serde_json::from_str(&line).expect("auth JSON");
        assert_eq!(auth["method"], "auth");
        assert_eq!(auth["params"]["token"], token);
        reader.get_mut().write_all(b"{\"id\":1,\"ok\":true,\"result\":{\"authenticated\":true}}\n").expect("auth reply");
        reader
    }

    fn request(reader: &mut BufReader<TcpStream>) -> Value {
        let mut line = String::new();
        reader.read_line(&mut line).expect("request");
        serde_json::from_str(&line).expect("request JSON")
    }

    fn answer(reader: &mut BufReader<TcpStream>, request: &Value) {
        writeln!(reader.get_mut(), "{}", json!({"id": request["id"], "ok": true, "result": null})).expect("reply");
    }

    fn answer_until_closed(mut reader: BufReader<TcpStream>) -> Vec<Value> {
        let mut calls = Vec::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).expect("request or EOF") == 0 {
                return calls;
            }
            let call = serde_json::from_str(&line).expect("request JSON");
            answer(&mut reader, &call);
            calls.push(call);
        }
    }

    #[test]
    fn lost_reply_is_not_resent() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let peer = std::thread::spawn(move || {
            let mut first = authenticate(listener.accept().expect("first connection").0);
            let mutation = request(&mut first);
            drop(first);
            let fresh = authenticate(listener.accept().expect("fresh connection").0);
            let mut calls = vec![mutation];
            calls.extend(answer_until_closed(fresh));
            calls
        });
        let mut remote = Remote::connect(&addr, TOKEN).expect("connect");
        let mutation = "engine.execute";
        let inspection = "document.inspect";
        let error = remote.call(mutation, json!({"command": "slide.new"})).expect_err("lost reply must be an error");
        assert!(error.contains("may or may not have run"), "{error}");
        assert!(remote.call(inspection, json!({})).is_ok());
        drop(remote);
        let calls = peer.join().expect("peer");
        let methods: Vec<_> = calls.iter().map(|call| call["method"].clone()).collect();
        assert_eq!(methods, vec![json!(mutation), json!(inspection)], "a lost mutation must not be replayed");
    }

    #[test]
    fn connection_closed_before_the_call_is_retried() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let (closed_tx, closed_rx) = std::sync::mpsc::channel();
        let peer = std::thread::spawn(move || {
            let first = authenticate(listener.accept().expect("first connection").0);
            first.get_ref().shutdown(std::net::Shutdown::Both).expect("close first connection");
            drop(first);
            closed_tx.send(()).expect("closed notification");
            let fresh = authenticate(listener.accept().expect("fresh connection").0);
            answer_until_closed(fresh)
        });
        let mut remote = Remote::connect(&addr, TOKEN).expect("connect");
        closed_rx.recv().expect("server closed the first connection");
        let method = "engine.execute";
        let params = json!({"command": "slide.new"});
        assert!(remote.call(method, params.clone()).is_ok(), "a request that never left must be sent on a fresh connection");
        drop(remote);
        let calls = peer.join().expect("peer");
        assert_eq!(calls.len(), 1, "only the unsent call is sent after reconnecting");
        assert_eq!(calls[0]["method"], method);
        assert_eq!(calls[0]["params"], params);
    }

    /// A full app is not a token failure: the caller must hear why the app refused. The shared
    /// server refuses an excess connection before it reads the auth request, so the test does too.
    #[test]
    fn a_full_app_refusal_is_not_reported_as_a_token_problem() {
        for message in ["busy", "busy: too many control connections", "connection limit reached"] {
            let error = refuse_before_auth_once(message).err().expect("a full app refuses");
            assert_eq!(error.kind(), std::io::ErrorKind::ConnectionRefused, "{message}: {error}");
            assert_eq!(error.to_string(), message);
        }
    }

    fn refuse_before_auth_once(error: &'static str) -> std::io::Result<Remote> {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream.set_write_timeout(Some(Duration::from_secs(5))).expect("write timeout");
            writeln!(stream, "{}", json!({"id": null, "ok": false, "error": error})).expect("refusal");
        });
        let result = Remote::connect(&addr, TOKEN);
        peer.join().expect("peer");
        result
    }

    fn refuse_auth_once(error: &'static str) -> std::io::Result<Remote> {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let peer = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            stream.set_read_timeout(Some(Duration::from_secs(5))).expect("read timeout");
            stream.set_write_timeout(Some(Duration::from_secs(5))).expect("write timeout");
            let mut reader = BufReader::new(stream);
            let auth = request(&mut reader);
            assert_eq!(auth["method"], "auth");
            assert_eq!(auth["params"]["token"], TOKEN);
            writeln!(reader.get_mut(), "{}", json!({"id": auth["id"], "ok": false, "error": error})).expect("refusal");
        });
        let result = Remote::connect(&addr, TOKEN);
        peer.join().expect("peer");
        result
    }

    #[test]
    fn a_token_refusal_keeps_the_token_hint() {
        let error = refuse_auth_once("authentication required").err().expect("a wrong token is refused");
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied, "{error}");
        assert!(error.to_string().contains("authentication required"), "{error}");
        assert!(error.to_string().contains("DECKCRAFT_CONTROL_TOKEN"), "{error}");
    }

    #[test]
    fn reconnect_errors_keep_a_full_app_apart_from_a_token_failure() {
        let remote = Remote { addr: "127.0.0.1:7979".into(), source: TokenSource::Explicit(TOKEN.into()), client: None };
        let full = remote.connect_error(refusal("connection limit reached"));
        assert!(full.contains("refused the connection: connection limit reached"), "{full}");
        assert!(!full.contains("token file"), "{full}");
        let token = remote.connect_error(refusal("authentication required"));
        assert!(token.contains("authentication required"), "{token}");
        assert!(token.contains("DECKCRAFT_CONTROL_TOKEN"), "{token}");
        assert!(!token.contains("not reachable"), "{token}");
    }

    /// A file-backed reconnect re-reads the token: the app restarted, wrote a fresh token file,
    /// and the token from the first connection authenticates nothing. The reconnect trigger itself
    /// is covered by `connection_closed_before_the_call_is_retried`.
    #[test]
    fn a_file_backed_reconnect_follows_the_apps_new_token() {
        if std::env::var("DECKCRAFT_CONTROL_TOKEN").is_ok_and(|t| !t.trim().is_empty()) {
            eprintln!("skipped: DECKCRAFT_CONTROL_TOKEN is set (it wins over the token file)");
            return;
        }
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        static NEXT_DIR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "deckcraft-mcp-token-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::remove_dir_all(&dir).ok();
        let path = dir.join("control.token");
        let token_a = craft::automation::security::server_token(None, Some(&path)).expect("create token file");
        let token_b = craft::automation::security::generate_token().expect("new token");
        let (first_tx, first_rx) = std::sync::mpsc::channel();
        let peer = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept first");
            drop(authenticate_with(stream, &token_a));
            first_tx.send(()).expect("first connection authenticated");
            let (stream, _) = listener.accept().expect("accept after restart");
            let mut reader = authenticate_with(stream, &token_b);
            let call = request(&mut reader);
            answer(&mut reader, &call);
        });
        let options = ControlOptions { token_file: Some(path.clone()), ..ControlOptions::default() };
        let mut remote = Remote::connect_with_options(&addr, options).expect("connect");
        first_rx.recv().expect("first app authenticated");
        std::fs::write(&path, format!("{token_b}\n")).expect("rewrite token file");
        remote.client = None;
        let result = remote.call("engine.execute", json!({"command": "slide.new"}));
        peer.join().expect("peer");
        std::fs::remove_dir_all(&dir).ok();
        assert!(result.is_ok(), "{result:?}");
    }
}
