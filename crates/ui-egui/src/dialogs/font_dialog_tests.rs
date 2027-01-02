//! The font form applies all formatting in one undo step and preserves scheme colours.

use craft::automation::control::ControlRequest;
use deckcraft_engine::Session;
use deckcraft_model::RunProps;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

fn harness() -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 320.0, 80.0], "text": "Hello"})).unwrap();
    // A selected shape, not a caret: the dialog then formats the text that is already there.
    s.execute("text.exit", &json!({})).unwrap();
    let builder = Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0);
    let mut h = crate::test_harness::harness_with(s, Services::default(), builder, |_| {});
    h.run_steps(4);
    h
}

fn props(h: &Harness<'_, SlideApp>) -> RunProps {
    let st = h.state().session.active().unwrap();
    st.selected_shapes()
        .first()
        .and_then(|sh| sh.text.as_ref())
        .and_then(|t| t.paragraphs.first())
        .and_then(|p| p.runs.first())
        .unwrap()
        .props
        .clone()
}

#[test]
fn font_button_applies_bold_from_the_dialog() {
    let mut h = harness();
    let before = props(&h);
    let n = h.state().session.active().unwrap().history.undo.len();
    h.get_by_label("Font…").click();
    h.run_steps(2);
    assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "font"));
    h.get_by_role(egui::Role::Dialog).get_by_label("Bold").click_accesskit();
    h.run_steps(1);
    h.get_by_role(egui::Role::Dialog).get_by_label("OK").click();
    h.run_steps(3);
    assert!(!crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "font"));
    let after = props(&h);
    assert_eq!(after.bold, Some(true));
    assert!(after.font.as_deref().is_some_and(|family| !family.is_empty()));
    assert!(after.size.is_some_and(|size| size > 0.0));
    assert_eq!(after.italic, Some(false));
    assert_eq!(after.underline.as_deref(), Some("none"));
    assert_eq!(after.strike, Some(deckcraft_model::text::Strike::None));
    assert_eq!(after.baseline, Some(0.0));
    assert_eq!(after.caps, Some(deckcraft_model::text::Caps::None));
    assert_eq!(after.spacing, Some(0.0));
    assert_eq!(h.state().session.active().unwrap().history.undo.len(), n + 1);
    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(props(&h), before);
}

#[test]
fn ok_keeps_a_scheme_colour_that_the_colour_box_still_shows_unchanged() {
    let mut h = harness();
    h.state_mut().session.execute("format.color", &json!({"color": {"scheme": "accent2", "lumMod": 65000}})).unwrap();
    let before = props(&h);
    h.state_mut().run("format.fontDialog", json!({})).unwrap();
    h.run_steps(3);
    let ctx = h.ctx.clone();
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "bold", "value": true})).unwrap().unwrap();
    h.run_steps(1);
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
    h.run_steps(3);
    assert!(!crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "font"));
    let after = props(&h);
    assert_eq!(after.fill, before.fill);
    assert!(matches!(
        after.fill,
        Some(deckcraft_model::Fill::Solid { color: deckcraft_model::ColorRef { base: deckcraft_model::ColorBase::Scheme { .. }, .. } })
    ));
    assert_eq!(after.bold, Some(true));
    assert_ne!(after.italic, before.italic);
    assert_eq!(after.italic, Some(false));
}

#[test]
fn preset_and_system_colors_show_in_the_dialog_and_ok_keeps_them() {
    for (color, shown) in [
        (json!({"preset": "red", "lumMod": 50000}), "red"),
        (json!({"system": "windowText", "last": "#123456", "alpha": 60000}), "#123456"),
        (json!({"preset": "red", "mods": [{"op": "inv"}, {"op": "inv"}]}), "red"),
        (json!({"scheme": "accent2", "mods": [{"op": "lumOff", "val": 20000}, {"op": "lumMod", "val": 50000}]}), "accent2"),
    ] {
        let mut h = harness();
        h.state_mut().session.execute("format.fontDialog", &json!({ "color": color })).unwrap();
        let before = fill_of(&h);
        assert!(before.is_some());
        h.get_by_label("Font…").click();
        h.run_steps(2);
        assert_eq!(font_fields(&h)["color"], json!(shown));
        let ctx = h.ctx.clone();
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
        h.run_steps(3);
        assert!(!crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "font"), "status {:?}", h.state().status);
        assert_eq!(fill_of(&h), before, "{shown}");
    }
}

#[test]
fn ok_with_color_untouched_keeps_a_color_the_dialog_cannot_send_back() {
    use deckcraft_color::{ColorTransform, Rgba};
    use deckcraft_model::{ColorBase, ColorRef, Fill};
    // Names that `color_value` does not know, as an opened file can hold, and more transforms than a
    // command's `mods` list may carry.
    let unknown_preset = ColorRef { base: ColorBase::Preset { name: "notAColor".into() }, mods: vec![ColorTransform::Inv; 257] };
    let unknown_system = ColorRef { base: ColorBase::System { name: "notAColor".into(), last: Rgba::rgb(0x12, 0x34, 0x56) }, mods: vec![] };
    for color in [unknown_preset, unknown_system] {
        let mut h = harness();
        set_fill(&mut h, Fill::Solid { color });
        let before = fill_of(&h);
        h.get_by_label("Font…").click();
        h.run_steps(2);
        assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "font"));
        let ctx = h.ctx.clone();
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "bold", "value": true})).unwrap().unwrap();
        h.run_steps(1);
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
        h.run_steps(3);
        assert!(!crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "font"), "status {:?}", h.state().status);
        assert_eq!(props(&h).bold, Some(true), "status {:?}", h.state().status);
        assert_eq!(fill_of(&h), before);
    }
}

/// Escape closes the font dialog instead of leaving it open over the editing canvas (#2775).
#[test]
fn escape_closes_the_font_dialog() {
    let mut h = harness();
    h.get_by_label("Font…").click();
    h.run_steps(2);
    assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "font"));
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(!crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "font"), "Escape closes the font dialog");
}

/// Opens the font dialog over text being edited, as the reported sequence does (#2775).
fn editing_font_open() -> Harness<'static, SlideApp> {
    let mut h = harness();
    let id = h.state().session.active().unwrap().selected_shapes()[0].id;
    h.state_mut().session.execute("text.edit", &json!({"id": id.0})).unwrap();
    h.run_steps(2);
    h.state_mut().run("format.fontDialog", json!({})).unwrap();
    h.run_steps(3);
    assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "font"), "the font dialog opens");
    assert!(h.state().session.active().is_some_and(|d| d.selection.text.is_some()), "text is being edited behind it");
    h
}

fn font_open(h: &Harness<'_, SlideApp>) -> bool {
    crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "font")
}

/// An Escape through the control channel's `ui.key` over editing text (#2775).
#[test]
fn ui_key_escape_closes_the_font_dialog_over_editing_text() {
    let mut h = editing_font_open();
    let ctx = h.ctx.clone();
    let (request, _reply) = ControlRequest::new("ui.key", json!({"key": "Escape"}));
    let _ = crate::control::handle(h.state_mut(), &ctx, &request);
    for _ in 0..12 {
        h.run_steps(1);
        if !font_open(&h) {
            break;
        }
    }
    assert!(!font_open(&h), "ui.key Escape closes the font dialog over editing text");
}

/// An Escape through the control channel's `engine.key` over editing text (#2775). The lowercase
/// name is the session path's spelling, and the window-input parser takes it too.
#[test]
fn engine_key_escape_closes_the_font_dialog_over_editing_text() {
    let mut h = editing_font_open();
    let ctx = h.ctx.clone();
    let (request, _reply) = ControlRequest::new("engine.key", json!({"key": "escape"}));
    let _ = crate::control::handle(h.state_mut(), &ctx, &request);
    for _ in 0..12 {
        h.run_steps(1);
        if !font_open(&h) {
            break;
        }
    }
    assert!(!font_open(&h), "engine.key Escape closes the font dialog over editing text");
}

/// The open font dialog's fields, as the control protocol reports them.
fn font_fields(h: &Harness<'_, SlideApp>) -> serde_json::Value {
    crate::control::inspect(h.state(), &h.ctx)["dialogs"].as_array().unwrap().iter().find(|d| d["key"] == "font").unwrap()["fields"].clone()
}

/// Sets the first run's fill directly, so the test can hold a color that a command would reject.
fn set_fill(h: &mut Harness<'_, SlideApp>, fill: deckcraft_model::Fill) {
    let st = h.state_mut().session.active_mut().unwrap();
    let id = st.selection.shapes[0];
    let slide = st.selection.slide;
    let doc = std::sync::Arc::make_mut(&mut st.doc);
    let slide = std::sync::Arc::make_mut(&mut doc.slides[slide]);
    let shape = slide.shapes.iter_mut().find(|sh| sh.id == id).unwrap();
    let run = shape.text.as_mut().and_then(|t| t.paragraphs.first_mut()).and_then(|p| p.runs.first_mut()).unwrap();
    run.props.fill = Some(fill);
}

fn fill_of(h: &Harness<'_, SlideApp>) -> Option<deckcraft_model::Fill> {
    let st = h.state().session.active().unwrap();
    st.selected_shapes()
        .first()
        .and_then(|sh| sh.text.as_ref())
        .and_then(|t| t.paragraphs.first())
        .and_then(|p| p.runs.first())
        .and_then(|r| r.props.fill.clone())
}

#[test]
fn ok_without_changing_family_keeps_complex_script_typeface() {
    let mut h = harness();
    h.state_mut().session.execute("format.font", &json!({"family": "Lato", "complexScript": "Noto Sans Thai"})).unwrap();
    h.get_by_label("Font…").click();
    h.run_steps(2);
    let ctx = h.ctx.clone();
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "bold", "value": true})).unwrap().unwrap();
    h.run_steps(1);
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
    h.run_steps(3);
    assert!(!font_open(&h), "status {:?}", h.state().status);
    let after = props(&h);
    assert_eq!(after.bold, Some(true));
    assert_eq!(after.font.as_deref(), Some("Lato"));
    assert_eq!(after.font_cs.as_deref(), Some("Noto Sans Thai"));
}

#[test]
fn changing_family_in_dialog_mirrors_to_complex_script() {
    let mut h = harness();
    h.state_mut().session.execute("format.font", &json!({"family": "Lato", "complexScript": "Noto Sans Thai"})).unwrap();
    h.get_by_label("Font…").click();
    h.run_steps(2);
    let ctx = h.ctx.clone();
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": "family", "value": "Sarabun"})).unwrap().unwrap();
    h.run_steps(1);
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
    h.run_steps(3);
    assert!(!font_open(&h), "status {:?}", h.state().status);
    let after = props(&h);
    assert_eq!(after.font.as_deref(), Some("Sarabun"));
    assert_eq!(after.font_cs.as_deref(), Some("Sarabun"));
}
