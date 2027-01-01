//! Camera Format ▸ Size: Crop, the Cameo Height and Width spinners and Size and Position.
//!
//! A Cameo is a picture, so both controls reuse the picture commands: `picture.crop` writes the
//! `srcRect` crop and `shape.resize` writes the frame's `xfrm`. Neither touches the other, which
//! keeps the live bubble transform intact when the feed is cropped and vice versa. PowerPoint
//! writes a Cameo with `a:picLocks/@noChangeAspect`, so the height and width spinners keep the
//! frame's aspect ratio and the Size and Position dialog opens with "Lock aspect ratio" ticked.

use super::super::{Icon, SlideApp, Ui, json};
use super::galleries::shapes_gallery;
use super::{big_button, enabled, group, rows, run, widgets};

/// Smallest frame side the spinners allow, in points: below this a Cameo cannot be grabbed again.
const MIN_SIDE: f64 = 1.0;

/// The first selected Cameo's effective frame: the tab also shows for a mixed selection, and the
/// spinners must show the same object they resize.
fn selected_xfrm(app: &SlideApp) -> Option<deckcraft_geom::Xfrm> {
    let st = app.session.active()?;
    let id = st.selected_shapes().iter().find(|s| s.is_cameo())?.id;
    let sh = st.shape(id)?;
    Some(deckcraft_engine::cmd::xfrm_of(&st.doc, &st.selection, sh))
}

pub(super) fn size_section(app: &mut SlideApp, ui: &mut Ui) {
    let xfrm = selected_xfrm(app);
    let ids = super::cameo_ids(app);
    group(ui, |ui| {
        let r = big_button(ui, Icon::Crop, crate::tl!("Crop"), enabled(app, "picture.crop"));
        egui::Popup::menu(&r).show(|ui| {
            ui.label(crate::tl!("Crop to Shape"));
            if let Some(p) = shapes_gallery(ui) {
                // The gallery lists the drawing tools too; `shape.change` only knows presets.
                super::styles::submit_camera_shape(app, p, &ids);
            }
            ui.separator();
            for (label, v) in [(crate::tl!("Crop 10% each side"), 0.1), (crate::tl!("Crop 20% each side"), 0.2), (crate::tl!("Reset Crop"), 0.0)] {
                if ui.button(label).clicked() {
                    run(app, "picture.crop", json!({"left": v, "top": v, "right": v, "bottom": v, "ids": ids}));
                }
            }
        });
        rows(ui, |ui| {
            let Some(mut x) = xfrm else {
                ui.label(crate::tl!("Height:"));
                ui.label(crate::tl!("Width:"));
                return;
            };
            let len = app.session.prefs.units;
            let (ppu, suffix) = (len.points_per_unit(), len.suffix());
            // " cm" needs more room than the inch mark.
            let width = if len == deckcraft_geom::Unit::Inches { 54.0 } else { 66.0 };
            ui.horizontal(|ui| {
                ui.label(crate::tl!("Height:"));
                if let Some(v) = widgets::spinner(ui, crate::tl!("Height"), x.h / ppu, 0.1, suffix, width, &ids) {
                    // A zero side would collapse the frame; keep it above the smallest usable one.
                    run(app, "shape.resize", json!({"h": (v * ppu).max(MIN_SIDE), "lockAspect": true, "ids": ids}));
                    x = selected_xfrm(app).unwrap_or(x);
                }
            });
            ui.horizontal(|ui| {
                ui.label(crate::tl!("Width:"));
                if let Some(v) = widgets::spinner(ui, crate::tl!("Width"), x.w / ppu, 0.1, suffix, width, &ids) {
                    run(app, "shape.resize", json!({"w": (v * ppu).max(MIN_SIDE), "lockAspect": true, "ids": ids}));
                }
            });
            if ui.add_enabled(xfrm.is_some(), egui::Button::new(crate::tl!("Size and Position…"))).clicked() {
                // A Cameo's aspect is locked in the file; open the dialog that way.
                run(app, "shape.sizePosition", json!({"lockAspect": true, "ids": ids}));
            }
        });
    });
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use deckcraft_engine::Session;
    use deckcraft_model::ShapeId;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use serde_json::{Value, json};

    use crate::{Services, SlideApp};

    /// A blank deck with one selected Cameo, on the Camera Format tab.
    fn cameo_app(width: f32) -> (Harness<'static, SlideApp>, ShapeId) {
        let mut s = Session::with_new();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let id = s.execute("insert.cameo", &json!({"rect": [200, 100, 162, 162]})).unwrap()["id"].as_u64().unwrap();
        s.execute("edit.select", &json!({"ids": [id]})).unwrap();
        let mut h = crate::test_harness::harness_ui(s, Services::default(), Harness::builder().with_size(egui::vec2(width, 900.0)), |app| {
            app.ui.tab = "Camera Format".into();
        });
        h.run_steps(4);
        (h, ShapeId(u32::try_from(id).unwrap()))
    }

    fn xfrm(app: &SlideApp, id: ShapeId) -> deckcraft_geom::Xfrm {
        app.session.active().and_then(|st| st.shape(id)).and_then(|s| s.xfrm).unwrap()
    }

    fn dialog(h: &mut Harness<'static, SlideApp>, key: &str, value: Value) {
        let ctx = h.ctx.clone();
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.set", &json!({"dialog": "top", "field": key, "value": value})).unwrap().unwrap();
        h.run_steps(2);
    }

    fn confirm(h: &mut Harness<'static, SlideApp>) {
        let ctx = h.ctx.clone();
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
        h.run_steps(3);
    }

    #[test]
    fn the_size_group_has_crop_height_width_and_size_and_position() {
        let (h, _) = cameo_app(1600.0);
        for label in ["Crop", "Height value", "Width value", "Size and Position…"] {
            assert!(h.query_by_label(label).is_some(), "{label} missing");
        }
    }

    #[test]
    fn the_height_spinner_keeps_the_cameo_aspect_ratio() {
        let (mut h, id) = cameo_app(1600.0);
        let before = xfrm(h.state(), id);
        h.get_by_label("Increase Height").click();
        h.run_steps(2);
        let after = xfrm(h.state(), id);
        assert!(after.h > before.h, "height grew: {before:?} -> {after:?}");
        assert!((after.w - after.h).abs() < 1e-6, "a square Cameo stays square, got {} x {}", after.w, after.h);
        assert_eq!((after.x, after.y), (before.x, before.y), "the live bubble keeps its place");
    }

    #[test]
    fn the_width_spinner_keeps_the_cameo_aspect_ratio() {
        let (mut h, id) = cameo_app(1600.0);
        let before = xfrm(h.state(), id);
        h.get_by_label("Increase Width").click();
        h.run_steps(2);
        let after = xfrm(h.state(), id);
        assert!((after.w - after.h).abs() < 1e-6, "a square Cameo stays square, got {} x {}", after.w, after.h);
        assert_eq!((after.x, after.y), (before.x, before.y));
    }

    /// A blank deck with a text box selected first and a Cameo behind it, on the Camera Format tab:
    /// the tab shows for the Cameo, but the selection starts with another kind of shape.
    fn mixed_app(width: f32) -> (Harness<'static, SlideApp>, ShapeId, ShapeId) {
        let mut s = Session::with_new();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let text = s.execute("insert.textBox", &json!({"rect": [500, 400, 200, 80], "text": "Hello"})).unwrap()["id"].as_u64().unwrap();
        let cameo = s.execute("insert.cameo", &json!({"rect": [200, 100, 162, 162]})).unwrap()["id"].as_u64().unwrap();
        s.execute("edit.select", &json!({"ids": [text, cameo]})).unwrap();
        let mut h = crate::test_harness::harness_ui(s, Services::default(), Harness::builder().with_size(egui::vec2(width, 900.0)), |app| {
            app.ui.tab = "Camera Format".into();
        });
        h.run_steps(4);
        (h, ShapeId(u32::try_from(text).unwrap()), ShapeId(u32::try_from(cameo).unwrap()))
    }

    #[test]
    fn a_mixed_selection_resizes_only_the_cameo() {
        let (mut h, text, cameo) = mixed_app(1600.0);
        let (text_before, cameo_before) = (xfrm(h.state(), text), xfrm(h.state(), cameo));
        h.get_by_label("Increase Width").click();
        h.run_steps(2);
        let (text_after, cameo_after) = (xfrm(h.state(), text), xfrm(h.state(), cameo));
        assert_eq!(text_after, text_before, "the text box is not a Cameo and keeps its frame");
        assert!(cameo_after.w > cameo_before.w, "the Cameo grew: {cameo_before:?} -> {cameo_after:?}");
    }

    #[test]
    fn size_and_position_edits_only_the_cameo_of_a_mixed_selection() {
        let (mut h, text, cameo) = mixed_app(1600.0);
        let text_before = xfrm(h.state(), text);
        let cameo_before = xfrm(h.state(), cameo);
        h.get_by_label("Size and Position…").click();
        h.run_steps(2);
        assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "sizePosition"), "the dialog opened");
        let dialogs = crate::dialogs::inspect(&h.ctx);
        let fields = &dialogs.as_array().expect("dialogs").iter().find(|d| d["key"] == "sizePosition").expect("sizePosition")["fields"];
        assert_eq!(fields["w"].as_f64(), Some(cameo_before.w), "the launcher names the Cameo");
        assert_eq!(fields["h"].as_f64(), Some(cameo_before.h), "the launcher names the Cameo");
        h.get_by_label("OK").click_accesskit();
        h.run_steps(3);
        assert!(crate::dialogs::open_keys(&h.ctx).is_empty(), "OK closes the dialog");
        assert_eq!(xfrm(h.state(), text), text_before, "the text box is not one of the dialog's targets");
    }

    #[test]
    fn size_and_position_opens_with_the_aspect_locked() {
        let (mut h, _) = cameo_app(1600.0);
        h.get_by_label("Size and Position…").click();
        h.run_steps(2);
        assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "sizePosition"), "the dialog opened");
        let dialogs = crate::dialogs::inspect(&h.ctx);
        let fields = &dialogs.as_array().expect("dialogs").iter().find(|d| d["key"] == "sizePosition").expect("sizePosition")["fields"];
        assert_eq!(fields["lock"].as_bool(), Some(true), "the Cameo aspect is locked");
    }

    #[test]
    fn an_unchanged_spinner_focus_does_not_resize_the_cameo() {
        let (mut h, id) = cameo_app(1600.0);
        let before = xfrm(h.state(), id);
        h.get_by_label("Height value").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        assert_eq!(xfrm(h.state(), id), before, "focusing and leaving an unchanged field is not an edit");
    }

    #[test]
    fn a_spinner_keeps_exponent_notation_meaning() {
        let (mut h, id) = cameo_app(1600.0);
        h.get_by_label("Height value").focus();
        h.run_steps(1);
        h.get_by_label("Height value").set_text_value_accesskit("1e0\"");
        h.run_steps(1);
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        let after = xfrm(h.state(), id);
        assert!((after.h - 72.0).abs() < 1e-6, "1e0 inches is 72 points, got {}", after.h);
        assert!((after.w - 72.0).abs() < 1e-6, "the locked square follows, got {}", after.w);
    }

    #[test]
    fn a_multi_cameo_dialog_sends_only_the_edited_properties() {
        let mut s = Session::with_new();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let a = s.execute("insert.cameo", &json!({"rect": [200, 100, 162, 162]})).unwrap()["id"].as_u64().unwrap();
        let b = s.execute("insert.cameo", &json!({"rect": [520, 300, 162, 162]})).unwrap()["id"].as_u64().unwrap();
        s.execute("edit.select", &json!({"ids": [a, b]})).unwrap();
        let mut h = crate::test_harness::harness_ui(s, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)), |app| {
            app.ui.tab = "Camera Format".into();
        });
        h.run_steps(4);
        let (a, b) = (ShapeId(u32::try_from(a).unwrap()), ShapeId(u32::try_from(b).unwrap()));
        let (a_before, b_before) = (xfrm(h.state(), a), xfrm(h.state(), b));
        h.get_by_label("Size and Position…").click();
        h.run_steps(2);
        dialog(&mut h, "rot", json!(30.0));
        confirm(&mut h);
        let (a_after, b_after) = (xfrm(h.state(), a), xfrm(h.state(), b));
        assert_eq!((a_after.x, a_after.y, a_after.w, a_after.h), (a_before.x, a_before.y, a_before.w, a_before.h));
        assert_eq!((b_after.x, b_after.y, b_after.w, b_after.h), (b_before.x, b_before.y, b_before.w, b_before.h), "the other Cameo stays put");
        assert_eq!((a_after.rot, b_after.rot), (30.0, 30.0), "the edited rotation reaches both targets");
    }

    #[test]
    fn a_multi_cameo_scale_edit_keeps_each_targets_own_size() {
        let mut s = Session::with_new();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let a = s.execute("insert.cameo", &json!({"rect": [200, 100, 160, 160]})).unwrap()["id"].as_u64().unwrap();
        let b = s.execute("insert.cameo", &json!({"rect": [520, 300, 80, 80]})).unwrap()["id"].as_u64().unwrap();
        s.execute("edit.select", &json!({"ids": [a, b]})).unwrap();
        let mut h = crate::test_harness::harness_ui(s, Services::default(), Harness::builder().with_size(egui::vec2(1600.0, 900.0)), |app| {
            app.ui.tab = "Camera Format".into();
        });
        h.run_steps(4);
        let (a, b) = (ShapeId(u32::try_from(a).unwrap()), ShapeId(u32::try_from(b).unwrap()));
        let (a_before, b_before) = (xfrm(h.state(), a), xfrm(h.state(), b));
        h.get_by_label("Size and Position…").click();
        h.run_steps(2);
        dialog(&mut h, "scaleW", json!(150.0));
        confirm(&mut h);
        let (a_after, b_after) = (xfrm(h.state(), a), xfrm(h.state(), b));
        assert_eq!((a_after.x, a_after.y), (a_before.x, a_before.y));
        assert_eq!((b_after.x, b_after.y), (b_before.x, b_before.y), "a scale edit does not move either Cameo");
        assert!((a_after.w - a_before.w * 1.5).abs() < 1e-6, "each Cameo keeps its own width ratio");
        assert!((b_after.w - b_before.w * 1.5).abs() < 1e-6, "the smaller Cameo is not resized to the larger one");
    }
}
