//! The browser link: a `WebSocket` wrapped in the same [`Link`] the native build uses.
//!
//! The callbacks push into a queue and never call back into Rust application state, so the state
//! machine stays single-threaded and deterministic: `poll` drains the queue between frames. The
//! socket is binary (`ArrayBuffer`) because the protocol's frames are JSON bytes; a text message
//! from a relay is accepted too, so a proxy that re-encodes text does not break the session.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;
use web_sys::{BinaryType, CloseEvent, Event, MessageEvent, WebSocket};

use super::link::{Link, LinkError, LinkEvent};

/// The browser link. The closures are kept alive by the struct; dropping it detaches them.
pub struct WsLink {
    socket: WebSocket,
    events: Rc<RefCell<VecDeque<LinkEvent>>>,
    _open: Closure<dyn FnMut(Event)>,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _close: Closure<dyn FnMut(CloseEvent)>,
}

impl WsLink {
    pub fn connect(url: &str) -> Result<Self, LinkError> {
        if !url.starts_with("ws://") && !url.starts_with("wss://") {
            return Err(LinkError::Url("the browser dials ws:// and wss:// only".into()));
        }
        let socket = WebSocket::new(url).map_err(|_| LinkError::Url("the browser refused the url".into()))?;
        socket.set_binary_type(BinaryType::Arraybuffer);
        let events = Rc::new(RefCell::new(VecDeque::new()));
        let open = {
            let events = Rc::clone(&events);
            Closure::wrap(Box::new(move |_event: Event| events.borrow_mut().push_back(LinkEvent::Open)) as Box<dyn FnMut(Event)>)
        };
        let message = {
            let events = Rc::clone(&events);
            Closure::wrap(Box::new(move |event: MessageEvent| {
                let data = event.data();
                let bytes = if let Some(text) = data.as_string() {
                    text.into_bytes()
                } else if data.is_instance_of::<js_sys::ArrayBuffer>() {
                    js_sys::Uint8Array::new(&data).to_vec()
                } else {
                    return;
                };
                events.borrow_mut().push_back(LinkEvent::Bytes(bytes));
            }) as Box<dyn FnMut(MessageEvent)>)
        };
        let close = {
            let events = Rc::clone(&events);
            Closure::wrap(Box::new(move |event: CloseEvent| {
                let reason = if event.reason().is_empty() { format!("the socket closed with {}", event.code()) } else { event.reason() };
                events.borrow_mut().push_back(LinkEvent::Closed { reason });
            }) as Box<dyn FnMut(CloseEvent)>)
        };
        socket.set_onopen(Some(open.as_ref().unchecked_ref()));
        socket.set_onmessage(Some(message.as_ref().unchecked_ref()));
        socket.set_onclose(Some(close.as_ref().unchecked_ref()));
        Ok(WsLink { socket, events, _open: open, _message: message, _close: close })
    }
}

impl Link for WsLink {
    fn send(&mut self, bytes: Vec<u8>) -> Result<(), LinkError> {
        self.socket.send_with_u8_array(&bytes).map_err(|_| LinkError::Io("the socket refused the write".into()))
    }

    fn poll(&mut self) -> Option<LinkEvent> {
        self.events.borrow_mut().pop_front()
    }

    fn close(&mut self) {
        let _ = self.socket.close();
    }
}
