//! Background fills and picture placement, edited through engine commands.

use craft::i18n::Word;
use craft::ui::buttons::Button;
use craft::ui::choice::{Checkbox, Radio, RadioGroup};
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::form::{Field, SliderField};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::UnitKind;
use craft::ui::sections::Section;
use craft::ui::text::{NumberField, StepArrows};
use deckcraft_model::Fill;
use deckcraft_model::style::{PictureFill, PictureMode};

use super::color_row::color_row_named;
use super::{SlideApp, Ui, Value, cref_param, json, run};

/// Edits the current slide's background and its master-graphics visibility.
pub(super) fn background(app: &mut SlideApp, ui: &mut Ui) {
    let bg = app.session.active().and_then(|d| d.current_slide().and_then(|s| s.background.clone()));
    let fill = match &bg {
        Some(deckcraft_model::Background::Fill { fill }) => Some(fill.clone()),
        _ => None,
    };
    let kind = match &fill {
        Some(Fill::Solid { .. }) => "solid",
        Some(Fill::Gradient(_)) => "gradient",
        Some(Fill::Picture(_)) => "picture",
        Some(Fill::Pattern(_)) => "pattern",
        _ => "auto",
    };
    let mut section = Section::fixed(Word::plain("Fill")).show(ui, |ui, _| {
        let mut commands = Vec::new();
        let mut pick_picture = false;
        let group = RadioGroup::new(Word::plain("Background fill"), Bind::given(kind)).show(ui, |ui, _| {
            Stack::new().show(ui, |ui, _| {
                for (label, value) in [
                    ("Solid fill", "solid"),
                    ("Gradient fill", "gradient"),
                    ("Picture or texture fill", "picture"),
                    ("Pattern fill", "pattern"),
                    ("Follow the layout", "auto"),
                ] {
                    Radio::new(value).label(Word::plain(label)).show(ui);
                }
            });
        });
        if let Some(picked) = group.output.events.committed().filter(|picked| **picked != kind) {
            match *picked {
                "solid" => commands.push(json!({"color": "bg1"})),
                "gradient" => {
                    let mut g = crate::fillui::default_gradient(deckcraft_model::ColorRef::scheme(deckcraft_color::SchemeSlot::Bg2), 90.0);
                    g.rotate_with_shape = false;
                    commands.push(json!({"gradient": crate::fillui::gradient_json(&g)}));
                }
                "picture" => pick_picture = true,
                "pattern" => commands.push(json!({"pattern": {"preset": "pct20", "fg": "accent1", "bg": "bg1"}})),
                _ => commands.push(json!({"reset": true})),
            }
        }
        match &fill {
            Some(Fill::Solid { color }) => {
                let mut picked = None;
                color_row_named(app, ui, "background", "Color", false, None, |_, color| {
                    picked = color;
                });
                if let Some(color) = picked {
                    commands.push(json!({"color": cref_param(&color)}));
                }
                commands.extend(transparency(ui, color.alpha()));
            }
            Some(Fill::Gradient(g)) => {
                if let Some(edited) = crate::fillui::gradient_editor(app, ui, "Gradient", g) {
                    commands.push(json!({"gradient": crate::fillui::gradient_json(&edited)}));
                }
            }
            Some(Fill::Pattern(p)) => {
                if let Some(edited) = crate::fillui::pattern_editor(app, ui, p) {
                    commands.push(json!({"pattern": crate::fillui::pattern_json(&edited)}));
                }
            }
            Some(Fill::Picture(p)) => {
                if Button::new(Word::plain("Insert picture from file…")).show(ui).clicked() {
                    pick_picture = true;
                }
                commands.extend(picture_background_options(ui, p));
            }
            _ => {}
        }
        (commands, pick_picture)
    });
    // A measuring body cannot submit commands; a second pass submits only its own control events.
    if let Some((commands, pick_picture)) = section.settle(|_, result| std::mem::take(result)) {
        for params in commands {
            run(app, "design.background", params);
        }
        if pick_picture {
            app.pick_and_run("picture", "design.background", json!({}));
        }
    }
    let hide = app.session.active().and_then(|d| d.current_slide().map(|s| !s.show_master_shapes)).unwrap_or(false);
    if let Some(hide) = Checkbox::new(Bind::given(hide)).label(Word::plain("Hide background graphics")).show(ui).events.committed() {
        run(app, "design.hideBackgroundGraphics", json!({"hide": hide}));
    }
    let current = match &fill {
        Some(Fill::Solid { color }) => Some(json!({"color": cref_param(color)})),
        Some(Fill::Gradient(g)) => Some(json!({"gradient": crate::fillui::gradient_json(g)})),
        Some(Fill::Pattern(p)) => Some(json!({"pattern": crate::fillui::pattern_json(p)})),
        _ => None,
    };
    let picture = matches!(fill, Some(Fill::Picture(_)));
    let mut buttons = Row::new().show(ui, |ui, _| {
        let apply = Button::new(Word::plain("Apply to All")).enabled(current.is_some() || picture).show(ui).clicked();
        let reset = Button::new(Word::plain("Reset Background")).show(ui).clicked();
        (apply, reset)
    });
    let (apply, reset) = buttons.settle(|_, value| *value).unwrap_or_default();
    if apply {
        if let Some(Value::Object(mut params)) = current {
            params.insert("all".into(), json!(true));
            run(app, "design.background", Value::Object(params));
        } else if picture {
            run(app, "design.background", json!({"copy": true}));
        }
    }
    if reset {
        run(app, "design.background", json!({"reset": true}));
    }
}

fn transparency(ui: &mut Ui, alpha: f64) -> Option<Value> {
    let result = SliderField::new(Word::plain("Transparency"), Bind::given((1.0 - alpha) * 100.0), 0.0..=100.0).unit_kind(UnitKind::Percent).show(ui);
    result.events.committed().map(|value| json!({"transparency": value / 100.0}))
}

fn picture_background_options(ui: &mut Ui, picture: &PictureFill) -> Vec<Value> {
    let mut commands: Vec<_> = transparency(ui, picture.alpha.unwrap_or(1.0)).into_iter().collect();
    let tiled = matches!(picture.mode, PictureMode::Tile { .. });
    if let Some(tile) = Checkbox::new(Bind::given(tiled)).label(Word::plain("Tile picture as texture")).show(ui).events.committed() {
        commands.push(json!({"pictureProps": {"tile": tile}}));
    }
    let PictureMode::Tile { tx, ty, sx, sy, flip, align } = &picture.mode else { return commands };
    for (label, key, value, unit, scale) in [
        ("Offset X", "offsetX", *tx, UnitKind::Points, 1.0),
        ("Offset Y", "offsetY", *ty, UnitKind::Points, 1.0),
        ("Scale X", "scaleX", *sx * 100.0, UnitKind::Percent, 0.01),
        ("Scale Y", "scaleY", *sy * 100.0, UnitKind::Percent, 0.01),
    ] {
        let mut field = Field::new(Word::plain(label)).show(ui, |ui, _| {
            NumberField::new(Word::plain(label), Bind::given(Some(value)))
                .unit_kind(unit)
                .step(if scale < 1.0 { 5.0 } else { 1.0 })
                .step_arrows(StepArrows::Trailing)
                .show(ui)
                .events
                .committed()
                .copied()
                .flatten()
        });
        if let Some(value) = field.settle(|_, value| value.take()).flatten() {
            commands.push(json!({"pictureProps": {key: value * scale}}));
        }
    }
<<<<<<< HEAD
    for (label, key, current, choices) in [
        (
            "Alignment",
            "align",
            align.as_str(),
            &[
=======
    let align_name = match align.as_str() {
        "t" => "Top",
        "tr" => "Top Right",
        "l" => "Left",
        "ctr" => "Center",
        "r" => "Right",
        "bl" => "Bottom Left",
        "b" => "Bottom",
        "br" => "Bottom Right",
        _ => "Top Left",
    };
    ui.horizontal(|ui| {
        let field = ui.add_sized(vec2(72.0, 20.0), egui::Label::new("Alignment"));
        let combo = egui::ComboBox::from_id_salt("bg-align").selected_text(align_name).width(140.0).show_ui(ui, |ui| {
            for (k, l) in [
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
                ("tl", "Top Left"),
                ("t", "Top"),
                ("tr", "Top Right"),
                ("l", "Left"),
                ("ctr", "Center"),
                ("r", "Right"),
                ("bl", "Bottom Left"),
                ("b", "Bottom"),
                ("br", "Bottom Right"),
<<<<<<< HEAD
            ][..],
        ),
        ("Mirror", "mirror", flip.as_str(), &[("none", "None"), ("x", "Horizontal"), ("y", "Vertical"), ("xy", "Both")][..]),
    ] {
        let entries: Vec<_> = choices.iter().map(|(value, label)| Entry::new(*value, Word::plain(label))).collect();
        let current = choices.iter().find(|(value, _)| *value == current).unwrap_or(&choices[0]).0;
        let mut field = Field::new(Word::plain(label))
            .show(ui, |ui, _| Select::new(Word::plain(label), Bind::given(current), &entries).show(ui).events.committed().copied());
        if let Some(value) = field.settle(|_, value| value.take()).flatten() {
            commands.push(json!({"pictureProps": {key: value}}));
        }
    }
    commands
=======
            ] {
                if ui.selectable_label(align == k, l).clicked() {
                    run(app, "design.background", json!({"pictureProps": {"align": k}}));
                }
            }
        });
        let _ = combo.response.labelled_by(field.id);
    });
    let mirror_name = match flip.as_str() {
        "x" => "Horizontal",
        "y" => "Vertical",
        "xy" => "Both",
        _ => "None",
    };
    ui.horizontal(|ui| {
        let field = ui.add_sized(vec2(72.0, 20.0), egui::Label::new("Mirror"));
        let combo = egui::ComboBox::from_id_salt("bg-mirror").selected_text(mirror_name).width(140.0).show_ui(ui, |ui| {
            for (k, l) in [("none", "None"), ("x", "Horizontal"), ("y", "Vertical"), ("xy", "Both")] {
                if ui.selectable_label(flip == k, l).clicked() {
                    run(app, "design.background", json!({"pictureProps": {"mirror": k}}));
                }
            }
        });
        let _ = combo.response.labelled_by(field.id);
    });
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
}
