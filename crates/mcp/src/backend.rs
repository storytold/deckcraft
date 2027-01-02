//! Where MCP tool calls end up: a control-channel method call.

#[cfg(not(target_arch = "wasm32"))]
use std::net::ToSocketAddrs;

#[cfg(not(target_arch = "wasm32"))]
use craft::automation::client::{ConnectError, ControlClient};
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
/// A running DeckCraft app, reached through its authenticated loopback control port.
pub struct Remote {
    addr: String,
    token: String,
    client: Option<ControlClient>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Remote {
    /// Authenticate with `token` at `addr` (`127.0.0.1:7979`), failing fast when nothing is listening.
    pub fn connect(addr: &str, token: &str) -> std::io::Result<Self> {
        let client = Self::connect_client(addr, token)?;
        Ok(Self { addr: addr.to_string(), token: token.to_string(), client: Some(client) })
    }

    /// The control-channel address used for connections.
    pub fn addr(&self) -> &str {
        &self.addr
    }

    fn connect_client(addr: &str, token: &str) -> std::io::Result<ControlClient> {
        let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, format!("cannot resolve {addr}"));
        for address in addr.to_socket_addrs()? {
            match ControlClient::connect(address, token) {
                Ok(client) => return Ok(client),
                Err(error @ ConnectError::Refused(_)) => {
                    return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, error.to_string()));
                }
                Err(error) => last = std::io::Error::other(error.to_string()),
            }
        }
        Err(last)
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
            self.client = Some(
                Self::connect_client(&self.addr, &self.token).map_err(|error| format!("DeckCraft app at {} is not reachable: {error}", self.addr))?,
            );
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
        stream.set_read_timeout(Some(Duration::from_secs(5))).expect("read timeout");
        stream.set_write_timeout(Some(Duration::from_secs(5))).expect("write timeout");
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).expect("auth request");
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

    /// A window on loopback: a real headless session, with `rewrite` applied to each command's params.
    fn window(rewrite: fn(&mut Value)) -> (Remote, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let peer = std::thread::spawn(move || {
            let mut app = crate::Headless::new();
            app.call("engine.execute", json!({"command": "file.new"})).expect("new presentation");
            let mut reader = authenticate(listener.accept().expect("connection").0);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).expect("request or EOF") == 0 {
                    return;
                }
                let mut call: Value = serde_json::from_str(&line).expect("request JSON");
                rewrite(&mut call["params"]["params"]);
                let result = app.call(call["method"].as_str().expect("method"), call["params"].clone()).expect("command");
                writeln!(reader.get_mut(), "{}", json!({"id": call["id"], "ok": true, "result": result})).expect("reply");
            }
        });
        (Remote::connect(&addr, TOKEN).expect("connect"), peer)
    }

    fn inspect(remote: &mut Remote, args: &Value) -> (bool, String) {
        let r = crate::tools::call_tool(remote, "inspect_slide", args);
        (r.is_error, r.content[0]["text"].as_str().expect("text").to_string())
    }

    #[test]
    fn inspect_slide_reads_the_page_asked_for_from_a_window() {
        let (mut remote, peer) = window(|_| {});
        for args in [json!({}), json!({"index": 0}), json!({"master": 0}), json!({"master": 0, "layout": 1}), json!({"master": null})] {
            let (is_error, text) = inspect(&mut remote, &args);
            assert!(!is_error, "{args}: {text}");
        }
        drop(remote);
        peer.join().expect("peer");
    }

    /// #1152: an older window ignores `master` and `layout` and answers with the current slide.
    #[test]
    fn inspect_slide_refuses_another_page_than_the_one_asked_for() {
        let older: fn(&mut Value) = |p| {
            if let Some(p) = p.as_object_mut() {
                p.retain(|key, _| key != "master" && key != "layout");
            }
        };
        let other_layout: fn(&mut Value) = |p| p["layout"] = json!(2);
        for (rewrite, args) in [
            (older, json!({"master": 0})),
            (older, json!({"master": 0, "layout": 1})),
            (older, json!({"layout": 1})),
            (older, json!({"index": 0, "master": 0})),
            (other_layout, json!({"master": 0, "layout": 1})),
            (other_layout, json!({"master": 0})),
        ] {
            let (mut remote, peer) = window(rewrite);
            let (is_error, text) = inspect(&mut remote, &args);
            assert!(is_error, "{args}: {text}");
            drop(remote);
            peer.join().expect("peer");
        }
    }
}
