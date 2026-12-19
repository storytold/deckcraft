use std::{
    io::{self, BufRead, Read, Write},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use deckcraft_engine::{
    Session,
    model::{Presentation, ShapeId},
    slideshow::{ClickTarget, FrameSize, Slideshow},
};
use serde_json::{Value, json};

const MAX_REQUEST_BYTES: u64 = 64 * 1024;

pub fn serve(args: &[String]) -> Result<(), String> {
    if !args.is_empty() {
        return Err("usage: deckcraft-cli slideshow".into());
    }
    let (send, receive) = mpsc::sync_channel(8);
    // The reader owns no presentation resources. A process exiting after quit can leave the reader
    // blocked on stdin, even if the parent keeps its pipe open.
    std::thread::Builder::new()
        .name("slideshow-input".into())
        .spawn(move || {
            let mut input = io::stdin().lock();
            let mut line = Vec::new();
            loop {
                line.clear();
                let read = (&mut input).take(MAX_REQUEST_BYTES + 1).read_until(b'\n', &mut line);
                let message = match read {
                    Ok(0) => break,
                    Ok(n) if n as u64 <= MAX_REQUEST_BYTES => Ok(serde_json::from_slice::<Value>(&line)),
                    Ok(_) => Err(io::Error::new(io::ErrorKind::InvalidData, "slideshow request exceeds 64 KiB")),
                    Err(error) => Err(error),
                };
                let failed = message.is_err();
                if send.send(message).is_err() || failed {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    match run(&receive, &mut io::stdout().lock()) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

type Input = io::Result<serde_json::Result<Value>>;

struct Server {
    doc: Option<Arc<Presentation>>,
    show: Option<Slideshow>,
    interval: Duration,
    clock: Instant,
    due: Instant,
    sequence: u64,
}

impl Server {
    fn new(now: Instant) -> Self {
        Self { doc: None, show: None, interval: Duration::ZERO, clock: now, due: now, sequence: 0 }
    }

    fn advance(&mut self, now: Instant) {
        if let Some(show) = &mut self.show {
            show.advance(now.saturating_duration_since(self.clock));
        }
        self.clock = now;
    }

    fn command(&mut self, request: &Value) -> Result<Value, String> {
        let method = request.get("method").and_then(Value::as_str).ok_or("expected a method string")?;
        match method {
            "load" => {
                let path = request.get("path");
                let sample = request.get("sample").and_then(Value::as_bool) == Some(true);
                let path = match path {
                    Some(Value::String(path)) if !sample => Some(path.as_str()),
                    None if sample => None,
                    _ => return Err("load needs a path or sample:true".into()),
                };
                let mut session = Session::new();
                super::open(&mut session, path, sample)?;
                let doc = session.doc().map_err(|e| e.to_string())?.doc.clone();
                let slides = doc.slides.len();
                self.show = None;
                self.doc = Some(doc);
                return Ok(json!({"slides": slides}));
            }
            "start" => {
                let width = number(request, "width", 1920)?;
                let height = number(request, "height", 1080)?;
                let fps = number(request, "fps", 30)?;
                if !(1..=120).contains(&fps) {
                    return Err("fps must be between 1 and 120".into());
                }
                let size = FrameSize::new(width, height)?;
                let doc = self.doc.clone().ok_or("load a presentation first")?;
                self.show = Some(Slideshow::start(doc, size)?);
                self.interval = Duration::from_secs_f64(1.0 / f64::from(fps));
                self.clock = Instant::now();
                self.due = self.clock;
            }
            "stop" => self.show = None,
            "unload" => {
                self.show = None;
                self.doc = None;
            }
            "state" | "quit" => {}
            "pause" | "resume" | "next" | "previous" | "click" => {
                let show = self.show.as_mut().ok_or("start a slideshow first")?;
                match method {
                    "pause" => show.pause(),
                    "resume" => {
                        show.resume();
                        self.due = self.clock;
                    }
                    "next" => show.next(),
                    "previous" => show.previous(),
                    "click" => {
                        let target = match (request.get("shape"), request.get("x"), request.get("y")) {
                            (None, None, None) => ClickTarget::Background,
                            (Some(_), None, None) => ClickTarget::Shape(ShapeId(number(request, "shape", 0)?)),
                            (None, Some(x), Some(y)) => {
                                ClickTarget::Point(x.as_f64().ok_or("x must be a number")?, y.as_f64().ok_or("y must be a number")?)
                            }
                            _ => return Err("click accepts either shape or both x and y".into()),
                        };
                        if let Some(url) = show.click(target)? {
                            return Ok(json!({"state": show.state(), "url": url}));
                        }
                    }
                    _ => {}
                }
            }
            _ => return Err(format!("unknown slideshow method {method}")),
        }
        Ok(self.show.as_ref().map_or(Value::Null, Slideshow::state))
    }
}

fn number(request: &Value, key: &str, default: u32) -> Result<u32, String> {
    request
        .get(key)
        .map_or(Ok(default), |value| value.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| format!("{key} must be an unsigned integer")))
}

fn run(receive: &mpsc::Receiver<Input>, out: &mut impl Write) -> io::Result<()> {
    let mut server = Server::new(Instant::now());
    header(out, &json!({"type":"hello", "version":1, "pixelFormat":"rgba8-premultiplied"}))?;
    loop {
        let incoming = if server.show.as_ref().is_some_and(Slideshow::streaming) {
            receive.recv_timeout(server.due.saturating_duration_since(Instant::now()))
        } else {
            receive.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        };
        let now = Instant::now();
        match incoming {
            Ok(message) => 'request: {
                let request = match message?.map_err(|e| e.to_string()) {
                    Ok(request) => request,
                    Err(error) => {
                        header(out, &json!({"type":"reply", "id":null, "error":error}))?;
                        break 'request;
                    }
                };
                server.advance(now);
                let id = request.get("id");
                let reply = match server.command(&request) {
                    Ok(state) => json!({"type":"reply", "id":id, "result":state}),
                    Err(error) => json!({"type":"reply", "id":id, "error":error}),
                };
                header(out, &reply)?;
                if request.get("method").and_then(Value::as_str) == Some("quit") {
                    return Ok(());
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        // Check after replies too: a continuously readable control pipe must not starve frames.
        let now = Instant::now();
        if server.due > now || !server.show.as_ref().is_some_and(Slideshow::streaming) {
            continue;
        }
        server.advance(now);
        let Some(show) = server.show.as_mut() else { continue };
        let state = show.state();
        if let Some(frame) = show.frame() {
            write_frame(out, server.sequence, state, frame)?;
            server.sequence = server.sequence.saturating_add(1);
        }
        // A blocked pipe or slow render drops missed slots. Nothing queues behind it.
        server.due += server.interval;
        if server.due <= now {
            server.due = now + server.interval;
        }
    }
}

fn write_frame(out: &mut impl Write, sequence: u64, state: Value, frame: &deckcraft_engine::render::Image) -> io::Result<()> {
    header(
        out,
        &json!({
            "type": "frame", "sequence": sequence, "state": state,
            "width": frame.width, "height": frame.height, "bytes": frame.pixels.len(),
        }),
    )?;
    out.write_all(&frame.pixels)?;
    out.flush()
}

fn header(out: &mut impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    out.write_all(b"\n")?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcraft_engine::render::Image;

    #[test]
    fn binary_payload_does_not_delimit_replies() -> io::Result<()> {
        let frame = Image { width: 1, height: 1, pixels: vec![b'\n', b'{', 0, 255] };
        let mut out = Vec::new();
        write_frame(&mut out, 0, Value::Null, &frame)?;
        header(&mut out, &json!({"type":"reply", "id":"stop", "result":null}))?;
        let mut stream = io::Cursor::new(out);
        let mut text = String::new();
        stream.read_line(&mut text)?;
        let metadata: Value = serde_json::from_str(&text)?;
        let mut payload = vec![0; metadata["bytes"].as_u64().unwrap_or_default() as usize];
        stream.read_exact(&mut payload)?;
        assert_eq!(payload, frame.pixels);
        text.clear();
        stream.read_line(&mut text)?;
        let reply: Value = serde_json::from_str(&text)?;
        assert_eq!(reply["id"], "stop");
        Ok(())
    }

    #[test]
    fn reloading_drops_the_active_show_and_previous_document() -> Result<(), String> {
        let mut server = Server::new(Instant::now());
        let load = json!({"method":"load", "sample":true});
        let start = json!({"method":"start", "width":160, "height":90});
        server.command(&load)?;
        server.command(&start)?;
        server.command(&json!({"method":"pause"}))?;
        let previous = Arc::downgrade(server.doc.as_ref().ok_or("missing loaded presentation")?);
        server.command(&load)?;
        assert!(previous.upgrade().is_none());
        assert!(server.command(&json!({"method":"state"}))?.is_null());
        let state = server.command(&start)?;
        assert_eq!(state["paused"], false);
        assert!(server.command(&json!({"method":"stop"}))?.is_null());
        assert!(server.doc.is_some());
        server.command(&json!({"method":"unload"}))?;
        assert!(server.command(&start).is_err());
        Ok(())
    }

    #[test]
    fn malformed_requests_do_not_starve_frames() -> io::Result<()> {
        /// Stdout that takes a millisecond per message, so the input queue is never empty.
        struct SlowPipe(Vec<u8>);
        impl Write for SlowPipe {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.write(bytes)
            }
            fn flush(&mut self) -> io::Result<()> {
                std::thread::sleep(Duration::from_millis(1));
                Ok(())
            }
        }
        let (send, receive) = mpsc::sync_channel(8);
        let input = std::thread::spawn(move || {
            send.send(Ok(serde_json::from_str(r#"{"method":"load","sample":true}"#))).ok();
            send.send(Ok(serde_json::from_str(r#"{"method":"start","width":16,"height":9,"fps":120}"#))).ok();
            for _ in 0..100 {
                send.send(Ok(serde_json::from_str("{"))).ok();
            }
        });
        let mut out = SlowPipe(Vec::new());
        run(&receive, &mut out)?;
        input.join().map_err(|_| io::Error::other("input thread panicked"))?;
        let mut stream = io::Cursor::new(out.0);
        let (mut frames, mut text) = (0, String::new());
        while stream.read_line(&mut text)? > 0 {
            let message: Value = serde_json::from_str(&text)?;
            if message["type"] == "frame" {
                frames += 1;
                stream.read_exact(&mut vec![0; message["bytes"].as_u64().unwrap_or_default() as usize])?;
            }
            text.clear();
        }
        assert!(frames > 1, "frames kept coming between malformed requests");
        Ok(())
    }
}
