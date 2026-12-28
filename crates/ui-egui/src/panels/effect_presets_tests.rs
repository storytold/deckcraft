//! Format Shape ▸ Effects: the Shadow, Glow and Soft Edges preset tiles.

use craft::ui::runtime::env::{Label, WordSet as _};
use deckcraft_engine::Session;
use deckcraft_model::style::Effects;
use egui::accesskit::Toggled;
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
    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().ui.pane = Some("format".into());
    h.state_mut().ui.format_tab = "fill".into();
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

/// #1661: text with an inherited shadow displays the shadow in the Format Shape Text Options
/// rather than showing "Shadow: None", while Shape Effects shows only the shape's own effects.
#[test]
fn inherited_text_shadow_is_shown_in_text_options() {
    let mut s = Session::with_new();
    let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0], "text": "Quote"})).unwrap();
    let id = r.get("id").and_then(|v| v.as_u64()).unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();

    // Set an inherited shadow on the master's body style (simulating layout/master inheritance).
    s.edit(|doc, _| {
        let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
        let sh = slide.shapes.iter_mut().find(|s| s.id.0 as u64 == id).unwrap();
        sh.ph =
            Some(deckcraft_model::Placeholder { kind: deckcraft_model::PhType::Body, idx: 1, vertical: false, size: None, has_custom_prompt: false });
        let master = std::sync::Arc::make_mut(&mut doc.masters[0]);
        let mut lvl = master.body_style.level(0).cloned().unwrap_or_default();
        lvl.run.shadow = Some(deckcraft_model::style::Shadow {
            color: deckcraft_model::ColorRef::scheme(deckcraft_color::SchemeSlot::Dk1),
            blur: 4.0,
            dist: 3.0,
            dir: 90.0,
            inner: false,
            sx: 1.0,
            sy: 1.0,
            kx: 0.0,
            ky: 0.0,
            align: String::new(),
            rotate_with_shape: false,
        });
        master.body_style.set(0, lvl);
        Ok(())
    })
    .unwrap();

    let mut h = crate::test_harness::harness_with(s, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1100.0)), |_| {});
    h.state_mut().ui.pane = Some("format".into());
    h.state_mut().ui.format_tab = "text".into();
    h.run_steps(3);

    // Under Text Options, the text shadow checkbox reflects the inherited shadow and is read-only.
    assert_eq!(h.get_by_label("Text shadow").accesskit_node().toggled(), Some(Toggled::True));
    assert!(h.get_by_label("Text shadow").accesskit_node().is_disabled());
    assert!(h.query_all_by_label("Size").count() >= 1);
    assert!(h.query_all_by_label("Distance").count() >= 1);
    // Switch to Shape Effects tab: the shape has no shape-level shadow, so it shows "No shadow" toggled.
    h.state_mut().ui.format_tab = "effects".into();
    h.run_steps(2);
    assert_eq!(h.get_by_label("No shadow").accesskit_node().is_selected(), Some(true));
}

#[test]
fn shape_owned_theme_effects_are_editable_and_can_reset_to_theme() {
    let mut h = harness();
    // Keep Reset in view with both the shadow detail rows and soft-edge controls expanded.
    h.set_size(egui::vec2(1800.0, 1800.0));
    h.state_mut().session.execute("shape.effects", &json!({"shadow": "inner"})).unwrap();
    let mut shadow = effects(&h).inner_shadow.unwrap();
    shadow.color = deckcraft_model::ColorRef::scheme(deckcraft_model::SchemeSlot::PhClr).with(deckcraft_model::ColorTransform::Alpha(35000));
    h.state_mut()
        .session
        .edit(|doc, sel| {
            std::sync::Arc::make_mut(&mut doc.masters[0]).theme.format.effects =
                vec![Effects { inner_shadow: Some(shadow.clone()), soft_edge: Some(5.0), ..Default::default() }];
            let sh = std::sync::Arc::make_mut(&mut doc.slides[0]).shapes.iter_mut().find(|s| sel.shapes.contains(&s.id)).unwrap();
            sh.effects = None;
            sh.style.get_or_insert_with(|| deckcraft_model::style::ShapeStyle::accent(deckcraft_model::SchemeSlot::Accent1)).effect_ref =
                (1, deckcraft_model::ColorRef::scheme(deckcraft_model::SchemeSlot::Accent2));
            Ok(())
        })
        .unwrap();
    h.run_steps(3);
    assert!(!h.get_by_label("Reset Effects").accesskit_node().is_disabled());
    assert_eq!(h.get_by_label("5 pt soft edges").accesskit_node().is_selected(), Some(true));
    click(&mut h, "10 pt soft edges");
    assert_eq!(effects(&h).soft_edge, Some(10.0));
    shadow.color.base = deckcraft_model::style::ColorBase::Scheme { slot: deckcraft_model::SchemeSlot::Accent2 };
    assert_eq!(effects(&h).inner_shadow, Some(shadow), "editing soft edges preserves the theme's inner shadow and style colour");
    click(&mut h, "Reset Effects");
    assert!(h.state().session.active().unwrap().selected_shapes()[0].effects.is_none());
    assert_eq!(h.get_by_label("5 pt soft edges").accesskit_node().is_selected(), Some(true));
}

#[test]
fn text_options_scan_later_runs_and_only_the_selected_span() {
    use deckcraft_model::text::{Paragraph, Run, TextBody};
    let mut h = harness();
    h.state_mut().session.execute("shape.effects", &json!({"shadow": "outer"})).unwrap();
    let shadow = effects(&h).outer_shadow.unwrap();
    h.state_mut()
        .session
        .edit(|doc, sel| {
            let sh = std::sync::Arc::make_mut(&mut doc.slides[0]).shapes.iter_mut().find(|s| sel.shapes.contains(&s.id)).unwrap();
            let plain = Run::new("plain");
            let mut shaded = Run::new("shadow");
            shaded.props.shadow = Some(shadow.clone());
            sh.text = Some(TextBody {
                paragraphs: vec![
                    Paragraph { runs: vec![plain.clone()], ..Default::default() },
                    Paragraph { runs: vec![plain, shaded], ..Default::default() },
                ],
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
    h.state_mut().ui.format_tab = "text".into();
    h.run_steps(3);
    assert_eq!(h.get_by_label("Text shadow").accesskit_node().toggled(), Some(Toggled::True));
    assert!(!h.get_by_label("Text shadow").accesskit_node().is_disabled());
    h.state_mut()
        .session
        .select(|_, sel| {
            sel.text = Some(deckcraft_engine::TextSel { shape: sel.shapes[0], anchor: (1, 0), caret: (1, 5), ..Default::default() });
        })
        .unwrap();
    h.run_steps(3);
    assert_eq!(h.get_by_label("Text shadow").accesskit_node().toggled(), Some(Toggled::False));
    h.state_mut()
        .session
        .select(|_, sel| {
            let text = sel.text.as_mut().unwrap();
            text.anchor = (1, 5);
            text.caret = (1, 11);
        })
        .unwrap();
    h.run_steps(3);
    assert_eq!(h.get_by_label("Text shadow").accesskit_node().toggled(), Some(Toggled::True));
}

#[test]
fn text_shadow_at_a_run_boundary_uses_the_preceding_run() {
    use deckcraft_model::text::{Paragraph, Run, TextBody};
    for shadow_first in [false, true] {
        let mut h = harness();
        h.state_mut().session.execute("shape.effects", &json!({"shadow": "outer"})).unwrap();
        let shadow = effects(&h).outer_shadow.unwrap();
        h.state_mut()
            .session
            .edit(|doc, sel| {
                let shape = std::sync::Arc::make_mut(&mut doc.slides[0]).shapes.iter_mut().find(|shape| sel.shapes.contains(&shape.id)).unwrap();
                let mut first = Run::new("first ");
                let mut second = Run::new("second ");
                if shadow_first {
                    first.props.shadow = Some(shadow.clone());
                } else {
                    second.props.shadow = Some(shadow.clone());
                }
                shape.text = Some(TextBody { paragraphs: vec![Paragraph { runs: vec![first, second], ..Default::default() }], ..Default::default() });
                sel.text = Some(deckcraft_engine::TextSel { shape: shape.id, anchor: (0, 6), caret: (0, 6), ..Default::default() });
                Ok(())
            })
            .unwrap();
        h.state_mut().ui.format_tab = "text".into();
        h.run_steps(3);
        assert_eq!(h.get_by_label("Text shadow").accesskit_node().toggled(), Some(if shadow_first { Toggled::True } else { Toggled::False }));
    }
}

#[test]
fn layout_owned_shape_effects_remain_read_only() {
    let mut h = harness();
    h.state_mut()
        .session
        .edit(|doc, sel| {
            let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
            let sh = slide.shapes.iter_mut().find(|s| sel.shapes.contains(&s.id)).unwrap();
            sh.ph = Some(deckcraft_model::Placeholder {
                kind: deckcraft_model::PhType::Body,
                idx: 7,
                vertical: false,
                size: None,
                has_custom_prompt: false,
            });
            sh.style = None;
            sh.effects = None;
            let mut placeholder = sh.clone();
            placeholder.effects = Some(Effects { soft_edge: Some(5.0), ..Default::default() });
            let layout_id = slide.layout;
            let master = std::sync::Arc::make_mut(&mut doc.masters[0]);
            master.layouts.iter_mut().find(|l| l.id == layout_id).unwrap().shapes.push(placeholder);
            Ok(())
        })
        .unwrap();
    h.run_steps(3);
    assert!(h.get_by_label("Reset Effects").accesskit_node().is_disabled());
    assert!(h.get_by_label("10 pt soft edges").accesskit_node().is_disabled());
    assert_eq!(h.get_by_label("5 pt soft edges").accesskit_node().is_selected(), Some(true));
}

#[test]
fn mixed_shape_selection_keeps_inherited_shape_and_text_effects_read_only() {
    use deckcraft_model::text::TextBody;
    use deckcraft_model::{PhType, Placeholder, ShapeId};
    use std::sync::Arc;

    let mut h = harness();
    h.state_mut().session.execute("shape.effects", &json!({"shadow": "outer"})).unwrap();
    let shadow = effects(&h).outer_shadow.unwrap();
    let direct = h.state().session.active().unwrap().selected_shapes()[0].id;
    let inserted = h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [400.0, 80.0, 200.0, 120.0]})).unwrap();
    let inherited = ShapeId(inserted["id"].as_u64().unwrap() as u32);
    h.state_mut()
        .session
        .edit(|doc, sel| {
            let slide = Arc::make_mut(&mut doc.slides[0]);
            let local = slide.shapes.iter_mut().find(|shape| shape.id == direct).unwrap();
            local.text = Some(TextBody::from_text("direct"));
            local.text.as_mut().unwrap().paragraphs[0].runs[0].props.shadow = Some(shadow.clone());
            local.effects.as_mut().unwrap().soft_edge = Some(10.0);
            let child = slide.shapes.iter_mut().find(|shape| shape.id == inherited).unwrap();
            child.text = Some(TextBody::from_text("inherited"));
            child.style = None;
            child.effects = None;
            child.ph = Some(Placeholder { kind: PhType::Body, idx: 7, vertical: false, size: None, has_custom_prompt: false });
            let mut parent = child.clone();
            parent.effects = Some(Effects { soft_edge: Some(5.0), ..Default::default() });
            let layout = slide.layout;
            let master = Arc::make_mut(&mut doc.masters[0]);
            master.layouts.iter_mut().find(|candidate| candidate.id == layout).unwrap().shapes.push(parent);
            let mut level = master.body_style.level(0).cloned().unwrap_or_default();
            level.run.shadow = Some(shadow.clone());
            master.body_style.set(0, level);
            sel.shapes = vec![direct, inherited];
            Ok(())
        })
        .unwrap();

    for ids in [[direct, inherited], [inherited, direct]] {
        h.state_mut().session.select(|_, sel| sel.shapes = ids.to_vec()).unwrap();
        let before = h.state().session.active().unwrap().doc.clone();
        h.state_mut().ui.format_tab = "effects".into();
        h.run_steps(3);
        assert!(h.get_by_label("Reset Effects").accesskit_node().is_disabled());
        assert!(h.get_by_label("10 pt soft edges").accesskit_node().is_disabled());
        let radius = if ids[0] == direct { "10 pt soft edges" } else { "5 pt soft edges" };
        assert_eq!(h.get_by_label(radius).accesskit_node().is_selected(), Some(true));
        h.state_mut().ui.format_tab = "text".into();
        h.run_steps(3);
        assert_eq!(h.get_by_label("Text shadow").accesskit_node().toggled(), Some(Toggled::True));
        assert!(h.get_by_label("Text shadow").accesskit_node().is_disabled());
        assert!(Arc::ptr_eq(&before, &h.state().session.active().unwrap().doc), "displaying effects must not write local overrides");
    }
    h.state_mut().session.select(|_, sel| sel.shapes = vec![direct]).unwrap();
    h.run_steps(3);
    assert!(!h.get_by_label("Text shadow").accesskit_node().is_disabled(), "a local-only selection stays editable");
    click(&mut h, "Text shadow");
    assert!(h.state().session.active().unwrap().selected_shapes()[0].text.as_ref().unwrap().paragraphs[0].runs[0].props.shadow.is_none());
}

#[test]
fn text_options_can_disable_an_explicit_inner_shadow() {
    let mut h = harness();
    h.state_mut().session.execute("shape.effects", &json!({"shadow": "inner"})).unwrap();
    let shadow = effects(&h).inner_shadow.unwrap();
    h.state_mut()
        .session
        .edit(|doc, sel| {
            let shape = std::sync::Arc::make_mut(&mut doc.slides[0]).shapes.iter_mut().find(|shape| sel.shapes.contains(&shape.id)).unwrap();
            let mut text = deckcraft_model::text::TextBody::from_text("inner shadow");
            text.paragraphs[0].runs[0].props.inner_shadow = Some(shadow.clone());
            shape.text = Some(text);
            Ok(())
        })
        .unwrap();
    h.state_mut().ui.format_tab = "text".into();
    h.run_steps(3);
    click(&mut h, "Text shadow");
    let props = &h.state().session.active().unwrap().selected_shapes()[0].text.as_ref().unwrap().paragraphs[0].runs[0].props;
    assert!(props.shadow.is_none() && props.inner_shadow.is_none(), "turning off Text shadow clears either explicit shadow kind");
    assert_eq!(h.get_by_label("Text shadow").accesskit_node().toggled(), Some(Toggled::False));
}

#[test]
fn effects_resolve_in_the_selected_layout_and_master() {
    let mut h = harness();
    h.state_mut().session.execute("shape.effects", &json!({"shadow": "outer"})).unwrap();
    let shadow = effects(&h).outer_shadow.unwrap();
    h.state_mut()
        .session
        .edit(|doc, sel| {
            let mut master = (*doc.masters[0]).clone();
            master.theme.format.effects = vec![Effects { soft_edge: Some(12.0), ..Default::default() }];
            let mut level = master.body_style.level(0).cloned().unwrap_or_default();
            level.run.shadow = Some(shadow.clone());
            master.body_style.set(0, level);
            let mut shape =
                std::sync::Arc::make_mut(&mut doc.slides[0]).shapes.iter_mut().find(|shape| sel.shapes.contains(&shape.id)).unwrap().clone();
            shape.effects = None;
            shape.style.get_or_insert_with(|| deckcraft_model::style::ShapeStyle::accent(deckcraft_model::SchemeSlot::Accent1)).effect_ref.0 = 1;
            shape.text = Some(deckcraft_model::text::TextBody::from_text("selected page"));
            shape.ph = Some(deckcraft_model::Placeholder {
                kind: deckcraft_model::PhType::Body,
                idx: 17,
                vertical: false,
                size: None,
                has_custom_prompt: false,
            });
            master.layouts[0].shapes.push(shape.clone());
            master.shapes.push(shape);
            doc.masters.push(std::sync::Arc::new(master));
            Ok(())
        })
        .unwrap();
    for target in [deckcraft_engine::Target::Layout { master: 1, layout: 0 }, deckcraft_engine::Target::Master { master: 1 }] {
        h.state_mut().session.select(|_, sel| sel.target = target).unwrap();
        let app = h.state();
        let shape = app.session.active().unwrap().selected_shapes()[0];
        let (fx, _) = super::format_shape::resolved_shape_effects(app, shape);
        assert_eq!(fx.soft_edge, Some(12.0), "the edited master's theme must win over the current slide's");
        let (text_fx, _) = super::format_shape::resolved_text_effects(app, shape);
        assert_eq!(text_fx.outer_shadow, Some(shadow.clone()), "text effects use the same edited-page context");
    }
}
