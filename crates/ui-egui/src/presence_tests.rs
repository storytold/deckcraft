//! The participants panel and remote carets are accessibility controls, not a painted caption:
//! a labelled list of named rows, Tab focus and Enter activation, a view-only note, and a canvas
//! frame that a screen reader can be told about through the row it belongs to.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_geom::Point;
use egui::Color32;
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;

use crate::presence::{FocusRequest, LinkState, Participant, ParticipantRole, PresenceView, RemoteMark, paint, show};

struct TestState {
    view: PresenceView,
    requests: Vec<FocusRequest>,
}

fn participant(actor: &str, name: &str, role: ParticipantRole, slide: Option<usize>, focus: Option<&str>) -> Participant {
    Participant { actor: actor.into(), name: name.into(), role, color: Color32::from_rgb(0x3b, 0x82, 0xf6), slide, focus: focus.map(str::to_owned) }
}

/// A room with the local user and one peer, as the host would project it from the adapter.
fn view() -> PresenceView {
    PresenceView {
        enabled: true,
        status: LinkState::Synced,
        version: 7,
        may_write: true,
        me: Some("alice@example.com".into()),
        participants: vec![
            participant("alice@example.com", "Alice", ParticipantRole::Owner, Some(2), Some("Editing text")),
            participant("mira@example.com", "Mira", ParticipantRole::Editor, Some(3), Some("2 shapes selected")),
        ],
        marks: Vec::new(),
    }
}

fn harness(view: PresenceView) -> egui_kittest::Harness<'static, TestState> {
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(600.0, 600.0)).with_step_dt(1.0 / 60.0).build_ui_state(
        |ui, state: &mut TestState| {
            if let Some(request) = show(ui, &state.view) {
                state.requests.push(request);
            }
            paint(ui.painter(), &state.view, |p| egui::pos2(p.x as f32, p.y as f32));
        },
        TestState { view, requests: Vec::new() },
    );
    h.run_steps(3);
    h
}

/// The panel is a named list of rows; each row says who, their role and where they are, and the
/// local user is marked. A viewer is told why editing is off.
#[test]
fn the_participants_panel_is_a_named_list_of_roles_and_focus() {
    let mut v = view();
    v.may_write = false;
    let h = harness(v);

    h.get_by_role_and_label(Role::List, "Participants");
    let alice = "Alice (you), Owner, Slide 2, Editing text";
    let mira = "Mira, Editor, Slide 3, 2 shapes selected";
    h.get_by_role_and_label(Role::ListItem, alice);
    h.get_by_role_and_label(Role::ListItem, mira);
    assert_eq!(h.query_all_by_role(Role::ListItem).count(), 2, "one row per participant, no duplicates");
    h.get_by_label("View only: editing is disabled.");
}

/// Tab reaches a row, Enter activates it: the panel hands the host the peer to focus.
#[test]
fn a_participant_row_takes_keyboard_focus_and_enter_asks_to_jump_to_them() {
    let mut h = harness(view());
    let mira = "Mira, Editor, Slide 3, 2 shapes selected";
    h.get_by_role_and_label(Role::ListItem, mira).focus();
    h.run_steps(1);
    assert!(h.get_by_role_and_label(Role::ListItem, mira).is_focused(), "the row takes keyboard focus");

    h.key_press(egui::Key::Enter);
    h.run_steps(1);
    assert_eq!(
        h.state().requests.as_slice(),
        &[FocusRequest { actor: "mira@example.com".into(), slide: Some(3) }],
        "Enter asks the host to show that participant"
    );
}

/// The canvas paints a remote frame, caret and name label in the peer's colour, over the slide.
#[test]
fn the_canvas_paints_a_remote_frame_caret_and_name() {
    let color = Color32::from_rgb(0xe1, 0x4a, 0x9c);
    let mut v = view();
    v.marks.push(RemoteMark {
        actor: "mira@example.com".into(),
        name: "Mira".into(),
        color,
        corners: [Point::new(300.0, 180.0), Point::new(520.0, 180.0), Point::new(520.0, 300.0), Point::new(300.0, 300.0)],
        caret: Some((Point::new(360.0, 210.0), Point::new(360.0, 250.0))),
    });
    let h = harness(v);

    fn painted(shape: &egui::Shape, color: Color32) -> bool {
        match shape {
            egui::Shape::Path(path) => matches!(&path.stroke.color, egui::epaint::ColorMode::Solid(c) if *c == color),
            egui::Shape::Rect(rect) => rect.fill == color || rect.stroke.color == color,
            egui::Shape::LineSegment { stroke, .. } => stroke.color == color,
            egui::Shape::Vec(shapes) => shapes.iter().any(|s| painted(s, color)),
            _ => false,
        }
    }
    assert!(h.output().shapes.iter().any(|c| painted(&c.shape, color)), "the peer's frame or label is painted in their colour");
    assert!(
        h.output().shapes.iter().any(|c| matches!(&c.shape, egui::Shape::LineSegment { stroke, .. } if stroke.color == color && stroke.width == 2.0)),
        "the caret is a 2 px line in the peer's colour"
    );
}

/// With collaboration off nothing is added: the single-user screen is unchanged.
#[test]
fn an_off_presence_view_adds_no_panel() {
    let mut v = view();
    v.enabled = false;
    let h = harness(v);
    assert_eq!(h.query_all_by_role_and_label(Role::List, "Participants").count(), 0, "no participants list when the projection is off");
    assert!(h.query_all_by_label_contains("Mira").next().is_none(), "no peer row either");
}

/// The automation surface carries the room, so a control client or a browser's page API reads the
/// same participants the panel paints (the browser acceptance run drives presence through it).
#[test]
fn ui_inspect_reports_the_room_and_its_participants() {
    let mut h = crate::test_harness::harness(deckcraft_engine::Session::with_new(), crate::Services::default());
    h.state_mut().presence = view();
    h.run_steps(1);
    let v = crate::control::inspect(h.state(), &h.ctx);
    let p = &v["presence"];
    assert_eq!(p["status"], "Synced", "{p}");
    assert_eq!(p["participants"].as_array().map(Vec::len), Some(2), "the local row and the peer: {p}");
    assert_eq!(p["participants"][1]["name"], "Mira");
    assert_eq!(p["participants"][1]["role"], "Editor");
    assert_eq!(p["participants"][1]["you"], false);
    assert_eq!(p["participants"][0]["you"], true);
}
