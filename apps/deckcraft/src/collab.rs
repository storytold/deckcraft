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

use deckcraft_collab_adapter::{Host, HostFrame, LockTable, Peer, PresenceEntry, PresenceFrame, PresenceKind, Role, Session as CollabSession};
use deckcraft_engine::{DocState, Session as Engine, Target};
use deckcraft_geom::Point;
use deckcraft_ui_egui::SlideApp;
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
    /// The last value this peer published per kind, so an unchanged selection is not republished
    /// every frame.
    sent: BTreeMap<PresenceKind, Value>,
}

impl Room {
    /// Open a room on the document the application has in front of it. The host gets a copy: the
    /// single-user editor keeps editing its own engine session, which is the local surface this
    /// increment wires without intercepting commands yet.
    pub fn open(app: &SlideApp, actor: &str, name: &str) -> Result<Room, String> {
        let d = app.session.active().ok_or_else(|| "no presentation is open".to_string())?;
        let mut engine = Engine::new();
        engine.add_document(DocState::new((*d.doc).clone(), d.path.clone(), d.title()));
        let session = CollabSession::new(engine).map_err(|reject| reject.message)?;
        let local = Peer::new(actor, Role::Owner);
        let mut room = Room {
            host: Host::new(session, LockTable::new(LOCK_TTL)),
            local: local.clone(),
            roster: BTreeMap::new(),
            view: PresenceView { enabled: true, status: LinkState::Synced, may_write: true, me: Some(actor.into()), ..PresenceView::default() },
            uid: d.uid,
            now: 0,
            sent: BTreeMap::new(),
        };
        room.roster.insert(actor.into(), Member { name: name.into(), role: ParticipantRole::Owner });
        // The peer that joined is handed the state a transport would send it: the version, the
        // presence handoff and a snapshot. This local surface keeps no second replica yet.
        room.now = room.now.saturating_add(1);
        let _ = room.host.receive(&local, HostFrame::Join, room.now);
        Ok(room)
    }

    /// The document the room belongs to.
    pub fn uid(&self) -> u64 {
        self.uid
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
        let frame = PresenceFrame { entries: vec![PresenceEntry { actor: actor.into(), kind, value, at: self.now }] };
        let _ = self.host.receive(&peer, HostFrame::Presence { frame }, self.now);
    }

    /// Publish this peer's slide, selection and text caret when they changed, then rebuild the
    /// projection the panel and the canvas read. Called once per frame, before the UI pass.
    pub fn observe(&mut self, app: &SlideApp) {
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

    fn publish_local(&mut self, kind: PresenceKind, value: Value) {
        if self.sent.get(&kind) == Some(&value) {
            return;
        }
        self.sent.insert(kind, value.clone());
        self.now = self.now.saturating_add(1);
        let frame = PresenceFrame { entries: vec![PresenceEntry { actor: self.local.actor.clone(), kind, value, at: self.now }] };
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
        self.view.status = LinkState::Synced;
        self.view.me = Some(self.local.actor.clone());
        self.view.may_write = true;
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
    use super::*;
    use deckcraft_ui_egui::Services;
    use deckcraft_ui_egui::presence::PANE;
    use egui::accesskit::Role as AccessRole;
    use egui_kittest::kittest::Queryable;

    struct Panel {
        app: SlideApp,
        room: Room,
    }

    /// A real application frame with a real room: the local user, one in-process peer on slide 1
    /// with a shape selected and a caret in its text.
    fn panel() -> egui_kittest::Harness<'static, Panel> {
        let mut app = SlideApp::new(deckcraft_engine::Session::with_new(), Services::default());
        let inserted = app.session.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0]})).unwrap();
        let shape = inserted.get("id").and_then(Value::as_u64).unwrap();
        app.session.execute("edit.select", &json!({"ids": [shape]})).unwrap();
        let mut room = Room::open(&app, "me@example.com", "Me").unwrap();
        room.join("mira@example.com", "Mira", ParticipantRole::Editor);
        room.publish("mira@example.com", PresenceKind::Slide, json!(0));
        room.publish("mira@example.com", PresenceKind::Shapes, json!([shape]));
        room.publish("mira@example.com", PresenceKind::Cursor, json!({"slide": 0, "x": 240.0, "y0": 160.0, "y1": 204.0}));
        app.collab_ready = true;
        app.run("view.pane", json!({"pane": PANE})).unwrap();
        room.observe(&app);
        app.presence = room.view().clone();
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)).with_step_dt(1.0 / 60.0).build_ui_state(
            |ui, panel: &mut Panel| {
                panel.room.observe(&panel.app);
                panel.app.presence = panel.room.view().clone();
                panel.app.logic(ui.ctx());
                panel.app.ui(ui);
            },
            Panel { app, room },
        );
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
}
