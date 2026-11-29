use super::{
    animations::marked_options,
    design::{grid_pick, tile_groups},
};
use crate::{SlideApp, icons::Icon};
use craft::menu::ribbon::{Gallery, GalleryFace, GalleryItem, GalleryMore, RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, ToggleButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, BodyCx, Entry, PopupKind, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::list::ThumbAspect;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::pickers::Select;
use craft::ui::primitives::ContentPainterCx;
use craft::ui::text::NumberField;
use craft::ui::tile_grid::{CaptionPlace, Tile, TileGrid};
use egui::{CornerRadius, Rect, Stroke, Ui, pos2, vec2};
use serde_json::{Value, json};

#[derive(Clone, PartialEq)]
enum SoundChoice {
    None,
    Stop,
    Builtin(&'static str),
    Other,
    Stored,
}

/// Opens the current slide's transition controls.
pub(crate) fn transitions(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    let cur = app.session.active().and_then(|d| d.current_slide().and_then(|s| s.transition.clone()));
    let kind = cur.as_ref().map(|t| t.kind.clone()).unwrap_or_else(|| "none".into());
    row.group(RibbonGroup::new("preview", "Preview", Icon::Preview.id().into()), |ui| {
        let playing = app.show.as_ref().is_some_and(|s| s.preview_only);
        let output = ToggleButton::new("Preview", Bind::given(playing))
            .icon(Icon::Preview.id())
            .arrangement(Arrangement::Stacked)
            .tooltip("Play this slide's transition")
            .show(ui);
        // PLAN: ToggleButtonOutput exposes activation through clicks; EditResponse has no clicked method.
        if output.clicks > 0 {
            let to = app.session.active().map(|d| d.selection.slide).unwrap_or(0);
            app.start_show(to, true);
            let now = ui.input(|i| i.time);
            if let (Some(show), Some(doc)) = (app.show.as_mut(), app.session.active()) {
                show.start_transition_preview(&doc.doc, now);
            }
        }
    });
    row.group(RibbonGroup::new("transitions", "Transition to This Slide", Icon::EffectOptions.id().into()), |ui| {
        ui.horizontal(|ui| {
            let list = deckcraft_model::anim::TRANSITIONS;
            let shown: Vec<_> = list.iter().take(12).collect();
            let cats = ["Subtle", "Exciting", "Dynamic Content"];
            let all: Vec<_> = cats.iter().flat_map(|cat| list.iter().filter(move |x| x.2 == *cat)).collect();
            let selected = shown.iter().position(|x| x.0 == kind);
            let more_selected = all.iter().position(|x| x.0 == kind);
            let sections: Vec<_> = cats.iter().map(|cat| (*cat, all.iter().filter(|x| x.2 == *cat).count())).collect();
            let groups = tile_groups(&sections);
            let paints: Vec<Box<dyn Fn(&ContentPainterCx, Rect) + '_>> = shown
                .iter()
                .map(|x| Box::new(move |cx: &ContentPainterCx, r| paint_transition_tile(cx, r, x.0)) as Box<dyn Fn(&ContentPainterCx, Rect)>)
                .collect();
            let items: Vec<_> = shown
                .iter()
                .zip(&paints)
                .enumerate()
                .map(|(i, (x, paint))| GalleryItem { key: i, label: x.1.into(), face: GalleryFace::Paint(&**paint) })
                .collect();
            let mut more_pick = None;
            let mut more = |ui: &mut Ui, cx: &mut BodyCx<'_>| {
                if let Some(i) = grid_pick(ui, TileGrid::new("Transitions").groups(&groups).card_columns(8), all.len(), more_selected, |i| {
                    let x = all[i];
                    Tile::new(x.1).thumb(ThumbAspect::new(1, 1), move |cx, r| paint_transition_tile(cx, r, x.0))
                }) {
                    more_pick = Some(all[i].0.to_string());
                    cx.request_close();
                }
            };
            let output = Gallery::new("Transitions", &items, selected.as_ref())
                .tiles(8, 4)
                .caption(CaptionPlace::Below)
                .more(GalleryMore::Body(&mut more))
                .show(ui);
            if let Some(kind) = output.picked.and_then(|i| shown.get(i).map(|x| x.0.to_string())).or(more_pick) {
                let _ = app.run("transition.set", json!({"kind": kind}));
            }
            let options = transition_effect_rows(&kind, cur.as_ref().map(|t| t.option.as_str()));
            let button = Button::new("Effect\nOptions")
                .icon(Icon::EffectOptions.id())
                .arrangement(Arrangement::Stacked)
                .enabled(!options.is_empty())
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new("Effect Options").opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                for &(option, on) in &options {
                    if MenuItem::new(deckcraft_model::anim::transition_option_label(&kind, option)).radio_mark(on).show(ui).ran {
                        let _ = app.run("transition.options", json!({"option": option}));
                    }
                }
            });
        });
    });
    row.group(RibbonGroup::new("sound", "Sound", Icon::Sound.id().into()), |ui| {
        let stop = cur.as_ref().is_some_and(|t| t.stop_sound);
        let has_sound = cur.as_ref().is_some_and(|t| t.sound.is_some());
        let name = cur
            .as_ref()
            .and_then(|t| t.sound)
            .and_then(|m| app.session.active().and_then(|d| d.doc.media(m).map(|item| item.name.trim_end_matches(".wav").to_string())))
            .unwrap_or_else(|| if stop { "[Stop Previous Sound]".into() } else { "[No Sound]".into() });
        let value = if has_sound {
            SoundChoice::Stored
        } else if stop {
            SoundChoice::Stop
        } else {
            SoundChoice::None
        };
        let mut entries =
            vec![Entry::new(SoundChoice::None, "[No Sound]"), Entry::new(SoundChoice::Stop, "[Stop Previous Sound]"), Entry::separator()];
        entries.extend(deckcraft_engine::sounds::BUILTIN.into_iter().map(|(id, label)| Entry::new(SoundChoice::Builtin(id), label)));
        entries.push(Entry::separator());
        let other = Entry::new(SoundChoice::Other, "Other Sound…").stepped(false);
        entries.push(if app.host.files().can_pick() { other } else { other.disabled_reason("Choosing a sound file needs the desktop app") });
        let output = Select::new("Sound:", Bind::given(value), &entries).placeholder(name).show(ui);
        let looping = cur.as_ref().is_some_and(|t| t.sound_loop);
        if let Some(choice) = output.events.committed() {
            match choice {
                SoundChoice::None => {
                    let _ = app.run("transition.sound", json!({"none": true}));
                }
                SoundChoice::Stop => {
                    let _ = app.run("transition.sound", json!({"stopPrevious": true}));
                }
                SoundChoice::Builtin(id) => {
                    let _ = app.run("transition.sound", json!({"builtin": id, "loop": looping}));
                }
                SoundChoice::Other => app.pick_transition_sound(),
                SoundChoice::Stored => {}
            }
        }
        let output = Checkbox::new(Bind::given(looping)).label("Loop Until Next Sound").enabled(has_sound).show(ui);
        if let Some(looping) = output.events.committed() {
            let _ = app.run("transition.sound", json!({"loop": looping}));
        }
    });
    row.group(RibbonGroup::new("timing", "Timing", Icon::Duration.id().into()), |ui| {
        let duration = cur.as_ref().map(|t| t.duration_ms as f64 / 1000.0).unwrap_or(1.0);
        let output = NumberField::new("Duration:", Bind::given(Some(duration))).range(0.0..=f64::MAX).step(0.25).unit("s").show(ui);
        if let Some(seconds) = output.events.committed().and_then(|value| *value) {
            let _ = app.run("transition.timing", json!({"duration": (seconds * 1000.0).round() as u64}));
        }
        let click = cur.as_ref().is_none_or(|t| t.advance_on_click);
        let output = Checkbox::new(Bind::given(click)).label("On Mouse Click").show(ui);
        if let Some(click) = output.events.committed() {
            let _ = app.run("transition.timing", json!({"onClick": click}));
        }
        ui.horizontal(|ui| {
            let after = cur.as_ref().and_then(|t| t.advance_after_ms);
            let output = Checkbox::new(Bind::given(after.is_some())).label("After:").show(ui);
            if let Some(on) = output.events.committed() {
                let _ = app.run("transition.timing", json!({"after": if *on { json!(after.unwrap_or(0)) } else { Value::Null }}));
            }
            let output =
                NumberField::new("After", Bind::given(Some(after.unwrap_or(0) as f64 / 1000.0))).range(0.0..=f64::MAX).step(1.0).unit("s").show(ui);
            if let Some(seconds) = output.events.committed().and_then(|value| *value) {
                let _ = app.run("transition.timing", json!({"after": (seconds * 1000.0).round() as u64}));
            }
        });
    });
<<<<<<< HEAD
    row.group(RibbonGroup::new("apply", "Apply To All", Icon::ApplyToAll.id().into()), |ui| {
        Button::command("transition.applyAll").label("Apply\nTo All").icon(Icon::ApplyToAll.id()).arrangement(Arrangement::Stacked).show(ui);
=======
    group(ui, |ui| {
        let selected = cur.as_ref().map(|t| t.option.as_str());
        let rows = transition_effect_rows(&kind, selected);
        let r = big_button(ui, Icon::EffectOptions, "Effect\nOptions", !rows.is_empty());
        egui::Popup::menu(&r).show(|ui| {
            for &(o, on) in &rows {
                if ui.selectable_label(on, deckcraft_model::anim::transition_option_label(&kind, o)).clicked() {
                    run(app, "transition.options", json!({"option": o}));
                    ui.close();
                }
            }
        });
    });
    group(ui, |ui| {
        // Sound in its own column, so the timing column keeps its three rows.
        rows(ui, |ui| {
            ui.horizontal(|ui| {
                let field = ui.label("Sound:");
                let stop = cur.as_ref().is_some_and(|t| t.stop_sound);
                let name = cur
                    .as_ref()
                    .and_then(|t| t.sound)
                    .and_then(|m| app.session.active().and_then(|d| d.doc.media(m).map(|i| i.name.trim_end_matches(".wav").to_string())))
                    .unwrap_or_else(|| if stop { "[Stop Previous Sound]".into() } else { "[No Sound]".into() });
                let combo = egui::ComboBox::from_id_salt("transition_sound").width(140.0).selected_text(name).show_ui(ui, |ui| {
                    let none = cur.as_ref().is_none_or(|t| t.sound.is_none() && !t.stop_sound);
                    if ui.selectable_label(none, "[No Sound]").clicked() {
                        run(app, "transition.sound", json!({"none": true}));
                    }
                    if ui.selectable_label(stop, "[Stop Previous Sound]").clicked() {
                        run(app, "transition.sound", json!({"stopPrevious": true}));
                    }
                    ui.separator();
                    for (id, label) in deckcraft_engine::sounds::BUILTIN {
                        if ui.button(label).clicked() {
                            let lp = cur.as_ref().is_some_and(|t| t.sound_loop);
                            run(app, "transition.sound", json!({"builtin": id, "loop": lp}));
                        }
                    }
                    ui.separator();
                    let can_pick = app.services.pick_open.is_some();
                    let r = ui.add_enabled(can_pick, egui::Button::new("Other Sound…"));
                    if r.clicked() {
                        app.pick_transition_sound();
                    }
                    r.on_disabled_hover_text("Choosing a sound file needs the desktop app");
                    ui.separator();
                    let has = cur.as_ref().is_some_and(|t| t.sound.is_some());
                    let mut lp = cur.as_ref().is_some_and(|t| t.sound_loop);
                    if ui.add_enabled(has, egui::Checkbox::new(&mut lp, "Loop Until Next Sound")).changed() {
                        run(app, "transition.sound", json!({"loop": lp}));
                    }
                });
                let _ = combo.response.labelled_by(field.id);
            });
        });
        rows(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Duration:");
                let d = cur.as_ref().map(|t| t.duration_ms as f64 / 1000.0).unwrap_or(1.0);
                if let Some(v) = widgets::spinner(ui, "tdur", "Duration", d, 0.25, "", 46.0) {
                    run(app, "transition.timing", json!({"duration": (v.max(0.0) * 1000.0).round() as u64}));
                }
            });
            ui.horizontal(|ui| {
                let mut click = cur.as_ref().is_none_or(|t| t.advance_on_click);
                if ui.checkbox(&mut click, "On Mouse Click").changed() {
                    run(app, "transition.timing", json!({"onClick": click}));
                }
            });
            ui.horizontal(|ui| {
                let after = cur.as_ref().and_then(|t| t.advance_after_ms);
                let mut on = after.is_some();
                if ui.checkbox(&mut on, "After:").changed() {
                    run(app, "transition.timing", json!({"after": if on { json!(after.unwrap_or(0)) } else { Value::Null }}));
                }
                if let Some(v) = widgets::spinner(ui, "tafter", "After", after.unwrap_or(0) as f64 / 1000.0, 1.0, "", 46.0) {
                    run(app, "transition.timing", json!({"after": (v.max(0.0) * 1000.0).round() as u64}));
                }
            });
        });
        big(app, ui, Icon::ApplyToAll, "Apply\nTo All", "transition.applyAll", json!({}));
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    });
}

fn paint_transition_tile(cx: &ContentPainterCx<'_>, r: Rect, id: &str) {
    let p = &cx.painter;
    let (accent, well, sunken, border, on_accent) = cx.with_draw(|draw| {
        (
            draw.role(|c| c.accent.solid).egui(),
            draw.role(|c| c.state.selected).egui(),
            draw.role(|c| c.surface.sunken).egui(),
            draw.role(|c| c.line.border).egui(),
            draw.role(|c| c.text.on_accent).egui(),
        )
    });
    let pic = Rect::from_min_size(r.min + vec2(4.0, 2.0), vec2(r.width() - 8.0, r.height() - 4.0));
    p.rect_filled(pic, CornerRadius::same(2), well);
    match id {
        "none" => {
            p.rect_filled(pic, CornerRadius::same(2), sunken);
        }
        "fade" | "dissolve" | "flash" => {
            p.rect_filled(pic, CornerRadius::same(2), accent.gamma_multiply(0.5));
        }
        "push" | "cover" | "uncover" | "pan" | "conveyor" => {
            p.rect_filled(Rect::from_min_max(pos2(pic.center().x, pic.min.y), pic.max), CornerRadius::same(2), accent);
            p.arrow(pos2(pic.center().x + 10.0, pic.center().y), vec2(-12.0, 0.0), Stroke::new(1.5, on_accent));
        }
        "wipe" | "reveal" => {
            p.rect_filled(Rect::from_min_max(pic.min, pos2(pic.center().x, pic.max.y)), CornerRadius::same(2), accent);
        }
        "split" | "doors" | "window" | "curtains" => {
            p.rect_filled(
                Rect::from_min_max(pos2(pic.min.x + pic.width() * 0.3, pic.min.y), pos2(pic.max.x - pic.width() * 0.3, pic.max.y)),
                CornerRadius::ZERO,
                accent,
            );
        }
        "randomBar" | "blinds" | "comb" | "shred" => {
            for k in 0..5 {
                let x = pic.min.x + k as f32 * pic.width() / 5.0;
                p.rect_filled(Rect::from_min_size(pos2(x, pic.min.y), vec2(pic.width() / 10.0, pic.height())), CornerRadius::ZERO, accent);
            }
        }
        "checker" | "honeycomb" | "glitter" | "fracture" => {
            for k in 0..12 {
                if k % 2 == (k / 4) % 2 {
                    let x = pic.min.x + (k % 4) as f32 * pic.width() / 4.0;
                    let y = pic.min.y + (k / 4) as f32 * pic.height() / 3.0;
                    p.rect_filled(Rect::from_min_size(pos2(x, y), vec2(pic.width() / 4.0, pic.height() / 3.0)), CornerRadius::ZERO, accent);
                }
            }
        }
        "shape" | "zoom" | "ripple" | "vortex" | "clock" => {
            p.circle_filled(pic.center(), pic.height() * 0.38, accent);
        }
        "morph" => {
            p.circle_filled(pos2(pic.min.x + pic.width() * 0.3, pic.center().y), pic.height() * 0.25, accent);
            p.rect_filled(
                Rect::from_center_size(pos2(pic.max.x - pic.width() * 0.3, pic.center().y), vec2(pic.height() * 0.45, pic.height() * 0.45)),
                CornerRadius::same(2),
                accent.gamma_multiply(0.7),
            );
        }
        _ => {
            // Fake 3-D: a tilted card.
            let pts = vec![
                pos2(pic.min.x + 6.0, pic.min.y + 4.0),
                pos2(pic.max.x - 3.0, pic.min.y + 1.0),
                pos2(pic.max.x - 3.0, pic.max.y - 1.0),
                pos2(pic.min.x + 6.0, pic.max.y - 4.0),
            ];
            p.add(egui::Shape::convex_polygon(pts, accent, Stroke::NONE));
        }
    }
    p.rect_stroke(pic, CornerRadius::same(2), Stroke::new(1.0, border), egui::StrokeKind::Inside);
}

/// One row of Transitions ▸ Effect Options: the stored option and whether it is the current one.
pub(super) fn transition_effect_rows(kind: &str, current: Option<&str>) -> Vec<(&'static str, bool)> {
    let opts = deckcraft_model::anim::TRANSITIONS.iter().find(|x| x.0 == kind).map(|x| x.4).unwrap_or(&[]);
    marked_options(opts, current)
}
