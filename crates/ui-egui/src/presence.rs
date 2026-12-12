//! The participants panel and remote carets over the adapter's presence state.
//!
//! The data half lives in `deckcraft-collab-adapter`: a latest-wins `Presence` keyed by
//! `(actor, kind)` and each peer's `Role`. This module is the presentation half. The host fills a
//! [`PresenceView`] from that state — names from actor ids, roles from the peer, slide numbers
//! from the session keys, caret geometry from the engine's own caret lookup — and the panel and
//! the canvas only read it. Nothing here depends on the adapter, so the shared `craft-libs`
//! session contract can replace the adapter without touching this module.
//!
//! Accessibility is part of the contract, not an afterthought: the participants list is a
//! `List` of `ListItem`s, every row carries its name, role and current focus in its accessible
//! label, Tab reaches the rows, and Enter or Space asks the host to jump to that participant's
//! slide. A viewer sees why editing is off; the write gate itself stays in the adapter.

use deckcraft_geom::Point;
use egui::accesskit::Role as AccessRole;
use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Ui, WidgetInfo, pos2, vec2};

/// The task pane the participants list lives in; the host names its pane this.
pub const PANE: &str = "participants";

/// How the room looks to the user. The adapter owns the session state; this is its label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkState {
    /// Collaboration is off for this document.
    #[default]
    Off,
    Connecting,
    Synced,
    Syncing,
    /// The link is down; queued operations are kept for the reconnect.
    Offline,
    /// A fatal protocol or session error; the session needs attention.
    Error,
}

impl LinkState {
    pub fn label(self) -> &'static str {
        match self {
            LinkState::Off => "Off",
            LinkState::Connecting => "Connecting…",
            LinkState::Synced => "Synced",
            LinkState::Syncing => "Syncing…",
            LinkState::Offline => "Offline",
            LinkState::Error => "Sync error",
        }
    }

    fn color(self, faint: Color32) -> Color32 {
        match self {
            LinkState::Synced => Color32::from_rgb(0x16, 0xa3, 0x4a),
            LinkState::Connecting | LinkState::Syncing => Color32::from_rgb(0xd9, 0x77, 0x06),
            LinkState::Error => Color32::from_rgb(0xdc, 0x26, 0x26),
            LinkState::Offline | LinkState::Off => faint,
        }
    }
}

/// What a participant may do, in the panel's own words. The adapter's `Role` maps here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParticipantRole {
    Owner,
    Editor,
    Viewer,
    /// A peer the host has not named a role for yet.
    #[default]
    Participant,
}

impl ParticipantRole {
    pub fn label(self) -> &'static str {
        match self {
            ParticipantRole::Owner => "Owner",
            ParticipantRole::Editor => "Editor",
            ParticipantRole::Viewer => "Viewer",
            ParticipantRole::Participant => "Participant",
        }
    }

    /// The host's spelling (`owner`, `editor`, `viewer`, `commenter`), matching the adapter.
    pub fn from_host(role: &str) -> Self {
        match role {
            "owner" => ParticipantRole::Owner,
            "editor" => ParticipantRole::Editor,
            "viewer" | "commenter" => ParticipantRole::Viewer,
            _ => ParticipantRole::Participant,
        }
    }
}

/// One row of the participants list.
#[derive(Clone, Debug, PartialEq)]
pub struct Participant {
    /// The stable session id (`alice@example.com`); the host keys presence by it.
    pub actor: String,
    /// The short name shown in the list and on the canvas label.
    pub name: String,
    pub role: ParticipantRole,
    /// The colour the peer's presence frames and caret use.
    pub color: Color32,
    /// 1-based slide number, when the peer's slide key resolves in this document.
    pub slide: Option<usize>,
    /// What the peer is doing there: "Editing text", "2 shapes selected", …
    pub focus: Option<String>,
}

impl Participant {
    /// The accessible name of the row: who, with which role, where and doing what.
    pub fn accessible_label(&self, me: bool) -> String {
        let mut label = format!("{}{}, {}", self.name, if me { " (you)" } else { "" }, self.role.label());
        if let Some(n) = self.slide {
            label.push_str(&format!(", Slide {n}"));
        }
        if let Some(focus) = &self.focus {
            label.push_str(", ");
            label.push_str(focus);
        }
        label
    }
}

/// One remote selection frame and, for the first shape of a peer, a caret and a name label, all
/// in slide coordinates. The host builds these from the adapter's `Shapes`/`Cursor` presence.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteMark {
    pub actor: String,
    pub name: String,
    pub color: Color32,
    /// The selected shape's four corners, slide coordinates.
    pub corners: [Point; 4],
    /// The text caret, slide coordinates (top, bottom).
    pub caret: Option<(Point, Point)>,
}

/// The projection the host keeps up to date; the panel and the canvas never reach for the
/// adapter themselves.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PresenceView {
    /// False keeps the panel and the canvas marks off: single-user is unchanged.
    pub enabled: bool,
    pub status: LinkState,
    pub version: u64,
    /// False shows "View only" in the panel; the adapter still refuses the write.
    pub may_write: bool,
    /// The local participant's actor id, marked "(you)" in the list.
    pub me: Option<String>,
    pub participants: Vec<Participant>,
    pub marks: Vec<RemoteMark>,
}

/// What a row asks the host to do: show that participant's slide, near their caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusRequest {
    pub actor: String,
    pub slide: Option<usize>,
}

/// The colours the panel paints with, taken from the application's egui visuals.
struct Palette {
    text: Color32,
    dim: Color32,
    faint: Color32,
    hover: Color32,
    selected: Color32,
}

impl Palette {
    fn of(ui: &Ui) -> Self {
        let v = ui.visuals();
        let dim = v.weak_text_color();
        Palette { text: v.text_color(), dim, faint: dim.gamma_multiply(0.7), hover: v.widgets.hovered.bg_fill, selected: v.selection.bg_fill }
    }
}

/// The participants pane contents: the room's sync state, the write gate and one row per
/// participant. The caller places it in its task pane. Returns the row the user activated (Enter,
/// Space or a click), for the host to drain.
pub fn show(ui: &mut Ui, view: &PresenceView) -> Option<FocusRequest> {
    if !view.enabled {
        return None;
    }
    let p = Palette::of(ui);
    let mut request = None;
    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
        ui.painter().circle_filled(dot.center(), 4.5, view.status.color(p.faint));
        ui.label(egui::RichText::new(view.status.label()).size(12.0).color(p.dim));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new(format!("v{}", view.version)).size(11.0).color(p.faint));
        });
    });
    if !view.may_write {
        ui.add_space(4.0);
        ui.label(egui::RichText::new("View only: editing is disabled.").size(12.0).color(p.dim));
    }
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    let list = ui.vertical(|ui| {
        ui.set_width(ui.available_width());
        for peer in &view.participants {
            let me = view.me.as_deref() == Some(peer.actor.as_str());
            if row(ui, peer, me, &p) {
                request = Some(FocusRequest { actor: peer.actor.clone(), slide: peer.slide });
            }
        }
    });
    list.response.widget_info(|| WidgetInfo::labeled(AccessRole::List, true, "Participants"));
    if view.participants.len() <= 1 {
        ui.add_space(6.0);
        let note = match view.status {
            LinkState::Offline | LinkState::Error => "Nobody else is connected.",
            LinkState::Connecting => "Waiting for the session…",
            _ => "No one else has joined yet.",
        };
        ui.label(egui::RichText::new(note).size(12.0).color(p.faint));
    }
    request
}

/// One focusable row: a colour dot, the name (with "(you)"), the role, and slide/focus below.
fn row(ui: &mut Ui, peer: &Participant, me: bool, p: &Palette) -> bool {
    let detail = detail_text(peer);
    let height = if detail.is_empty() { 26.0 } else { 40.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    if resp.has_focus() || resp.hovered() {
        let fill = if resp.has_focus() { p.selected } else { p.hover };
        ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
    }
    let dot = pos2(rect.min.x + 10.0, rect.min.y + 13.0);
    ui.painter().circle_filled(dot, 4.5, peer.color);
    let name = if me { format!("{} (you)", peer.name) } else { peer.name.clone() };
    ui.painter().text(pos2(rect.min.x + 22.0, rect.min.y + 13.0), Align2::LEFT_CENTER, &name, FontId::proportional(13.0), p.text);
    ui.painter().text(pos2(rect.max.x - 6.0, rect.min.y + 13.0), Align2::RIGHT_CENTER, peer.role.label(), FontId::proportional(11.0), p.dim);
    if !detail.is_empty() {
        ui.painter().text(pos2(rect.min.x + 22.0, rect.min.y + 29.0), Align2::LEFT_CENTER, &detail, FontId::proportional(11.0), p.faint);
    }
    let label = peer.accessible_label(me);
    resp.widget_info(|| WidgetInfo::selected(AccessRole::ListItem, true, false, label.as_str()));
    let resp = resp.on_hover_text("Jump to this participant's slide");
    resp.clicked()
}

fn detail_text(peer: &Participant) -> String {
    let mut detail = String::new();
    if let Some(n) = peer.slide {
        detail.push_str(&format!("Slide {n}"));
    }
    if let Some(focus) = &peer.focus {
        if !detail.is_empty() {
            detail.push_str(" · ");
        }
        detail.push_str(focus);
    }
    detail
}

/// Paint the remote selection frames, carets and name labels over the slide. `to_screen` maps a
/// slide point to the canvas; a no-op while the projection is off.
pub fn paint(painter: &egui::Painter, view: &PresenceView, to_screen: impl Fn(Point) -> Pos2) {
    if !view.enabled {
        return;
    }
    for mark in &view.marks {
        let pts: Vec<Pos2> = mark.corners.iter().map(|q| to_screen(*q)).collect();
        painter.add(egui::Shape::closed_line(pts.clone(), Stroke::new(1.5, mark.color)));
        if let Some((a, b)) = mark.caret {
            painter.line_segment([to_screen(a), to_screen(b)], Stroke::new(2.0, mark.color));
        }
        if !mark.name.is_empty() {
            let galley = painter.layout_no_wrap(mark.name.clone(), FontId::proportional(11.0), Color32::WHITE);
            let top = pts.iter().map(|q| q.y).fold(f32::INFINITY, f32::min);
            let left = pts.iter().map(|q| q.x).fold(f32::INFINITY, f32::min);
            let at = pos2(left, top - galley.size().y - 6.0);
            let r = Rect::from_min_size(at, galley.size()).expand2(vec2(4.0, 2.0));
            painter.rect_filled(r, CornerRadius::same(3), mark.color);
            painter.galley(r.min + vec2(4.0, 2.0), galley, Color32::WHITE);
        }
    }
}
