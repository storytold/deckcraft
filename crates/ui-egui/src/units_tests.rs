//! Measurement units (#1326): with centimetres chosen in Preferences, the Format pane, the ribbon
//! and the Slide Size dialog show and take centimetres, and the deck keeps its sizes in points.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use serde_json::json;

use crate::{Services, SlideApp};
use deckcraft_engine::Session;
use deckcraft_geom::Unit;

fn harness(session: Session) -> Harness<'static, SlideApp> {
    crate::test_harness::harness(session, Services::default())
}

/// A blank slide with one 2" x 1.5" rectangle at (1", 0.5"), selected.
fn app_with_shape(units: Unit) -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [72.0, 36.0, 144.0, 108.0]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    s.prefs.units = units;
    harness(s)
}

fn text_values(h: &Harness<'_, SlideApp>) -> Vec<String> {
    h.query_all_by_role(Role::SpinButton).filter_map(|n| n.value()).collect()
}

fn shown_number(h: &Harness<'_, SlideApp>, name: &str) -> f64 {
    h.get_by_role_and_label(Role::SpinButton, name).accesskit_node().numeric_value().unwrap()
}

fn dialog_method(h: &mut Harness<'_, SlideApp>, method: &str, params: serde_json::Value) -> serde_json::Value {
    let ctx = h.ctx.clone();
    crate::dialogs::control(h.state_mut(), &ctx, method, &params).unwrap().unwrap()
}

fn dialog_fields(h: &Harness<'_, SlideApp>, key: &str) -> serde_json::Value {
    crate::control::inspect(h.state(), &h.ctx)["dialogs"].as_array().unwrap().iter().find(|d| d["key"] == key).unwrap()["fields"].clone()
}

fn selected_xfrm(app: &SlideApp) -> deckcraft_geom::Xfrm {
    let st = app.session.active().unwrap();
    let sh = st.shape(*st.selection.shapes.first().unwrap()).unwrap();
    deckcraft_engine::cmd::xfrm_of(&st.doc, &st.selection, sh)
}

#[test]
fn the_format_pane_shows_and_takes_centimetres() {
    let mut h = app_with_shape(Unit::Centimeters);
    let app = h.state_mut();
    app.ui.pane = Some("format".into());
    app.ui.format_tab = "size".into();
    app.ui.ruler = true;
    h.run_steps(3);
    let shown = text_values(&h);
    let width = h.get_by_role_and_label(Role::SpinButton, "Width").value().unwrap();
    assert!(width.ends_with("cm"), "{width}");
    assert!((shown_number(&h, "Width") - 5.08).abs() < 1e-6);
    assert!(shown.iter().all(|s| !s.ends_with('"') && !s.ends_with('″') && !s.ends_with("in")), "{shown:?}");
    let before = selected_xfrm(h.state());
    type_into(&mut h, "Width", "2.54");
    let x = selected_xfrm(h.state());
    assert!((x.w - 72.0).abs() < 1e-6, "{x:?}");
    assert_eq!(x.h, before.h, "the height is untouched");
}

#[test]
fn the_format_pane_keeps_inches_by_default() {
    let mut h = app_with_shape(Unit::default());
    let app = h.state_mut();
    app.ui.pane = Some("format".into());
    app.ui.format_tab = "size".into();
    h.run_steps(3);
    let shown = text_values(&h);
    let width = h.get_by_role_and_label(Role::SpinButton, "Width").value().unwrap();
    assert!(width.ends_with('"') || width.ends_with('″') || width.ends_with("in"), "{width}");
    assert_eq!(shown_number(&h, "Width"), 2.0);
    assert!(shown.iter().all(|s| !s.ends_with("cm")), "{shown:?}");
}

/// Shape Format › Size on the ribbon: the same unit as the pane (the pane stays closed here).
#[test]
fn the_ribbon_size_boxes_show_and_take_centimetres() {
    let mut h = app_with_shape(Unit::Centimeters);
    h.state_mut().ui.tab = "Shape Format".into();
    h.run_steps(3);
    for (name, value) in [("Height", 3.81), ("Width", 5.08)] {
        let shown = h.get_by_role_and_label(Role::SpinButton, name).value().unwrap();
        assert!(shown.ends_with("cm"), "{name}: {shown}");
        assert!((shown_number(&h, name) - value).abs() < 1e-6);
    }
    let before = selected_xfrm(h.state());
    type_into(&mut h, "Height", "1.27");
    let x = selected_xfrm(h.state());
    assert!((x.h - 36.0).abs() < 1e-6, "{x:?}");
    assert_eq!(x.w, before.w);
}

#[test]
fn the_slide_size_dialog_shows_and_takes_centimetres() {
    let mut h = app_with_shape(Unit::Centimeters);
    let size = h.state().session.active().unwrap().doc.slide_size;
    h.state_mut().open_dialog("slideSize", serde_json::Value::Null);
    h.run_steps(3);
    let fields = dialog_fields(&h, "slideSize");
    assert_eq!(fields["w"], size.width);
    // The dialog names the unit in the field label, as production does.
    let shown = h.get_by_role_and_label(Role::SpinButton, "Width (cm):").value().unwrap();
    assert!(shown.ends_with("cm"), "{shown}");
    assert!((shown_number(&h, "Width (cm):") - size.width * 2.54 / 72.0).abs() < 1e-6);
    assert!(!shown.ends_with('"') && !shown.ends_with('″') && !shown.ends_with("in"));
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "w", "value": 720.0}));
    dialog_method(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    h.run_steps(3);
    let after = h.state().session.active().unwrap().doc.slide_size;
    assert_eq!(after.width, 720.0);
    assert_eq!(after.height, size.height);
    assert!(crate::dialogs::open_keys(&h.ctx).is_empty());
}

/// OK with the shown values untouched keeps the exact size: 13.333" is shown rounded to 33.87 cm,
/// which read back would make the slide 960.09 pt wide.
#[test]
fn ok_in_the_slide_size_dialog_without_edits_keeps_the_size() {
    for units in [Unit::Centimeters, Unit::Inches] {
        let mut h = app_with_shape(units);
        let before = h.state().session.active().unwrap().doc.slide_size;
        h.state_mut().open_dialog("slideSize", serde_json::Value::Null);
        h.run_steps(3);
        assert_eq!(ok_and_size(&mut h), (before.width, before.height), "{units:?}");
    }
}

fn slide_size_dialog(units: Unit, w: f64, h: f64) -> Harness<'static, SlideApp> {
    let mut trial = app_with_shape(units);
    trial.state_mut().session.execute("design.slideSize", &json!({"w": w, "h": h, "scale": "none"})).unwrap();
    trial.state_mut().open_dialog("slideSize", serde_json::Value::Null);
    trial.run_steps(3);
    trial
}

fn ok_and_size(h: &mut Harness<'_, SlideApp>) -> (f64, f64) {
    dialog_method(h, "ui.dialog.confirm", json!({"dialog": "top"}));
    h.run_steps(3);
    assert!(crate::dialogs::open_keys(&h.ctx).is_empty());
    let size = h.state().session.active().unwrap().doc.slide_size;
    (size.width, size.height)
}

/// A preset is the preset's exact size, not its two-decimal rendering read back (33.87 cm would
/// be 960.09 pt; in inches 16:9, A4, B4 and B5 drift the same way).
#[test]
fn a_slide_size_preset_gives_its_exact_size() {
    for (units, label, size) in [(Unit::Centimeters, "Widescreen (16:9)", (960.0, 540.0)), (Unit::Inches, "A4 Paper (210x297 mm)", (780.0, 540.0))] {
        let mut h = slide_size_dialog(units, 720.0, 540.0);
        // PLAN: assumed preset: SLIDE_SIZES label (dialogs-w8)
        dialog_method(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "preset", "value": label}));
        assert_eq!(ok_and_size(&mut h), size, "{units:?} {label}");
    }
}

#[test]
fn named_slide_sizes_save_reuse_cancel_and_recover_from_validation() {
    let mut h = app_with_shape(Unit::Inches);
    h.state_mut().open_dialog("slideSize", serde_json::Value::Null);
    h.run_steps(3);
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"w", "value":420.0}));
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"h", "value":595.0}));
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"savePreset", "value":"Floor :: A/B"}));
    dialog_method(&mut h, "ui.dialog.confirm", json!({"dialog":"top"}));
    h.run_steps(4);
    assert_eq!(h.state().session.prefs.slide_size_presets, vec![("Floor :: A/B".into(), 420.0, 595.0)]);
    assert_eq!((h.state().session.active().unwrap().doc.slide_size.width, h.state().session.active().unwrap().doc.slide_size.height), (420.0, 595.0));

    h.state_mut().open_dialog("slideSize", serde_json::Value::Null);
    h.run_steps(2);
    // A landscape draft must not rotate the exact dimensions of the selected saved portrait preset.
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"w", "value":595.0}));
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"h", "value":420.0}));
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"preset", "value":"saved:0"}));
    h.run_steps(2);
    let fields = dialog_fields(&h, "slideSize");
    assert_eq!((fields["w"].as_f64(), fields["h"].as_f64()), (Some(420.0), Some(595.0)));
    assert_eq!(fields["preset"], "saved:0");
    dialog_method(&mut h, "ui.dialog.confirm", json!({"dialog":"top"}));
    h.run_steps(3);
    assert_eq!((h.state().session.active().unwrap().doc.slide_size.width, h.state().session.active().unwrap().doc.slide_size.height), (420.0, 595.0));

    // An explicit same-name save replaces the preset in place and can be selected again.
    h.state_mut().open_dialog("slideSize", serde_json::Value::Null);
    h.run_steps(2);
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"w", "value":595.0}));
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"h", "value":420.0}));
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"savePreset", "value":"floor :: a/b"}));
    dialog_method(&mut h, "ui.dialog.confirm", json!({"dialog":"top"}));
    h.run_steps(3);
    assert_eq!(h.state().session.prefs.slide_size_presets, vec![("floor :: a/b".into(), 595.0, 420.0)]);
    h.state_mut().open_dialog("slideSize", serde_json::Value::Null);
    h.run_steps(2);
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"preset", "value":"saved:0"}));
    h.run_steps(2);
    let fields = dialog_fields(&h, "slideSize");
    assert_eq!((fields["w"].as_f64(), fields["h"].as_f64()), (Some(595.0), Some(420.0)));
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"orient", "value":"portrait"}));
    h.run_steps(2);
    let fields = dialog_fields(&h, "slideSize");
    assert_eq!((fields["w"].as_f64(), fields["h"].as_f64()), (Some(420.0), Some(595.0)));
    assert_eq!(fields["preset"], "saved:0");
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"orient", "value":"landscape"}));
    h.run_steps(2);
    let fields = dialog_fields(&h, "slideSize");
    assert_eq!((fields["w"].as_f64(), fields["h"].as_f64()), (Some(595.0), Some(420.0)));
    assert_eq!(fields["preset"], "saved:0");
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"w", "value":600.0}));
    h.run_steps(2);
    assert_eq!(dialog_fields(&h, "slideSize")["preset"], "custom");
    dialog_method(&mut h, "ui.dialog.cancel", json!({"dialog":"top"}));
    h.run_steps(2);

    h.state_mut().open_dialog("slideSize", serde_json::Value::Null);
    h.run_steps(2);
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"savePreset", "value":"Canceled"}));
    dialog_method(&mut h, "ui.dialog.cancel", json!({"dialog":"top"}));
    h.run_steps(3);
    assert_eq!(h.state().session.prefs.slide_size_presets.len(), 1);
    assert!(crate::dialogs::open_keys(&h.ctx).is_empty());

    h.state_mut().open_dialog("slideSize", serde_json::Value::Null);
    h.run_steps(2);
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"savePreset", "value":"x".repeat(41)}));
    dialog_method(&mut h, "ui.dialog.confirm", json!({"dialog":"top"}));
    h.run_steps(3);
    assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "slideSize"));
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog":"top", "field":"savePreset", "value":"Corrected"}));
    dialog_method(&mut h, "ui.dialog.confirm", json!({"dialog":"top"}));
    h.run_steps(3);
    assert_eq!(h.state().session.prefs.slide_size_presets.len(), 2);
    assert!(crate::dialogs::open_keys(&h.ctx).is_empty());
}

#[test]
fn preferences_choose_the_units_and_cancel_puts_them_back() {
    let mut h = app_with_shape(Unit::Inches);
    h.state_mut().open_dialog("preferences", serde_json::Value::Null);
    h.run_steps(3);
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "units", "value": Unit::Centimeters}));
    h.run_steps(2);
    assert_eq!(h.state().session.prefs.units, Unit::Centimeters);
    dialog_method(&mut h, "ui.dialog.cancel", json!({"dialog": "top"}));
    h.run_steps(2);
    assert_eq!(h.state().session.prefs.units, Unit::Inches);
    assert!(crate::dialogs::open_keys(&h.ctx).is_empty());
}

fn type_into(h: &mut Harness<'_, SlideApp>, name: &str, text: &str) {
    h.get_by_role_and_label(Role::SpinButton, name).focus();
    h.run_steps(1);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_role_and_label(Role::SpinButton, name).type_text(text);
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
}

/// Format Shape › Size & Properties: Scale Width/Height and the From origin of Position.
#[test]
fn the_format_pane_scales_and_positions_from_the_centre() {
    let mut h = app_with_shape(Unit::default());
    let app = h.state_mut();
    app.ui.pane = Some("format".into());
    app.ui.format_tab = "size".into();
    h.run_steps(3);
    let base = selected_xfrm(h.state());
    type_into(&mut h, "Scale Width", "50");
    let x = selected_xfrm(h.state());
    assert_eq!(x.w, base.w / 2.0);
    assert_eq!(x.h, base.h);
    type_into(&mut h, "Scale Width", "75");
    type_into(&mut h, "Scale Height", "50");
    let scaled = selected_xfrm(h.state());
    assert_eq!(scaled.w, base.w * 0.75, "scale uses the captured base");
    assert_eq!(scaled.h, base.h / 2.0);
    h.get_by_role_and_label(Role::ComboBox, "From").click();
    h.run_steps(2);
    // The ribbon's Center alignment button shares the name; the origin is the list's option.
    h.get_by_role_and_label(Role::ListBoxOption, "Center").click();
    h.run_steps(3);
    assert_eq!(selected_xfrm(h.state()), scaled, "choosing an origin does not move the box");
    type_into(&mut h, "Horizontal", "3");
    type_into(&mut h, "Vertical", "2");
    let x = selected_xfrm(h.state());
    assert_eq!(x.x + x.w / 2.0, 3.0 * 72.0);
    assert_eq!(x.y + x.h / 2.0, 2.0 * 72.0);
    assert_eq!((x.w, x.h), (scaled.w, scaled.h));
}
