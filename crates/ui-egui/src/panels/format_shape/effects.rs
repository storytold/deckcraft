//! The shape's effects, edited through the registered commands.

use craft::i18n::Word;
use craft::ui::buttons::Button;
use craft::ui::choice::Segmented;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::form::{Field, FieldDecimals, SliderField};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::UnitKind;
use craft::ui::sections::Section;
use craft::ui::text::NumberField;
use deckcraft_engine::cmd::three_d::{BEVELS, CAMERAS, LIGHTS, MATERIALS, Shape3d};
use egui::Ui;
use serde_json::json;

use crate::SlideApp;
use crate::panels::color_row::color_row;
use crate::panels::{cref_param, effect_presets, run};

/// Shows the Shadow, Reflection, Glow, Soft Edges and 3-D controls.
pub(super) fn tab(app: &mut SlideApp, ui: &mut Ui, sh: &deckcraft_model::Shape) {
    let (fx, inherited) = super::resolved_shape_effects(app, sh);
    // Commands affect every selected shape, not just the representative shown in this pane.
    let inherited = inherited
        || app.session.active().is_some_and(|state| {
            state
                .selection
                .shapes
                .iter()
                .filter_map(|id| state.shape(*id))
                .any(|shape| shape.id != sh.id && super::resolved_shape_effects(app, shape).1)
        });
    if inherited {
        craft::ui::display::Text::new(Word::plain(tl!("Inherited from layout or master"))).show(ui);
    }
    ui.add_enabled_ui(!inherited, |ui| {
        Section::fixed(Word::plain(tl!("Shadow"))).id_salt((sh.id.0, "shadow")).show(ui, |ui, _| {
            if let Some(value) = effect_presets::shadow_row(ui, effect_presets::shadow_preset_id(&fx)) {
                run(app, "shape.effects", json!({"shadow": value}));
            }
            if let Some(shadow) = fx.inner_shadow.as_ref().or(fx.outer_shadow.as_ref()) {
                color_row(app, ui, &format!("shape:{}:shadow", sh.id.0), "Color", None, |app, color| {
                    run(app, "shape.effects", json!({"shadowProps": {"color": color.as_ref().map(cref_param)}}));
                });
                for (label, value, range, unit, key, scale) in [
                    ("Transparency", (1.0 - shadow.color.alpha()) * 100.0, 0.0..=100.0, UnitKind::Percent, "transparency", 0.01),
                    ("Size", shadow.sx * 100.0, 1.0..=200.0, UnitKind::Percent, "size", 0.01),
                    ("Blur", shadow.blur, 0.0..=100.0, UnitKind::Points, "blur", 1.0),
                    ("Angle", shadow.dir, 0.0..=359.0, UnitKind::Degrees, "dir", 1.0),
                    ("Distance", shadow.dist, 0.0..=200.0, UnitKind::Points, "dist", 1.0),
                ] {
                    if let Some(value) = slider(ui, label, value, range, unit) {
                        run(app, "shape.effects", json!({"shadowProps": {key: value * scale}}));
                    }
                }
            }
        });
        Section::fixed(Word::plain(tl!("Reflection"))).id_salt((sh.id.0, "reflection")).show(ui, |ui, _| {
            let entries = [
                Entry::new("none", Word::plain("None")),
                Entry::new("tight", Word::plain("Tight")),
                Entry::new("half", Word::plain("Half")),
                Entry::new("full", Word::plain("Full")),
            ];
            let current = match fx.reflection.as_ref().map(|reflection| reflection.end_pos) {
                None => "none",
                Some(0.35) => "tight",
                Some(0.55) => "half",
                Some(0.9) => "full",
                Some(_) => "",
            };
            if let Some(value) = Segmented::new(Word::plain("Reflection"), Bind::given(current), &entries).show(ui).events.committed() {
                run(app, "shape.effects", json!({"reflection": value}));
            }
            if let Some(reflection) = &fx.reflection {
                for (label, value, range, unit, key, scale) in [
                    ("Transparency", (1.0 - reflection.start_alpha) * 100.0, 0.0..=100.0, UnitKind::Percent, "transparency", 0.01),
                    ("Size", reflection.end_pos * 100.0, 0.0..=100.0, UnitKind::Percent, "size", 0.01),
                    ("Distance", reflection.dist, 0.0..=100.0, UnitKind::Points, "dist", 1.0),
                    ("Blur", reflection.blur, 0.0..=100.0, UnitKind::Points, "blur", 1.0),
                ] {
                    if let Some(value) = slider(ui, label, value, range, unit) {
                        run(app, "shape.effects", json!({"reflectionProps": {key: value * scale}}));
                    }
                }
            }
        });
        Section::fixed(Word::plain(tl!("Glow"))).id_salt((sh.id.0, "glow")).show(ui, |ui, _| {
            let radius = fx.glow.as_ref().map_or(0.0, |glow| glow.radius);
            if let Some(value) = effect_presets::glow_row(ui, radius) {
                run(app, "shape.effects", json!({"glowProps": {"radius": value}}));
            }
            if let Some(value) = slider(ui, "Size", radius, 0.0..=150.0, UnitKind::Points) {
                run(app, "shape.effects", json!({"glowProps": {"radius": value}}));
            }
            if let Some(glow) = &fx.glow {
                color_row(app, ui, &format!("shape:{}:glow", sh.id.0), "Color", None, |app, color| {
                    run(app, "shape.effects", json!({"glowProps": {"color": color.as_ref().map(cref_param)}}));
                });
                if let Some(value) = slider(ui, "Transparency", (1.0 - glow.color.alpha()) * 100.0, 0.0..=100.0, UnitKind::Percent) {
                    run(app, "shape.effects", json!({"glowProps": {"transparency": value * 0.01}}));
                }
            }
        });
        Section::fixed(Word::plain(tl!("Soft Edges"))).id_salt((sh.id.0, "softEdges")).show(ui, |ui, _| {
            let radius = fx.soft_edge.unwrap_or(0.0);
            if let Some(value) = effect_presets::soft_edge_row(ui, radius) {
                run(app, "shape.effects", json!({"softEdges": value}));
            }
            if let Some(value) = slider(ui, "Size", radius, 0.0..=50.0, UnitKind::Points) {
                run(app, "shape.effects", json!({"softEdges": value}));
            }
        });
        three_d_options(app, ui, sh.id.0, fx.raw3d.as_deref());
        if Button::new(Word::plain(tl!("Reset Effects"))).show(ui).clicked() {
            run(app, "shape.effects", json!({"reset": true}));
        }
    });
}

pub(super) fn text_section(app: &mut SlideApp, ui: &mut Ui, sh: &deckcraft_model::Shape) {
    let (fx, inherited) = super::resolved_text_effects(app, sh);
    let inherited = inherited
        || app.session.active().is_some_and(|state| {
            state
                .selection
                .shapes
                .iter()
                .filter_map(|id| state.shape(*id))
                .any(|shape| shape.id != sh.id && super::resolved_text_effects(app, shape).1)
        });
    Section::fixed(Word::plain(tl!("Text Effects"))).id_salt((sh.id.0, "text-effects")).show(ui, |ui, _| {
        if inherited {
            craft::ui::display::Text::new(Word::plain(tl!("Inherited from text style"))).show(ui);
        }
        let shadow = fx.inner_shadow.as_ref().or(fx.outer_shadow.as_ref());
        ui.add_enabled_ui(!inherited, |ui| {
            if let Some(on) = craft::ui::choice::Checkbox::new(Bind::given(shadow.is_some()))
                .label(Word::plain(tl!("Text shadow")))
                .show(ui)
                .events
                .committed()
                .copied()
            {
                run(app, "format.textShadow", json!({"on": on}));
            }
        });
        if let Some(shadow) = shadow {
            for (label, value) in [
                ("Transparency", format!("{:.0}%", (1.0 - shadow.color.alpha()) * 100.0)),
                ("Size", format!("{:.0}%", shadow.sx * 100.0)),
                ("Blur", format!("{:.1} pt", shadow.blur)),
                ("Angle", format!("{:.0}°", shadow.dir)),
                ("Distance", format!("{:.1} pt", shadow.dist)),
            ] {
                Field::new(Word::plain(crate::i18n::t(label))).show(ui, |ui, _| {
                    craft::ui::display::Text::new(value.clone()).show(ui);
                });
            }
        }
    });
}

/// An effect amount reads in whole units, so a preset's half-point blur reads "0 pt".
fn slider(ui: &mut Ui, label: &'static str, value: f64, range: std::ops::RangeInclusive<f64>, unit: UnitKind) -> Option<f64> {
    SliderField::new(Word::plain(label), Bind::given(value), range)
        .unit_kind(unit)
        .field_decimals(FieldDecimals::Fixed(0))
        .show(ui)
        .events
        .committed()
        .copied()
}

/// Camel-case preset ids are file-format names; the field presents readable words.
fn preset_label(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn three_d_combo(app: &mut SlideApp, ui: &mut Ui, label: &'static str, key: &str, current: &str, options: &[&str]) {
    let entries: Vec<_> = options.iter().map(|&option| Entry::new(option.to_owned(), preset_label(option))).collect();
    let mut output =
        Field::new(Word::plain(label)).show(ui, |ui, _| Select::new(Word::plain(label), Bind::given(current.to_owned()), &entries).show(ui));
    if let Some(value) = output.settle(|_, out| out.events.committed().cloned()).flatten() {
        run(app, "shape.effects", json!({"threeD": {key: value}}));
    }
}

fn three_d_number(app: &mut SlideApp, ui: &mut Ui, label: &'static str, value: f64, unit: UnitKind, key: &str) {
    let mut output = Field::new(Word::plain(label))
        .id_salt(key)
        .show(ui, |ui, _| NumberField::new(Word::plain(label), Bind::given(Some(value))).unit_kind(unit).show(ui));
    if let Some(value) = output.settle(|_, out| out.events.committed().copied().flatten()).flatten() {
        run(app, "shape.effects", json!({"threeD": {key: value}}));
    }
}

fn three_d_options(app: &mut SlideApp, ui: &mut Ui, shape_id: u32, raw: Option<&str>) {
    let shape = raw.map(Shape3d::parse).unwrap_or_default();
    let bevels: Vec<_> = std::iter::once("none").chain(BEVELS.iter().copied()).collect();
    Section::fixed(Word::plain(tl!("3-D Format"))).id_salt((shape_id, "threeDFormat")).show(ui, |ui, _| {
        for (label, key, bevel) in [("Top bevel", "bevelTop", &shape.top), ("Bottom bevel", "bevelBottom", &shape.bottom)] {
            three_d_combo(app, ui, label, key, bevel.as_ref().map_or("none", |bevel| bevel.preset.as_str()), &bevels);
            if let Some(bevel) = bevel {
                three_d_number(app, ui, "Width", bevel.w, UnitKind::Points, &format!("{key}W"));
                three_d_number(app, ui, "Height", bevel.h, UnitKind::Points, &format!("{key}H"));
            }
        }
        three_d_number(app, ui, "Depth", shape.depth, UnitKind::Points, "depth");
        three_d_number(app, ui, "Contour", shape.contour, UnitKind::Points, "contour");
        three_d_combo(app, ui, "Material", "material", &shape.material, MATERIALS);
        three_d_combo(app, ui, "Lighting", "lighting", &shape.light, LIGHTS);
    });
    Section::fixed(Word::plain(tl!("3-D Rotation"))).id_salt((shape_id, "threeDRotation")).show(ui, |ui, _| {
        three_d_combo(app, ui, "Presets", "camera", &shape.camera, CAMERAS);
        let (rx, ry, rz) = shape.rot.unwrap_or((0.0, 0.0, 0.0));
        for (label, value, key) in [("X Rotation", rx, "rotX"), ("Y Rotation", ry, "rotY"), ("Z Rotation", rz, "rotZ")] {
            three_d_number(app, ui, label, value, UnitKind::Degrees, key);
        }
        three_d_number(app, ui, "Distance from ground", shape.z, UnitKind::Points, "z");
        if Button::new(Word::plain(tl!("Reset 3-D"))).enabled(raw.is_some()).show(ui).clicked() {
            run(app, "shape.effects", json!({"threeD": {"reset": true}}));
        }
    });
}
