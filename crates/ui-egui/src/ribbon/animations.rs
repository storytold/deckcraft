use super::design::{grid_pick, tile_groups};
use crate::{SlideApp, icons::Icon};
use craft::keymap::CommandRef;
use craft::menu::ribbon::{Gallery, GalleryFace, GalleryItem, GalleryMore, RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, ToggleButton};
use craft::ui::contract::{Bind, BodyCx, Entry, PopupKind, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::form::Field;
use craft::ui::layout_components::Stack;
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::pickers::Select;
use craft::ui::primitives::{ContentPainterCx, IconSpec};
use craft::ui::text::{NumberField, StepArrows};
use craft::ui::tile_grid::{CaptionPlace, Tile, TileGrid};
use deckcraft_model::AnimClass;
use egui::{Rect, Ui, pos2, vec2};
use serde_json::json;

/// The effect the ribbon shows and changes: the Animation Pane row `picked`; else the chosen
/// bullet's own (`DocState::animated_paragraphs`), or the whole-box effect that plays it; else the
/// first selected shape's first effect.
fn current_effect(d: &deckcraft_engine::DocState, picked: Option<usize>) -> Option<deckcraft_model::Animation> {
    let s = d.current_slide()?;
    if let Some(i) = picked {
        return s.animations.get(i).cloned();
    }
    let id = d.selection.shapes.first()?;
    let mut mine = s.animations.iter().filter(|a| a.shape == *id);
    let Some((_, range)) = d.animated_paragraphs().filter(|x| x.0 == *id) else { return mine.next().cloned() };
    let own = mine.clone().find(|a| a.paragraph.is_some_and(|i| range.contains(&(i as usize))));
    own.or_else(|| mine.find(|a| a.paragraph.is_none())).cloned()
}

/// `params` aimed at the Animation Pane row `picked`, if there is one.
fn at_row(mut params: serde_json::Value, picked: Option<usize>) -> serde_json::Value {
    if let (Some(i), Some(map)) = (picked, params.as_object_mut()) {
        map.insert("index".into(), i.into());
    }
    params
}

/// Opens the animation controls for the selected shape.
pub(crate) fn animations(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    let has_sel = app.session.active().is_some_and(|d| !d.selection.shapes.is_empty());
    let picked = app.anim_row_index();
    let cur = app.session.active().and_then(|d| current_effect(d, picked));
    row.group(RibbonGroup::new("preview", tl!("Preview"), Icon::Preview.id().into()), |ui| {
        ToggleButton::command("animation.preview")
            .label(tl!("Preview"))
            .icon(Icon::Preview.id())
            .arrangement(Arrangement::Stacked)
            .tooltip(tl!("Play this slide's animations on the canvas"))
            .show(ui);
    });
    row.group(RibbonGroup::new("animations", tl!("Animation"), Icon::AnimEntrance.id().into()), |ui| {
        ui.horizontal(|ui| {
            let quick: Vec<_> = deckcraft_model::anim::ANIMATIONS
                .iter()
                .filter(|a| {
                    matches!(
                        a.0,
                        "appear"
                            | "fade"
                            | "fly"
                            | "float"
                            | "split"
                            | "wipe"
                            | "zoom"
                            | "pulse"
                            | "spin"
                            | "growShrink"
                            | "fadeOut"
                            | "flyOut"
                            | "lines"
                    )
                })
                .collect();
            let classes =
                [(AnimClass::Entrance, "Entrance"), (AnimClass::Emphasis, "Emphasis"), (AnimClass::Exit, "Exit"), (AnimClass::Path, "Motion Paths")];
            let all: Vec<_> = classes.iter().flat_map(|(class, _)| deckcraft_model::anim::ANIMATIONS.iter().filter(move |a| a.2 == *class)).collect();
            let sections: Vec<_> = classes.iter().map(|(class, label)| (tl!(*label), all.iter().filter(|a| a.2 == *class).count())).collect();
            let groups = tile_groups(&sections);
            let selected = cur.as_ref().and_then(|c| quick.iter().position(|a| a.0 == c.effect && a.2 == c.class));
            let more_selected = cur.as_ref().and_then(|c| all.iter().position(|a| a.0 == c.effect && a.2 == c.class));
            let paints: Vec<Box<dyn Fn(&ContentPainterCx, Rect) + '_>> = quick
                .iter()
                .map(|a| Box::new(move |cx: &ContentPainterCx, r| paint_anim_tile(cx, r, a.2)) as Box<dyn Fn(&ContentPainterCx, Rect)>)
                .collect();
            let items: Vec<_> = quick
                .iter()
                .zip(&paints)
                .enumerate()
                .map(|(i, (a, paint))| GalleryItem { key: i, label: a.1.into(), face: GalleryFace::Paint(&**paint) })
                .collect();
            let mut more_pick = None;
            let mut more = |ui: &mut Ui, cx: &mut BodyCx<'_>| {
                // At the large thumbnail, as the Transitions popup beside it, not the card size: at card size
                // only a few rows stand in the window and the rest of the list is a long blind scroll (#2692).
                // The row cap keeps the popup itself inside the window on tall screens; the window's room
                // bounds it on short ones, and the grid scrolls the remaining rows.
                if let Some(index) = grid_pick(
                    ui,
                    TileGrid::new(tl!("Animations")).groups(&groups).card_columns(7).thumb_size(ThumbSize::Large).max_rows(8).enabled(has_sel),
                    all.len(),
                    more_selected,
                    |i| {
                        let a = all[i];
                        Tile::new(a.1).thumb(ThumbAspect::new(1, 1), move |cx, r| paint_anim_tile(cx, r, a.2))
                    },
                ) {
                    more_pick = Some(index);
                    cx.request_close();
                }
            };
            let output = Gallery::new(tl!("Animations"), &items, selected.as_ref())
                .tiles(13, 4)
                // Tiles as wide as the old ribbon's (50 by 56 points), so the effect names under them read whole.
                .aspect(ThumbAspect::new(7, 5))
                .caption(CaptionPlace::Below)
                .enabled(has_sel)
                .more(GalleryMore::Body(&mut more))
                .show(ui);
            if let Some(a) = output.picked.and_then(|i| quick.get(i).copied()).or_else(|| more_pick.and_then(|i| all.get(i).copied())) {
                let _ = app.run("animation.set", at_row(json!({"effect": a.0, "class": a.2.xml()}), picked));
            }
            let effect_rows = cur.as_ref().map(|c| animation_effect_rows(&c.effect, c.class, Some(c.option.as_str()))).unwrap_or_default();
            let effect = cur.as_ref().map(|c| c.effect.as_str()).unwrap_or_default();
            let build = cur.as_ref().map(|c| text_build_id(c.text_build));
            // How a whole box plays is no choice for a single bullet's effect.
            let whole_box = cur.as_ref().is_some_and(|c| c.paragraph.is_none());
            let build_rows = if whole_box { marked_options(&["asOne", "byParagraph"], build) } else { vec![] };
            let button = Button::new(tl!("Effect\nOptions"))
                .icon(Icon::EffectOptions.id())
                .arrangement(Arrangement::Stacked)
                .enabled(!effect_rows.is_empty() || !build_rows.is_empty())
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new(tl!("Effect Options")).opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                for &(option, on) in &effect_rows {
                    if MenuItem::new(animation_option_label(effect, option)).radio_mark(on).show(ui).ran {
                        let _ = app.run("animation.options", at_row(json!({"option": option}), picked));
                    }
                }
                for &(id, on) in &build_rows {
                    let label = if id == "byParagraph" { "By Paragraph" } else { "As One Object" };
                    if MenuItem::new(tl!(label)).radio_mark(on).show(ui).ran {
                        let _ = app.run("animation.options", at_row(json!({"textBuild": id}), picked));
                    }
                }
            });
        });
    });
    row.group(RibbonGroup::new("advanced-animation", "Advanced Animation", Icon::AddAnimation.id().into()), |ui| {
        ui.horizontal(|ui| {
            let button = Button::new(tl!("Add\nAnimation"))
                .icon(Icon::AddAnimation.id())
                .arrangement(Arrangement::Stacked)
                .enabled(has_sel)
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new(tl!("Add Animation")).opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                for (class, label) in [
                    (AnimClass::Entrance, "Entrance"),
                    (AnimClass::Emphasis, "Emphasis"),
                    (AnimClass::Exit, "Exit"),
                    (AnimClass::Path, "Motion Paths"),
                ] {
                    MenuItem::heading(tl!(label)).show(ui);
                    for a in deckcraft_model::anim::ANIMATIONS.iter().filter(|a| a.2 == class) {
                        // An effect's name shows as written: `&&` keeps its ampersand from marking a mnemonic.
                        if MenuItem::new(a.1.replace('&', "&&")).show(ui).ran {
                            let mut params = json!({"effect": a.0, "class": a.2.xml()});
                            // A second effect on the row's bullet; on a whole-box row, on the box.
                            if let Some(c) = cur.as_ref().filter(|c| picked.is_some() && c.paragraph.is_some()) {
                                params["ids"] = json!([c.shape.0]);
                                params["paragraphs"] = json!([c.paragraph]);
                            }
                            let _ = app.run("animation.add", params);
                        }
                    }
                }
            });
            Button::command(CommandRef::with_params("view.pane", json!({"pane": "animation"})))
                .label(tl!("Animation\nPane"))
                .icon(Icon::AnimationPane.id())
                .arrangement(Arrangement::Stacked)
                .show(ui);
            let button = Button::new(tl!("Trigger"))
                .icon(Icon::Trigger.id())
                .arrangement(Arrangement::Stacked)
                .enabled(cur.is_some())
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new(tl!("Trigger")).opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                if MenuItem::new(tl!("On Click of… (none)")).show(ui).ran {
                    let _ = app.run("animation.timing", at_row(json!({"trigger": null}), picked));
                }
                let shapes: Vec<_> = app.session.active().map(|d| d.shapes().iter().map(|s| (s.id.0, s.name.clone())).collect()).unwrap_or_default();
                Menu::submenu_row(ui, tl!("On Click Of"), |ui, _| {
                    for (id, name) in &shapes {
                        if MenuItem::new(name.clone()).show(ui).ran {
                            let _ = app.run("animation.timing", at_row(json!({"trigger": id}), picked));
                        }
                    }
                });
            });
            let armed = app.session.anim_painter.is_some();
            super::home::painter_toggle(
                app,
                ui,
                (Icon::AnimationPainter, Arrangement::Stacked),
                tl!("Animation\nPainter"),
                "animation.painter",
                armed,
                tl!("Animation Painter (double-click to keep it on)"),
            );
        });
    });
    row.group(RibbonGroup::new("timing", tl!("Timing"), Icon::Duration.id().into()), |ui| {
        let starts = [
            Entry::new("onClick".to_string(), tl!("On Click")),
            Entry::new("withPrevious".to_string(), tl!("With Previous")),
            Entry::new("afterPrevious".to_string(), tl!("After Previous")),
        ];
        let start = cur
            .as_ref()
            .map(|c| match c.start {
                deckcraft_model::AnimStart::OnClick => "onClick",
                deckcraft_model::AnimStart::WithPrevious => "withPrevious",
                deckcraft_model::AnimStart::AfterPrevious => "afterPrevious",
            })
            .unwrap_or("")
            .to_string();
        // Start, Duration and Delay stand in three rows, as the old ribbon stacked them.
        Stack::new().show(ui, |ui, _| timing(app, ui, cur.as_ref(), picked, &starts, &start));
    });
}

/// The Timing group's labelled Start, Duration and Delay fields over the current animation `cur`.
fn timing(app: &mut SlideApp, ui: &mut Ui, cur: Option<&deckcraft_model::Animation>, picked: Option<usize>, starts: &[Entry<String>], start: &str) {
    let mut field = Field::new(tl!("Start")).id_salt("start").show(ui, |ui, _| {
        Select::new(tl!("Start"), Bind::given(start.to_owned()), starts).enabled(cur.is_some()).show(ui).events.committed().cloned()
    });
    if let Some(start) = field.settle(|_, value| value.take()).flatten() {
        let _ = app.run("animation.timing", at_row(json!({"start": start}), picked));
    }
    for (label, key, seconds) in [
        ("Duration", "duration", cur.map(|c| c.duration_ms as f64 / 1000.0).unwrap_or(0.5)),
        ("Delay", "delay", cur.map(|c| c.delay_ms as f64 / 1000.0).unwrap_or(0.0)),
    ] {
        // `key` keeps the field's identity; only the caption follows the language.
        let label = tl!(label);
        let mut field = Field::new(label).id_salt(key).show(ui, |ui, _| {
            NumberField::new(label, Bind::given(Some(seconds)))
                .range(0.0..=f64::MAX)
                .step(0.25)
                .unit("s")
                .step_arrows(StepArrows::Trailing)
                .enabled(cur.is_some())
                .show(ui)
                .events
                .committed()
                .copied()
                .flatten()
        });
        if let Some(seconds) = field.settle(|_, value| value.take()).flatten() {
            let _ = app.run("animation.timing", at_row(json!({(key): (seconds * 1000.0).round() as u64}), picked));
        }
    }
}

fn paint_anim_tile(cx: &ContentPainterCx<'_>, r: Rect, class: AnimClass) {
    let icon = match class {
        AnimClass::Entrance => Icon::AnimEntrance,
        AnimClass::Emphasis => Icon::AnimEmphasis,
        AnimClass::Exit => Icon::AnimExit,
        _ => Icon::AnimPath,
    };
    // PLAN: plan error: the icon-only tile signature delegates its removed label to the gallery caption.
    cx.icon(Rect::from_center_size(pos2(r.center().x, r.min.y + 18.0), vec2(28.0, 28.0)), &IconSpec::from(icon.id()));
}

/// The stored id is the one marked row. Every other id stays unmarked.
pub(super) fn marked_options<'a>(options: &'a [&'a str], current: Option<&str>) -> Vec<(&'a str, bool)> {
    options.iter().copied().map(|o| (o, current == Some(o))).collect()
}

/// One row of Animations ▸ Effect Options for the selected effect.
pub(super) fn animation_effect_rows(effect: &str, class: AnimClass, current: Option<&str>) -> Vec<(&'static str, bool)> {
    let opts = deckcraft_model::anim::animation_info(effect, class).map(|x| x.5).unwrap_or(&[]);
    marked_options(opts, current)
}

fn animation_option_label(effect: &str, option: &str) -> String {
    let direction = match option {
        "b" => Some("From Bottom"),
        "lb" => Some("From Bottom-Left"),
        "l" => Some("From Left"),
        "lt" => Some("From Top-Left"),
        "t" => Some("From Top"),
        "rt" => Some("From Top-Right"),
        "r" => Some("From Right"),
        "rb" => Some("From Bottom-Right"),
        _ => None,
    };
    if matches!(effect, "fly" | "flyOut" | "wipe" | "wipeOut" | "peek" | "peekOut" | "crawl" | "crawlOut")
        && let Some(label) = direction
    {
        if matches!(effect, "flyOut" | "peekOut" | "crawlOut") {
            return label.replacen("From", "To", 1);
        }
        return label.into();
    }

    match (effect, option) {
        ("float" | "floatOut", "u") => "Up".into(),
        ("float" | "floatOut", "d") => "Down".into(),
        ("split" | "splitOut", "horzIn") => "Horizontal In".into(),
        ("split" | "splitOut", "horzOut") => "Horizontal Out".into(),
        ("split" | "splitOut", "vertIn") => "Vertical In".into(),
        ("split" | "splitOut", "vertOut") => "Vertical Out".into(),
        ("shape" | "shapeOut", o) if o.ends_with("In") => format!("{} In", title_first(shape_option_name(o))),
        ("shape" | "shapeOut", o) if o.ends_with("Out") => format!("{} Out", title_first(shape_option_name(o))),
        ("wheel" | "wheelOut", "1") => "1 Spoke".into(),
        ("wheel" | "wheelOut", n) => format!("{n} Spokes"),
        ("box" | "boxOut" | "circle" | "diamond" | "diamondOut", "in") => format!("{} In", title_first(effect.trim_end_matches("Out"))),
        ("box" | "boxOut" | "circle" | "diamond" | "diamondOut", "out") => format!("{} Out", title_first(effect.trim_end_matches("Out"))),
        ("zoom" | "zoomOut", "in") => "Zoom In".into(),
        ("zoom" | "zoomOut", "out") => "Zoom Out".into(),
        ("strips" | "stripsOut", "lu") => "Left Up".into(),
        ("strips" | "stripsOut", "ru") => "Right Up".into(),
        ("strips" | "stripsOut", "ld") => "Left Down".into(),
        ("strips" | "stripsOut", "rd") => "Right Down".into(),
        (_, "horz") => "Horizontal".into(),
        (_, "vert") => "Vertical".into(),
        (_, "across") => "Across".into(),
        (_, "down") => "Down".into(),
        (_, "up") => "Up".into(),
        (_, "right") => "Right".into(),
        (_, "left") => "Left".into(),
        (_, "clockwise") => "Clockwise".into(),
        (_, "counterClockwise") => "Counterclockwise".into(),
        (_, "in") => "In".into(),
        (_, "out") => "Out".into(),
        (_, other) => option_label(other),
    }
}

fn shape_option_name(option: &str) -> &str {
    option.strip_suffix("In").or_else(|| option.strip_suffix("Out")).unwrap_or(option)
}

fn title_first(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

pub(super) fn text_build_id(build: deckcraft_model::anim::TextBuild) -> &'static str {
    match build {
        deckcraft_model::anim::TextBuild::ByParagraph => "byParagraph",
        deckcraft_model::anim::TextBuild::ByWord => "byWord",
        deckcraft_model::anim::TextBuild::ByLetter => "byLetter",
        deckcraft_model::anim::TextBuild::AsOne => "asOne",
    }
}

fn option_label(o: &str) -> String {
    match o {
        "l" => "From Left".into(),
        "r" => "From Right".into(),
        "u" => "From Top".into(),
        "d" => "From Bottom".into(),
        "horz" => "Horizontal".into(),
        "vert" => "Vertical".into(),
        "in" => "In".into(),
        "out" => "Out".into(),
        other => {
            let mut s = String::new();
            for (i, c) in other.chars().enumerate() {
                if i == 0 {
                    s.extend(c.to_uppercase());
                } else if c.is_uppercase() {
                    s.push(' ');
                    s.push(c);
                } else {
                    s.push(c);
                }
            }
            s
        }
    }
}
