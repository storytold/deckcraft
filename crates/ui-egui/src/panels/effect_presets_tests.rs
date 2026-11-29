//! Format Shape ▸ Effects: the Shadow, Glow and Soft Edges preset tiles.

use craft::ui::runtime::env::{Label, WordSet as _};
use deckcraft_engine::Session;
use deckcraft_model::style::Effects;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use super::effect_presets::PresetWords;
use crate::{Services, SlideApp};

fn harness() -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0]})).unwrap();
    let id = r.get("id").and_then(|v| v.as_u64()).unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
<<<<<<< HEAD
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().ui.pane = Some("format".into());
    h.state_mut().ui.format_tab = "fill".into();
=======
    let mut app = SlideApp::new(s, Services::default());
    app.ui.pane = Some("format".into());
    app.ui.format_tab = "effects".into();
    let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1800.0, 1100.0)).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    h.run_steps(3);
    click(&mut h, "Effects");
    h
}

fn effects(h: &Harness<'_, SlideApp>) -> Effects {
    h.state().session.active().unwrap().selected_shapes()[0].effects.clone().unwrap_or_default()
}

fn click(h: &mut Harness<'_, SlideApp>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(3);
}

#[test]
fn preset_tiles_set_shadow_glow_and_soft_edges() {
    let mut h = harness();
    let sizes = h.query_all_by_label("Size").count();
    click(&mut h, "Bottom shadow");
    let shadow = effects(&h).outer_shadow.expect("the bottom tile adds an outer shadow");
    assert!(shadow.dist > 0.0 && (shadow.dir - 90.0).abs() < 45.0, "the shadow falls below the shape: {shadow:?}");
    assert!(h.query_all_by_label("Size").count() > sizes, "the shadow's Size slider appears once there is a shadow");

    click(&mut h, "Inner shadow");
    let fx = effects(&h);
    assert!(fx.outer_shadow.is_none() && fx.inner_shadow.is_some(), "{fx:?}");
    click(&mut h, "No shadow");
    let fx = effects(&h);
    assert!(fx.outer_shadow.is_none() && fx.inner_shadow.is_none(), "{fx:?}");

    // A radius tile keeps the glow's colour and transparency.
    h.state_mut().session.execute("shape.effects", &json!({"glowProps": {"color": "accent2", "transparency": 0.35, "radius": 8.0}})).unwrap();
    h.run_steps(3);
    let before = effects(&h).glow.unwrap();
    click(&mut h, "18 pt glow");
    let glow = effects(&h).glow.unwrap();
    assert!(glow.radius > before.radius, "the 18 pt tile widens the 8 pt glow");
    assert_eq!(glow.color, before.color, "a radius tile keeps the glow colour");
    click(&mut h, "No glow");
    assert!(effects(&h).glow.is_none());

    click(&mut h, "10 pt soft edges");
    assert!(effects(&h).soft_edge.is_some_and(|radius| radius > 0.0));
    click(&mut h, "No soft edges");
    assert_eq!(effects(&h).soft_edge, None);
}

#[test]
fn the_current_preset_tile_is_marked_selected() {
    let mut h = harness();
    let shadows = super::effect_presets::SHADOWS;
    for (preset, expected) in shadows {
        h.state_mut().session.execute("shape.effects", &json!({"shadow": preset})).unwrap();
        // Both zero distance and a downward direction match weaker classifications; alignment wins.
        if matches!(preset, "perspective" | "center") {
            h.state_mut().session.execute("shape.effects", &json!({"shadowProps": {"dist": 0, "dir": 90}})).unwrap();
        }
        let before = effects(&h);
        h.run_steps(3);
        for (_, label) in shadows {
            assert_eq!(h.get_by_label(label).accesskit_node().is_selected(), Some(label == expected), "{preset}: {label}");
        }
        assert_eq!(effects(&h), before, "showing a preset must not rewrite it");
    }
    let radii: Vec<_> = std::iter::once(0.0).chain(super::effect_presets::GLOWS).collect();
    let words = PresetWords::english();
    for radius in &radii {
        h.state_mut().session.execute("shape.effects", &json!({"glowProps": {"radius": radius}})).unwrap();
        h.run_steps(3);
        for candidate in &radii {
            let label: Label =
                if *candidate == 0.0 { words.no_glow.clone() } else { words.glow_radius.fill(&[("radius", &candidate.to_string())]).into() };
            assert_eq!(h.get_by_label(label.as_str()).accesskit_node().is_selected(), Some(candidate == radius), "{radius}: {}", label.as_str());
        }
    }
}
