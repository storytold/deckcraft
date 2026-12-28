//! Saving from the Design ribbon preserves every unedited theme slot in one undo step.

use deckcraft_color::SchemeSlot;
use deckcraft_engine::Session;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::test_harness::harness_with;
use crate::{Services, SlideApp};

fn scheme(h: &Harness<'_, SlideApp>) -> deckcraft_color::ColorScheme {
    h.state().session.active().unwrap().doc.masters[0].theme.colors.clone()
}

fn undo_len(h: &Harness<'_, SlideApp>) -> usize {
    h.state().session.active().unwrap().history.undo.len()
}

fn open_dialog(h: &mut Harness<'_, SlideApp>) {
    h.get_by_label("Colors").click();
    h.run_steps(2);
    h.get_by_label("Customize Colors…").click();
    h.run_steps(3);
    assert!(super::open_keys(&h.ctx).iter().any(|key| key == "themeColors"));
}

#[test]
fn save_applies_the_name_and_one_colour() {
    // PLAN: plan error: writer note 9 removes the local harness helper retained by the Files table.
    let mut h = harness_with(Session::with_new(), Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().ui.tab = "Design".into();
    h.run_steps(3);
    let before = scheme(&h);
    let n = undo_len(&h);
    open_dialog(&mut h);
    let ctx = h.ctx.clone();
    let name = format!("{} custom", before.name);
    let color = deckcraft_color::Rgba::rgb(0xAB, 0xCD, 0xEF);
    super::control(
        h.state_mut(),
        &ctx,
        "ui.dialog.set",
        &json!({"dialog": "top", "fields": [
            {"field": "schemeName", "value": name},
            {"field": "accent1", "value": format!("#{}", color.hex())},
        ]}),
    )
    .unwrap()
    .unwrap();
    super::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
    h.run_steps(4);
    assert!(super::open_keys(&ctx).is_empty());
    let after = scheme(&h);
    assert_eq!(after.name, name);
    assert_eq!(after.get(SchemeSlot::Accent1), color);
    for slot in SchemeSlot::THEME {
        if slot != SchemeSlot::Accent1 {
            assert_eq!(after.get(slot), before.get(slot));
        }
    }
    assert_eq!(undo_len(&h), n + 1);
}

fn dialog_fields(h: &Harness<'_, SlideApp>) -> serde_json::Value {
    super::inspect(&h.ctx).as_array().unwrap().iter().find(|dialog| dialog["key"] == "themeColors").unwrap()["fields"].clone()
}

#[test]
fn open_without_colors_defaults_to_active_theme_colors() {
    let mut h = harness_with(Session::with_new(), Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.run_steps(2);
    let expected = scheme(&h);
    assert!(SchemeSlot::THEME.iter().any(|&slot| expected.get(slot) != deckcraft_color::Rgba::BLACK));
    let ctx = h.ctx.clone();
    super::control(h.state_mut(), &ctx, "ui.dialog.open", &json!({"id": "themeColors"})).unwrap().unwrap();
    h.run_steps(2);
    let fields = dialog_fields(&h);
    for slot in SchemeSlot::THEME {
        assert_eq!(fields[slot.xml_name()].as_str(), Some(format!("#{}", expected.get(slot).hex()).as_str()), "slot {}", slot.xml_name());
    }
}

#[test]
fn open_with_partial_colors_overrides_only_supplied_slots() {
    let mut h = harness_with(Session::with_new(), Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.run_steps(2);
    let expected = scheme(&h);
    let override_color = deckcraft_color::Rgba::rgb(0x12, 0x34, 0x56);
    assert_ne!(expected.get(SchemeSlot::Accent1), override_color);
    let ctx = h.ctx.clone();
    super::control(
        h.state_mut(),
        &ctx,
        "ui.dialog.open",
        &json!({"id": "themeColors", "params": {"colors": {"accent1": format!("#{}", override_color.hex())}}}),
    )
    .unwrap()
    .unwrap();
    h.run_steps(2);
    let fields = dialog_fields(&h);
    for slot in SchemeSlot::THEME {
        let want = if slot == SchemeSlot::Accent1 { override_color } else { expected.get(slot) };
        assert_eq!(fields[slot.xml_name()].as_str(), Some(format!("#{}", want.hex()).as_str()), "slot {}", slot.xml_name());
    }
}
