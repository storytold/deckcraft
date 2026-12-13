//! The in-process collaboration room and its projection to the participants pane.
//!
//! This is the wiring step after the adapter increments: the room is a real
//! [`deckcraft_collab_adapter::Host`] — an authoritative `Session` and the room's scope locks —
//! and the local user is one [`Peer`] of it. There is no socket here and no relay: a second actor
//! joins by handing frames straight to [`Host::receive`], which is exactly the seam the transport
//! will sit on. Presence travels the same [`PresenceFrame`] path a relay would pass through.
//!
//! The panel and the canvas themselves stay adapter-free (`deckcraft_ui_egui::presence`): this
//! module only keeps the [`PresenceView`] projection up to date, and the host slides it into the
//! application. The feature is off by default, so a build without `collab` is the single-user
//! editor unchanged: no room, no presence, the participants pane refused.

use std::collections::BTreeMap;

use deckcraft_collab_adapter::{
    ChangeSet, Host, HostFrame, LockTable, Op, Peer, PresenceEntry, PresenceFrame, PresenceKind, Reject, Role, Scope, Session as CollabSession,
    Snapshot, Status as LinkStatus,
};
use deckcraft_engine::{DocState, Session as Engine, Target};
use deckcraft_geom::Point;
use deckcraft_ui_egui::SlideApp;
use deckcraft_ui_egui::collab::HostSession;
use deckcraft_ui_egui::collab::adopt_document;
use deckcraft_ui_egui::collab::capture;
use deckcraft_ui_egui::presence::{LinkState, Participant, ParticipantRole, PresenceView, RemoteMark};
use egui::Color32;
use serde_json::{Value, json};

/// The colour a peer's frame, caret and label use, chosen from the actor id alone so a replica or
/// a restart shows the same colour.
const PEER_COLORS: [Color32; 6] = [
    Color32::from_rgb(0x3b, 0x82, 0xf6),
    Color32::from_rgb(0xe1, 0x4a, 0x9c),
    Color32::from_rgb(0x0f, 0x9f, 0x8f),
    Color32::from_rgb(0xd9, 0x77, 0x06),
    Color32::from_rgb(0x8b, 0x5c, 0xf6),
    Color32::from_rgb(0x16, 0xa3, 0x4a),
];

/// The lock lifetime, in logical ticks. The room has no timer of its own; the transport advances
/// `now`, and a lock is valid for this many ticks after it was taken.
const LOCK_TTL: u64 = 30;

/// One participant the room knows: the display name and the panel's role.
struct Member {
    name: String,
    role: ParticipantRole,
}

/// An in-process room: one authoritative host, the local peer, and whoever else joined by handing
/// frames straight to the host.
pub struct Room {
    host: Host,
    local: Peer,
    roster: BTreeMap<String, Member>,
    view: PresenceView,
    /// The engine document the room was opened on; a different document closes it.
    uid: u64,
    /// The transport's logical tick: presence order and lock expiry.
    now: u64,
    /// The room version the application's engine already holds. A head beyond it is a peer's edit
    /// to adopt; a head at it means the local document is the room's.
    applied: u64,
    /// The suffix that makes each set this room builds unique in the session.
    seq: u64,
    /// The last value this peer published per kind, so an unchanged selection is not republished
    /// every frame.
    sent: BTreeMap<PresenceKind, Value>,
    /// The transport's link state as the panel shows it. The socket and its reconnect live with
    /// the host; this room only reflects their status, so a build without a link stays `Synced`.
    link: LinkState,
}

impl Room {
    /// Open a room on the document the application has in front of it. The host gets a copy and
    /// the application keeps its own engine, which now captures every document-changing command
    /// into a change set (`capture_local_edits`): the room is the edit log from here on, and an
    /// edit the adapter cannot express is refused instead of silently staying local.
    pub fn open(app: &mut SlideApp, actor: &str, name: &str) -> Result<Room, String> {
        let (document, path, title, uid) = {
            let d = app.session.active().ok_or_else(|| "no presentation is open".to_string())?;
            ((*d.doc).clone(), d.path.clone(), d.title(), d.uid)
        };
        let mut engine = Engine::new();
        engine.add_document(DocState::new(document, path, title));
        let session = CollabSession::new(engine).map_err(|reject| reject.message)?;
        let local = Peer::new(actor, Role::Owner);
        let mut room = Room {
            host: Host::new(session, LockTable::new(LOCK_TTL)),
            local: local.clone(),
            roster: BTreeMap::new(),
            view: PresenceView { enabled: true, status: LinkState::Synced, may_write: true, me: Some(actor.into()), ..PresenceView::default() },
            uid,
            now: 0,
            applied: 0,
            seq: 0,
            sent: BTreeMap::new(),
            link: LinkState::Synced,
        };
        room.roster.insert(actor.into(), Member { name: name.into(), role: ParticipantRole::Owner });
        // The peer that joined is handed the state a transport would send it: the version, the
        // presence handoff and a snapshot. This local surface keeps no second replica yet.
        room.now = room.now.saturating_add(1);
        let _ = room.host.receive(&local, HostFrame::Join, room.now);
        room.applied = room.host.session().version();
        app.capture_local_edits = true;
        app.local_edits.clear();
        // The room now holds the per-actor history: the engine's stacks are cleared with every
        // adopted document, and `edit.undo`/`edit.redo` ask the room from here.
        app.room_history = true;
        app.room_undo = false;
        app.room_redo = false;
        app.history_request = None;
        Ok(room)
    }

    /// The document the room belongs to.
    pub fn uid(&self) -> u64 {
        self.uid
    }

    /// The authoritative room version the application's document holds.
    #[allow(dead_code)]
    pub fn version(&self) -> u64 {
        self.applied
    }

    /// The authoritative session, for the host's own bookkeeping.
    #[allow(dead_code)]
    pub fn session(&self) -> &CollabSession {
        self.host.session()
    }

    /// The room's current image, as a checkpoint or a newcomer would get it.
    #[allow(dead_code)]
    pub fn snapshot(&self) -> Snapshot {
        self.host.snapshot()
    }

    pub fn view(&self) -> &PresenceView {
        &self.view
    }

    /// A second actor joins in-process: a roster entry and a `Join` frame, exactly what the relay
    /// will do with the same bytes. The welcome is not replayed into a replica here. The kittest
    /// second actor is the caller today; the transport will be the next one.
    #[allow(dead_code)]
    pub fn join(&mut self, actor: &str, name: &str, role: ParticipantRole) {
        self.roster.insert(actor.into(), Member { name: name.into(), role });
        self.now = self.now.saturating_add(1);
        let peer = Peer::new(actor, adapter_role(role));
        let _ = self.host.receive(&peer, HostFrame::Join, self.now);
    }

    /// A peer publishes presence: one latest-wins batch, merged by the room. No version moves and
    /// no edit permission is needed. The kittest second actor is the caller today; the transport
    /// will be the next one.
    #[allow(dead_code)]
    pub fn publish(&mut self, actor: &str, kind: PresenceKind, value: Value) {
        let Some(member) = self.roster.get(actor) else { return };
        self.now = self.now.saturating_add(1);
        let peer = Peer::new(actor, adapter_role(member.role));
        let frame = PresenceFrame { entries: vec![PresenceEntry { actor: actor.into(), kind, value, at: self.now }], removed: Vec::new() };
        let _ = self.host.receive(&peer, HostFrame::Presence { frame }, self.now);
    }

    /// Publish this peer's slide, selection and text caret when they changed, then rebuild the
    /// projection the panel and the canvas read. Called once per frame, before the UI pass.
    ///
    /// The edit path comes first: every captured engine command is described as change set and
    /// submitted to the authoritative room, and a room version beyond the one the engine holds is
    /// a peer's edit, adopted into it. Presence is the last step because the projection reads the
    /// document the two steps settled on.
    pub fn observe(&mut self, app: &mut SlideApp) {
        if self.host.session().version() != self.applied {
            // A peer's accepted edit moved the head: it wins over anything this frame typed on the
            // older document, because those operations were authored against bytes that moved.
            self.adopt(app);
            if !app.local_edits.is_empty() {
                app.local_edits.clear();
                app.set_status("Not shared: the document changed under this edit; it was restored.");
            }
        } else {
            self.flush(app);
        }
        // The user's Undo/Redo is the room's history move, not the engine's: the request waited in
        // the app so the pending edit above could land first.
        if let Some(undo) = app.history_request.take()
            && let Err(reason) = if undo { self.undo(app) } else { self.redo(app) }
        {
            app.set_status(format!("Not undone: {reason}"));
        }
        self.sync_history(app);
        let Some(d) = app.session.active() else { return };
        let slide = d.selection.slide;
        let shapes = if d.selection.target == Target::Slides { json!(d.selection.shapes) } else { json!([]) };
        self.publish_local(PresenceKind::Slide, json!(slide));
        self.publish_local(PresenceKind::Shapes, shapes);
        let caret = d
            .selection
            .text
            .as_ref()
            .and_then(|text| deckcraft_engine::cmd::text::caret_line(d, text))
            .map(|(top, bottom)| json!({"slide": slide, "x": top.x, "y0": top.y, "y1": bottom.y}))
            .unwrap_or(Value::Null);
        self.publish_local(PresenceKind::Cursor, caret);
        self.rebuild(d);
    }

    /// Submit every engine command the UI captured since the last frame. A command the adapter's
    /// vocabulary cannot reproduce, or one the room refuses, puts the room's document back: in a
    /// room the shared model is the document, so a local-only edit is not allowed to survive.
    fn flush(&mut self, app: &mut SlideApp) {
        let edits = app.take_local_edits();
        for (index, edit) in edits.iter().enumerate() {
            // The document right after this command is the one the next command started from; the
            // engine's current document only answers for the last command in the queue.
            let after = edits.get(index + 1).map(|next| next.before.clone()).or_else(|| app.session.active().map(|d| d.doc.clone()));
            let Some(after) = after else { return };
            let ops = match capture::ops_for(edit, &edit.before, &after) {
                Ok(ops) => ops,
                Err(reason) => {
                    self.restore(app, &reason);
                    return;
                }
            };
            if ops.is_empty() {
                // No operation describes the change. If the document actually moved (geometry, a
                // fill, a run), the edit is refused; a command that only settled a selection or a
                // composition leaves it equal and needs no change set.
                if !capture::reproduces(&edit.before, &[], &after) {
                    self.restore(app, &format!("`{}` changes content the adapter cannot send yet", edit.command));
                    return;
                }
                continue;
            }
            if !capture::reproduces(&edit.before, &ops, &after) {
                self.restore(app, &format!("`{}` changes content the adapter cannot send yet", edit.command));
                return;
            }
            match self.submit(&self.local.clone(), ops) {
                Ok(version) => self.applied = version,
                Err(reject) => {
                    self.restore(app, &reject.message);
                    return;
                }
            }
        }
    }

    /// Submit one ordered set for `peer`, taking the room's structural locks for the scopes the set
    /// touches and releasing them once the answer is in. A command-class set needs no lock.
    fn submit(&mut self, peer: &Peer, ops: Vec<Op>) -> Result<u64, Reject> {
        let mut scopes: Vec<Scope> = ops.iter().filter(|op| op.class().is_structural()).map(Op::scope).collect();
        scopes.sort();
        scopes.dedup();
        for scope in &scopes {
            self.now = self.now.saturating_add(1);
            self.host.acquire(peer, scope.clone(), self.now)?;
        }
        self.seq = self.seq.saturating_add(1);
        let set = ChangeSet::new(format!("{}:{}", peer.actor, self.seq), self.host.session().version(), peer.actor.clone(), ops);
        self.now = self.now.saturating_add(1);
        let answer = self.host.receive(peer, HostFrame::Submit { set }, self.now);
        for scope in &scopes {
            self.host.release(peer, scope);
        }
        match answer.into_iter().next() {
            Some(HostFrame::Accepted { version, .. }) => Ok(version),
            Some(HostFrame::Rejected { reject }) => Err(reject),
            _ => Err(Reject::invalid("the room answered a submit with no verdict")),
        }
    }

    /// Put the room's document back after an edit the shared model cannot hold, and say why.
    fn restore(&mut self, app: &mut SlideApp, reason: &str) {
        if let Some(document) = self.host.session().document_arc() {
            adopt_document(app, &document);
        }
        app.set_status(format!("Not shared: {reason}. The document was restored."));
        self.applied = self.host.session().version();
    }

    /// Adopt a peer's accepted edits: the room head beyond the one the engine holds replaces the
    /// engine document. The engine's own undo stack is cleared with it — in a room the adapter's
    /// per-actor history is the undo stack, not the engine's.
    fn adopt(&mut self, app: &mut SlideApp) {
        if self.host.session().version() == self.applied {
            return;
        }
        if let Some(document) = self.host.session().document_arc() {
            adopt_document(app, &document);
        }
        self.applied = self.host.session().version();
    }

    /// A peer's edit, as the relay will hand it over: a roster entry and one ordered set through
    /// the host, locks included. The kittest second actor and the remote-edit cases use it.
    #[allow(dead_code)]
    pub fn edit_as(&mut self, actor: &str, ops: Vec<Op>) -> Result<u64, String> {
        let Some(member) = self.roster.get(actor) else { return Err(format!("{actor} is not in the room")) };
        let peer = Peer::new(actor, adapter_role(member.role));
        self.submit(&peer, ops).map_err(|reject| reject.message)
    }

    /// Take back the local actor's latest edit through the authoritative room. The room journals
    /// the restore and every replica applies it; this window adopts it at once. A step a peer's
    /// later change crossed is refused and the document stays where the room has it.
    pub fn undo(&mut self, app: &mut SlideApp) -> Result<u64, String> {
        self.history_move(app, true)
    }

    /// Replay the local actor's step their latest undo took back.
    pub fn redo(&mut self, app: &mut SlideApp) -> Result<u64, String> {
        self.history_move(app, false)
    }

    fn history_move(&mut self, app: &mut SlideApp, undo: bool) -> Result<u64, String> {
        let answers = if undo { self.host.undo(&self.local) } else { self.host.redo(&self.local) };
        let mut version = None;
        for answer in answers {
            match answer {
                HostFrame::Apply { version: applied, .. } => version = Some(applied),
                HostFrame::Rejected { reject } => {
                    self.sync_history(app);
                    return Err(reject.message);
                }
                _ => {}
            }
        }
        let Some(version) = version else { return Err("the room answered a history move with no set".into()) };
        self.adopt(app);
        self.sync_history(app);
        Ok(version)
    }

    /// Publish whether this actor's room history has a step each way, for the ribbon's rows.
    fn sync_history(&self, app: &mut SlideApp) {
        app.room_undo = self.host.can_undo(&self.local.actor);
        app.room_redo = self.host.can_redo(&self.local.actor);
    }

    fn publish_local(&mut self, kind: PresenceKind, value: Value) {
        if self.sent.get(&kind) == Some(&value) {
            return;
        }
        self.sent.insert(kind, value.clone());
        self.now = self.now.saturating_add(1);
        let frame =
            PresenceFrame { entries: vec![PresenceEntry { actor: self.local.actor.clone(), kind, value, at: self.now }], removed: Vec::new() };
        let _ = self.host.receive(&self.local.clone(), HostFrame::Presence { frame }, self.now);
    }

    /// Rebuild the panel rows and the remote marks from the room's current presence and the
    /// application's document.
    fn rebuild(&mut self, d: &DocState) {
        let slide = d.selection.slide;
        let mut participants = Vec::with_capacity(self.roster.len());
        let (me_name, me_role) = self
            .roster
            .get(&self.local.actor)
            .map(|member| (member.name.clone(), member.role))
            .unwrap_or_else(|| ("Me".into(), ParticipantRole::Owner));
        participants.push(Participant {
            actor: self.local.actor.clone(),
            name: me_name,
            role: me_role,
            color: color_for(&self.local.actor),
            slide: Some(slide + 1),
            focus: local_focus(d),
        });
        let mut marks = Vec::new();
        let presence = self.host.session().presence();
        for (actor, member) in &self.roster {
            if actor == &self.local.actor {
                continue;
            }
            let peer_slide = presence.get(actor, PresenceKind::Slide).and_then(|entry| entry.value.as_u64()).map(|v| v as usize);
            let shape_ids: Vec<u32> = presence
                .get(actor, PresenceKind::Shapes)
                .and_then(|entry| entry.value.as_array())
                .map(|ids| ids.iter().filter_map(|id| id.as_u64().and_then(|id| u32::try_from(id).ok())).collect())
                .unwrap_or_default();
            let cursor = presence.get(actor, PresenceKind::Cursor).and_then(|entry| entry.value.as_object()).and_then(cursor_of);
            let focus = if cursor.is_some() {
                Some("Editing text".to_string())
            } else if shape_ids.is_empty() {
                None
            } else {
                Some(shape_focus(shape_ids.len()))
            };
            participants.push(Participant {
                actor: actor.clone(),
                name: member.name.clone(),
                role: member.role,
                color: color_for(actor),
                slide: peer_slide.map(|s| s + 1),
                focus,
            });
            // A mark is only meaningful over the slide the local user is looking at.
            if d.selection.target != Target::Slides || peer_slide != Some(slide) {
                continue;
            }
            let caret = cursor.filter(|(on, _, _, _)| *on == slide).map(|(_, x, y0, y1)| (Point::new(x, y0), Point::new(x, y1)));
            let bounds = shape_ids.iter().find_map(|id| find_on_slide(d, slide, *id));
            let corners =
                bounds.map(|b| [Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)]).or_else(|| {
                    caret.map(|(top, bottom)| {
                        let x = top.x;
                        [Point::new(x - 1.0, top.y), Point::new(x + 1.0, top.y), Point::new(x + 1.0, bottom.y), Point::new(x - 1.0, bottom.y)]
                    })
                });
            if let Some(corners) = corners {
                marks.push(RemoteMark { actor: actor.clone(), name: member.name.clone(), color: color_for(actor), corners, caret });
            }
        }
        self.view.participants = participants;
        self.view.marks = marks;
        self.view.version = self.host.session().version();
        self.view.enabled = true;
        self.view.status = self.link;
        self.view.me = Some(self.local.actor.clone());
        self.view.may_write = true;
    }

    /// Reflect the transport's state in the participants pane and the status line. The host owns
    /// the socket; this is the one call the link makes when the connection changes. The app's
    /// socket wiring is the next step, so today only the tests call it.
    #[allow(dead_code)]
    pub fn set_link_status(&mut self, status: &LinkStatus) {
        self.link = link_state(status);
    }

    /// The panel's current link state.
    #[allow(dead_code)]
    pub fn link_state(&self) -> LinkState {
        self.link
    }
}

/// The host bridge's session from the desktop environment. The cabinet's desktop wrapper passes
/// the same object the iframe receives in `deckcraft:session`; a plain launch has none. This stays
/// in the desktop app: the web shell hears the same message from its parent page instead.
#[cfg(not(target_arch = "wasm32"))]
pub fn env_session() -> Option<HostSession> {
    let raw = std::env::var("DECKCRAFT_COLLAB_SESSION").ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    HostSession::parse(&value).ok()
}

/// The transport's link status in the panel's own vocabulary. A fatal error and a reconnect both
/// leave the room readable; only `Off` means collaboration is not on for this document.
fn link_state(status: &LinkStatus) -> LinkState {
    match status {
        LinkStatus::Connecting => LinkState::Connecting,
        LinkStatus::Synced => LinkState::Synced,
        LinkStatus::Syncing => LinkState::Syncing,
        LinkStatus::Offline { .. } => LinkState::Offline,
        LinkStatus::Error { .. } => LinkState::Error,
        LinkStatus::Closed => LinkState::Off,
    }
}

/// The adapter's role for a panel role. `Participant` is a peer the host has not settled yet; it
/// is treated as an editor while it is in the roster.
fn adapter_role(role: ParticipantRole) -> Role {
    match role {
        ParticipantRole::Owner => Role::Owner,
        ParticipantRole::Viewer => Role::Viewer,
        ParticipantRole::Editor | ParticipantRole::Participant => Role::Editor,
    }
}

/// A peer's caret presence: the slide it is on and the caret line in slide coordinates.
fn cursor_of(value: &serde_json::Map<String, Value>) -> Option<(usize, f64, f64, f64)> {
    Some((value.get("slide")?.as_u64()? as usize, value.get("x")?.as_f64()?, value.get("y0")?.as_f64()?, value.get("y1")?.as_f64()?))
}

/// The selected shape's bounds on one slide, groups included. Rotation is folded into the
/// axis-aligned bounds, which is what the frame draws.
fn find_on_slide(d: &DocState, slide: usize, id: u32) -> Option<deckcraft_geom::Rect> {
    deckcraft_model::find_shape(&d.doc.slides.get(slide)?.shapes, deckcraft_model::ShapeId(id))?.xfrm.map(|xfrm| xfrm.bounds())
}

fn shape_focus(n: usize) -> String {
    if n == 1 { "1 shape selected".into() } else { format!("{n} shapes selected") }
}

fn local_focus(d: &DocState) -> Option<String> {
    if d.selection.target != Target::Slides {
        return None;
    }
    if d.selection.text.is_some() {
        return Some("Editing text".into());
    }
    (!d.selection.shapes.is_empty()).then(|| shape_focus(d.selection.shapes.len()))
}

/// FNV-1a over the actor id, so a peer's colour is a property of who they are.
fn color_for(actor: &str) -> Color32 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in actor.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    PEER_COLORS[(hash % PEER_COLORS.len() as u64) as usize]
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use deckcraft_collab_adapter::Status as LinkStatus;
    use deckcraft_ui_egui::Platform;
    use deckcraft_ui_egui::presence::PANE;
    use egui::accesskit::Role as AccessRole;
    use egui_kittest::kittest::Queryable;

    /// The production window on a bare context: in-memory settings, scripted files, no agent link.
    /// The engine session is replaced with a new presentation after the shell is installed.
    fn test_app(ctx: &egui::Context) -> SlideApp {
        let host = craft::host::Host::builder(craft::host::AppInfo { id: "deckcraft", name: "DeckCraft", version: "test" })
            .files(Arc::new(craft::host::ScriptedFiles::new()))
            .build();
        let platform = Platform {
            install: craft::ui::runtime::InstallSpec::new(Default::default(), Arc::new(craft::window::system::SystemWindows))
                .app_id("deckcraft")
                .clipboard(craft::platform::clipboard::Clipboard::new(craft::platform::clipboard::MemoryClipboard::default())),
            host,
            settings: craft::settings::Location::Memory,
            intake: None,
            audio_out: None,
            control: None,
            frame: craft::window::policy::Frame::Native,
            at_exit: None,
        };
        let mut app = SlideApp::new(ctx, platform).expect("test window");
        app.session = deckcraft_engine::Session::with_new();
        app
    }

    struct Panel {
        app: SlideApp,
        room: Room,
    }

    impl eframe::App for Panel {
        fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
            self.room.observe(&mut self.app);
            self.app.presence = self.room.view().clone();
            self.app.logic(ctx);
        }

        fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
            self.app.ui(ui);
        }
    }

    /// A real application frame with a real room: the local user, one in-process peer on slide 1
    /// with a shape selected and a caret in its text.
    fn panel() -> egui_kittest::Harness<'static, Panel> {
        panel_with(LinkStatus::Synced)
    }

    /// The same frame with the link in `status`, as the transport reports it.
    fn panel_with(status: LinkStatus) -> egui_kittest::Harness<'static, Panel> {
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)).with_step_dt(1.0 / 60.0).build_eframe(move |cc| {
            let mut app = test_app(&cc.egui_ctx);
            let inserted = app.session.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0]})).unwrap();
            let shape = inserted.get("id").and_then(Value::as_u64).unwrap();
            app.session.execute("edit.select", &json!({"ids": [shape]})).unwrap();
            let mut room = Room::open(&mut app, "me@example.com", "Me").unwrap();
            room.set_link_status(&status);
            room.join("mira@example.com", "Mira", ParticipantRole::Editor);
            room.publish("mira@example.com", PresenceKind::Slide, json!(0));
            room.publish("mira@example.com", PresenceKind::Shapes, json!([shape]));
            room.publish("mira@example.com", PresenceKind::Cursor, json!({"slide": 0, "x": 240.0, "y0": 160.0, "y1": 204.0}));
            app.collab_ready = true;
            app.run("view.pane", json!({"pane": PANE})).unwrap();
            room.observe(&mut app);
            app.presence = room.view().clone();
            Panel { app, room }
        });
        h.run_steps(3);
        h
    }

    /// The participants pane is the real task pane, and it lists the room: the local user and the
    /// in-process peer, with role, slide and focus.
    #[test]
    fn the_participants_pane_lists_the_second_actor() {
        let h = panel();
        h.get_by_role_and_label(AccessRole::List, "Participants");
        h.get_by_role_and_label(AccessRole::ListItem, "Mira, Editor, Slide 1, Editing text");
        h.get_by_role_and_label(AccessRole::ListItem, "Me (you), Owner, Slide 1, 1 shape selected");
        assert!(h.query_all_by_label_contains("Me (you)").next().is_some(), "the local user's row is there once");
        assert!(h.query_all_by_label_contains("Mira").count() >= 1, "the peer is listed");
    }

    /// The transport's link state reaches the participants pane: a dropped socket is shown as
    /// Offline, and a fatal error as the sync error, without changing the room's document.
    #[test]
    fn the_participants_pane_shows_the_transport_status() {
        let offline = panel_with(LinkStatus::Offline { reason: "the socket dropped".into(), retry_at: 500, attempt: 1 });
        assert!(offline.query_all_by_label_contains("Offline").next().is_some(), "the panel says Offline");
        let error = panel_with(LinkStatus::Error { message: "the token expired".into(), retryable: false });
        assert!(error.query_all_by_label_contains("Sync error").next().is_some(), "the panel says Sync error");
    }

    /// The canvas paints the peer's caret line in their colour, over the real slide.
    #[test]
    fn the_canvas_paints_the_second_actor_caret() {
        let h = panel();
        let color = h.state().room.view().marks.first().expect("a remote mark").color;
        assert!(
            h.output().shapes.iter().any(|c| matches!(
                &c.shape,
                egui::Shape::LineSegment { stroke, .. } if stroke.color == color && stroke.width == 2.0
            )),
            "the peer's caret is a 2 px line in their colour"
        );
    }

    /// Every document-changing engine command the application runs is submitted to the room, and
    /// the room's document is the application's: the edit path, not a copy of it.
    fn typing_app() -> (SlideApp, Room, u64) {
        let mut app = test_app(&egui::Context::default());
        let inserted = app.session.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0], "text": "Hello"})).unwrap();
        let shape = inserted.get("id").and_then(Value::as_u64).unwrap();
        let room = Room::open(&mut app, "me@example.com", "Me").unwrap();
        (app, room, shape)
    }

    fn app_document(app: &SlideApp) -> Value {
        json!(&*app.session.active().expect("a document").doc)
    }

    fn room_document(room: &Room) -> Value {
        json!(room.session().document().expect("a document"))
    }

    fn body_text(app: &SlideApp, shape: u64) -> String {
        let doc = app.session.active().expect("a document");
        let shape = deckcraft_model::find_shape(&doc.doc.slides[0].shapes, deckcraft_model::ShapeId(shape as u32)).expect("shape");
        shape.text.as_ref().map(deckcraft_model::TextBody::text).unwrap_or_default()
    }

    #[test]
    fn a_typed_character_becomes_one_change_set() {
        let (mut app, mut room, shape) = typing_app();
        app.run("text.edit", json!({"id": shape, "at": [0, 5]})).unwrap();
        app.run("text.insert", json!({"text": "!"})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1, "one typed character, one accepted set");
        assert_eq!(app_document(&app), room_document(&room), "the application holds the room's document");
        assert_eq!(body_text(&app, shape), "Hello!");
    }

    /// Undo is the room's per-actor history, not the engine's: the local actor's last step goes
    /// back while a peer's later edit stays, and redo replays the step through the same room.
    #[test]
    fn undo_takes_back_only_the_local_actors_step() {
        let (mut app, mut room, shape) = typing_app();
        room.join("mira@example.com", "Mira", ParticipantRole::Editor);
        app.run("text.edit", json!({"id": shape, "at": [0, 5]})).unwrap();
        app.run("text.insert", json!({"text": "!"})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1);
        let slide = app.session.active().expect("a document").doc.slides[0].id.0;
        room.edit_as("mira@example.com", vec![Op::Notes { slide: deckcraft_collab_adapter::SlideKey(slide), text: "Mira's notes".into() }])
            .expect("the peer's notes land");
        room.observe(&mut app);
        assert_eq!(body_text(&app, shape), "Hello!", "the peer's edit is adopted");

        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(body_text(&app, shape), "Hello!", "the request waits for the room");
        room.observe(&mut app);
        assert_eq!(body_text(&app, shape), "Hello", "only the local actor's step is taken back");
        assert_eq!(notes_text(&app_document(&app)), "Mira's notes", "the peer's later edit stands");
        assert_eq!(app_document(&app), room_document(&room), "the window holds the room's document");
        assert!(!app.room_undo, "the local actor's history is spent");
        assert!(app.room_redo, "the taken-back step can be replayed");

        app.run("edit.redo", json!({})).unwrap();
        room.observe(&mut app);
        assert_eq!(body_text(&app, shape), "Hello!", "redo replays the step through the room");
        assert_eq!(notes_text(&app_document(&app)), "Mira's notes");
        assert_eq!(app_document(&app), room_document(&room));
    }

    #[test]
    fn a_local_shape_insert_is_shared() {
        let (mut app, mut room, _) = typing_app();
        let before = app.session.active().expect("a document").doc.slides[0].shapes.len();
        app.run("shape.insert", json!({"preset": "ellipse", "rect": [400.0, 80.0, 120.0, 100.0]})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1);
        assert_eq!(app_document(&app), room_document(&room));
        let shapes = app_document(&app)["slides"][0]["shapes"].as_array().unwrap().len();
        assert_eq!(shapes, before + 1, "the ellipse is in the shared document");
    }

    #[test]
    fn a_local_slide_insert_is_shared() {
        let (mut app, mut room, _) = typing_app();
        app.run("slide.new", json!({"layout": "blank", "at": 1})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1);
        assert_eq!(app_document(&app), room_document(&room));
        assert_eq!(app_document(&app)["slides"].as_array().unwrap().len(), 2);
    }

    /// The top-level shape with `id`, as it appears in the serialised document.
    fn shape_at(document: &serde_json::Value, shape: u64) -> Option<&serde_json::Value> {
        document["slides"][0]["shapes"].as_array()?.iter().find(|s| s["id"].as_u64() == Some(shape))
    }

    /// A shape move is an absolute box step: both documents hold the moved shape and agree.
    fn shape_box(document: &serde_json::Value, shape: u64) -> Option<[f64; 4]> {
        let xfrm = &shape_at(document, shape)?["xfrm"];
        let n = |key: &str| xfrm[key].as_f64();
        Some([n("x")?, n("y")?, n("w")?, n("h")?])
    }

    #[test]
    fn a_local_shape_move_is_shared() {
        let (mut app, mut room, shape) = typing_app();
        let before = shape_box(&app_document(&app), shape).expect("the shape has a box");
        app.run("shape.move", json!({"ids": [shape], "dx": 40.0, "dy": 10.0})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1, "one move, one accepted set");
        assert_eq!(app_document(&app), room_document(&room), "the room's document is the application's");
        let after = shape_box(&room_document(&room), shape).expect("the shape still has a box");
        assert_eq!(after[0], before[0] + 40.0, "the box moved by the command's delta");
        assert_eq!(after[1], before[1] + 10.0);
    }

    /// A resize reaches the room as the final box; clamped values stay identical on both sides.
    #[test]
    fn a_local_shape_resize_is_shared() {
        let (mut app, mut room, shape) = typing_app();
        app.run("shape.resize", json!({"ids": [shape], "w": 260.0})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1);
        assert_eq!(app_document(&app), room_document(&room));
        assert_eq!(shape_box(&room_document(&room), shape).expect("a box")[2], 260.0);
    }

    /// A solid fill travels as one value, and clearing it again keeps the documents equal.
    #[test]
    fn a_local_solid_fill_is_shared() {
        let (mut app, mut room, shape) = typing_app();
        app.run("shape.fill", json!({"ids": [shape], "color": "#00A000"})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1);
        assert_eq!(app_document(&app), room_document(&room));
        let document = room_document(&room);
        let fill = shape_at(&document, shape).expect("the shape")["fill"].clone();
        assert_eq!(fill["kind"], "solid", "the shape carries the solid fill: {fill}");

        app.run("shape.fill", json!({"ids": [shape], "none": true})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 2);
        assert_eq!(app_document(&app), room_document(&room), "the explicit no-fill also travels");
    }

    /// Rotation and flips travel as one step: the flip mirrors the rotation, so the replica flips
    /// first and then writes the absolute angle. Both documents stay byte-identical.
    #[test]
    fn a_local_rotation_and_flip_are_shared() {
        let (mut app, mut room, shape) = typing_app();
        app.run("shape.rotate", json!({"ids": [shape], "deg": 30.0})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1, "one rotation, one accepted set");
        assert_eq!(app_document(&app), room_document(&room));
        let rotated = shape_at(&room_document(&room), shape).expect("the shape")["xfrm"].clone();
        assert_eq!(rotated["rot"], json!(30.0), "the angle is in the room: {rotated}");

        app.run("shape.flip", json!({"ids": [shape], "axis": "vertical"})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 2, "one flip, one accepted set");
        assert_eq!(app_document(&app), room_document(&room));
        let flipped = shape_at(&room_document(&room), shape).expect("the shape")["xfrm"].clone();
        assert_eq!(flipped["flipV"], json!(true), "the flip is in the room: {flipped}");
        assert_eq!(flipped["rot"], json!(330.0), "a flip mirrors the angle, exactly as the engine does");
    }

    /// A gradient fill travels as the model value and comes back through the engine's own command.
    #[test]
    fn a_local_gradient_fill_is_shared() {
        let (mut app, mut room, shape) = typing_app();
        app.run("shape.fill", json!({"ids": [shape], "gradient": {"stops": [[0.0, "#ff0000"], [1.0, "#0000ff"]], "angle": 45.0}})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1, "one gradient, one accepted set");
        assert_eq!(app_document(&app), room_document(&room));
        let fill = shape_at(&room_document(&room), shape).expect("the shape")["fill"].clone();
        assert_eq!(fill["kind"], "gradient", "the room holds the gradient: {fill}");
    }

    /// An outline travels as the model `Line`: colour, width, dash and arrowheads.
    #[test]
    fn a_local_outline_is_shared() {
        let (mut app, mut room, shape) = typing_app();
        app.run("shape.line", json!({"ids": [shape], "color": "#123456", "width": 2.5, "dash": "dash", "head": "triangle"})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1, "one outline, one accepted set");
        assert_eq!(app_document(&app), room_document(&room));
        let line = shape_at(&room_document(&room), shape).expect("the shape")["line"].clone();
        assert_eq!(line["width"], json!(2.5), "the width is in the room: {line}");
        assert_eq!(line["dash"]["name"], "dash");
        assert_eq!(line["head"]["kind"], "triangle");
    }

    /// A shadow and a glow travel field by field; the room's document is the application's.
    #[test]
    fn local_effects_are_shared() {
        let (mut app, mut room, shape) = typing_app();
        app.run("shape.effects", json!({"ids": [shape], "shadow": "outer", "glow": {"color": "#00A000", "radius": 12.0}})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1, "one effects step, one accepted set");
        assert_eq!(app_document(&app), room_document(&room));
        let effects = shape_at(&room_document(&room), shape).expect("the shape")["effects"].clone();
        assert!(effects["outerShadow"].is_object(), "the shadow is in the room: {effects}");
        assert_eq!(effects["glow"]["radius"], json!(12.0));
    }

    /// A picture fill is outside the vocabulary: its media is local to one document. The edit is
    /// refused and the room's document comes back.
    #[test]
    fn a_picture_fill_is_refused_and_restored() {
        let (mut app, mut room, shape) = typing_app();
        app.run(
            "shape.fill",
            json!({"ids": [shape], "picture": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="}),
        )
        .unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 0, "nothing entered the room");
        assert_eq!(app_document(&app), room_document(&room), "the local document was restored");
    }

    /// The slide canvas size is one step; masters and layouts stretch by the same command on both
    /// replicas, so the documents agree byte for byte.
    #[test]
    fn a_local_slide_size_is_shared() {
        let (mut app, mut room, _) = typing_app();
        app.run("design.slideSize", json!({"w": 1280.0, "h": 720.0, "scale": "none"})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1, "one canvas resize, one accepted set");
        assert_eq!(app_document(&app), room_document(&room));
        assert_eq!(room.session().document().expect("a document").slide_size.width, 1280.0);
    }

    /// Speaker notes are text the room carries like any other body.
    fn notes_text(document: &serde_json::Value) -> String {
        let body = &document["slides"][0]["notes"];
        body["paragraphs"]
            .as_array()
            .map(|paragraphs| {
                paragraphs
                    .iter()
                    .map(|p| p["runs"].as_array().map(|runs| runs.iter().filter_map(|r| r["text"].as_str()).collect::<String>()).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default()
    }

    #[test]
    fn local_speaker_notes_are_shared() {
        let (mut app, mut room, _) = typing_app();
        app.run("slide.notes", json!({"index": 0, "text": "Welcome\nSay it clearly"})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1);
        assert_eq!(app_document(&app), room_document(&room));
        assert_eq!(notes_text(&room_document(&room)), "Welcome\nSay it clearly");
    }

    /// A reflection is still outside the adapter's vocabulary: the edit must not survive locally
    /// while the room stays behind. It is refused and the room's document comes back.
    #[test]
    fn an_edit_the_adapter_cannot_send_is_refused_and_restored() {
        let (mut app, mut room, shape) = typing_app();
        app.session.execute("edit.select", &json!({"ids": [shape]})).unwrap();
        app.run("shape.effects", json!({"reflection": "full"})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 0, "nothing entered the room");
        assert_eq!(app_document(&app), room_document(&room), "the local document was restored");
        let status = app.status.as_ref().expect("a status note").0.clone();
        assert!(status.starts_with("Not shared:"), "the refusal is explained: {status}");
    }

    /// A peer's accepted edit is adopted into the application's engine, not only into the room.
    #[test]
    fn a_remote_edit_is_adopted_into_the_engine() {
        let (mut app, mut room, shape) = typing_app();
        room.join("mira@example.com", "Mira", ParticipantRole::Editor);
        let slide = app.session.active().unwrap().doc.slides[0].id;
        let key = deckcraft_collab_adapter::ShapeKey::new(slide, deckcraft_model::ShapeId(shape as u32));
        room.edit_as("mira@example.com", vec![Op::TextInsert { shape: key, at: 5, text: " from Mira".into() }]).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1);
        assert_eq!(app_document(&app), room_document(&room));
        assert_eq!(body_text(&app, shape), "Hello from Mira");
    }

    /// Replaying the room's journal onto its base reaches the same document the application holds:
    /// the captured sets are a complete, ordered record of the edits.
    #[test]
    fn replaying_the_captured_journal_reaches_the_same_document() {
        let (mut app, mut room, _) = typing_app();
        app.run("shape.insert", json!({"preset": "ellipse", "rect": [400.0, 80.0, 120.0, 100.0]})).unwrap();
        room.observe(&mut app);
        app.run("slide.new", json!({"layout": "blank", "at": 1})).unwrap();
        room.observe(&mut app);
        let restored = CollabSession::restore(room.snapshot()).expect("the journal replays");
        assert_eq!(restored.version(), room.version());
        assert_eq!(json!(restored.document()), room_document(&room));
        assert_eq!(room_document(&room), app_document(&app));
    }

    /// The frame loop is the client: a command run between frames is captured and submitted by the
    /// next `observe`, with the panel and carets still up.
    #[test]
    fn a_frame_submits_the_captured_edit() {
        let mut h = panel();
        h.state_mut().app.run("shape.insert", json!({"preset": "ellipse", "rect": [560.0, 300.0, 80.0, 60.0]})).unwrap();
        h.run_steps(2);
        assert_eq!(h.state().room.version(), 1);
        h.get_by_role_and_label(AccessRole::List, "Participants");
    }

    /// The runs of a shape's first paragraph, for the formatting assertions.
    fn runs_of(app: &SlideApp, shape: u64) -> Vec<deckcraft_model::Run> {
        let doc = app.session.active().expect("a document");
        let shape = deckcraft_model::find_shape(&doc.doc.slides[0].shapes, deckcraft_model::ShapeId(shape as u32)).expect("shape");
        shape.text.as_ref().expect("text").paragraphs[0].runs.clone()
    }

    /// Run formatting over a span travels as one `TextFormat` step: the bolded word is in the room's
    /// document and the application's, never kept local and never refused.
    #[test]
    fn a_formatted_span_is_shared() {
        let (mut app, mut room, shape) = typing_app();
        app.run("text.edit", json!({"id": shape, "at": [0, 0]})).unwrap();
        app.run("text.select", json!({"anchor": [0, 0], "caret": [0, 3]})).unwrap();
        app.run("format.bold", json!({"on": true})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1, "one formatting step, one accepted set");
        assert_eq!(app_document(&app), room_document(&room), "the room's document is the application's");
        let runs = runs_of(&app, shape);
        assert_eq!(runs.iter().map(|r| r.text.as_str()).collect::<String>(), "Hello");
        assert_eq!(runs[0].text, "Hel");
        assert_eq!(runs[0].props.bold, Some(true), "the first word is bold");
        assert_eq!(runs.last().expect("a run").props.bold, None, "the rest is untouched");
    }

    /// A colour over the last word reaches the paragraph end mark, which `ed::format` formats with
    /// the runs: the capture ends the span at the paragraph offset so the replica's end mark
    /// matches, and the solid colour survives the `RunFormat` string round-trip.
    #[test]
    fn a_coloured_span_reaches_the_paragraph_end() {
        let (mut app, mut room, shape) = typing_app();
        app.run("text.edit", json!({"id": shape, "at": [0, 0]})).unwrap();
        app.run("text.select", json!({"anchor": [0, 2], "caret": [0, 5]})).unwrap();
        app.run("format.color", json!({"color": "#C00000"})).unwrap();
        room.observe(&mut app);
        assert_eq!(room.version(), 1, "one colour step, one accepted set");
        assert_eq!(app_document(&app), room_document(&room), "the end mark travels with the runs");
        let runs = runs_of(&app, shape);
        let coloured = runs.last().expect("a run");
        assert_eq!(coloured.text, "llo");
        assert_eq!(
            coloured.props.fill,
            Some(deckcraft_model::Fill::solid(deckcraft_model::ColorRef::rgb(deckcraft_model::Rgba::rgb(0xC0, 0x00, 0x00))))
        );
    }
}
