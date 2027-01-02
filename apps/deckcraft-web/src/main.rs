//! DeckCraft in the browser.
//!
//! Runs the same [`deckcraft_ui_egui::SlideApp`] as the desktop app through eframe's web
//! runner (wgpu: WebGPU where available, WebGL2 otherwise). Build with `trunk build --release`
//! from this directory (output in `dist/web`).
//!
//! Differences from the desktop app:
//! - no TCP control channel (browsers can't listen on sockets);
//! - pickers, saves and drops use the framework's browser services, which read files asynchronously;
//! - Save and Export reach the framing page through `Files` when hosted, or use browser saves;
//! - preferences are not persisted.
//!
//! URL query flags: `?webgl` forces the WebGL2 backend instead of WebGPU; `?blank` starts with an
//! empty presentation instead of the sample deck; `?show` starts the slide show.
//! `?host=parent` (inside an `<iframe>`) talks to a same-origin parent page instead: it sends the
//! presentation to open and stores what DeckCraft saves (`host`), and `&author=` names the user
//! for comments. `&readonly` opens it to be viewed only (#1898); `&readonly=0` and
//! `&readonly=false` leave it writable. The flag also applies without a host. Presentation edits
//! and saves are refused; existing edits and undo history are kept. Navigation, visible Selection-pane
//! picks, existing master views, Copy, Find and ordinary slide shows still work; rehearsal is refused.
//! The status bar draws a separate "Read-only" label. Blocked engine commands are disabled in
//! command listings, the ribbon and Quick Access Toolbar. Hosted Export and Print refuse before
//! rendering or generating output bytes; unhosted browser downloads remain available as user copies.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

#[cfg(any(target_arch = "wasm32", test))]
mod api;
#[cfg(target_arch = "wasm32")]
mod host;
#[cfg(target_arch = "wasm32")]
mod presenter;
#[cfg(any(target_arch = "wasm32", test))]
mod query_flag;
#[cfg(any(target_arch = "wasm32", test))]
mod save_acks;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(target_arch = "wasm32")]
fn main() {
    web::start();
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!("deckcraft-web only runs in the browser: build it with `trunk build --release` in apps/deckcraft-web");
}
