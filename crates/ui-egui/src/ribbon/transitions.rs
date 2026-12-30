use super::{
    animations::marked_options,
    design::{grid_pick, tile_groups},
};
use crate::{SlideApp, icons::Icon};
use craft::menu::ribbon::{Gallery, GalleryFace, GalleryItem, GalleryMore, RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, ToggleButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, BodyCx, Entry, PopupKind, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::form::Field;
use craft::ui::layout_components::Stack;
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::pickers::Select;
use craft::ui::primitives::ContentPainterCx;
use craft::ui::runtime::commands::CommandRef;
use craft::ui::text::{NumberField, StepArrows};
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

/// What the Apply To All button sends: on a slide with a transition it is copied to every slide,
/// and on a slide with none every slide's transition is removed, as PowerPoint's button does.
/// The command alone refuses an empty source, so a scripted call cannot clear a deck by accident.
fn apply_all_params(has_transition: bool) -> Value {
    if has_transition { json!({}) } else { json!({"clear": true}) }
}

/// Opens the current slide's transition controls.
pub(crate) fn transitions(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    let cur = app.session.active().and_then(|d| d.current_slide().and_then(|s| s.transition.clone()));
    let kind = cur.as_ref().map(|t| t.kind.clone()).unwrap_or_else(|| "none".into());
    row.group(RibbonGroup::new("preview", "Preview", Icon::Preview.id().into()), |ui| {
        let playing = app.show.as_ref().is_some_and(|s| s.preview_only);
        let output = ToggleButton::new(tl!("Preview"), Bind::given(playing))
            .icon(Icon::Preview.id())
            .arrangement(Arrangement::Stacked)
            .tooltip(tl!("Play this slide's transition"))
            .show(ui);
        // PLAN: ToggleButtonOutput exposes activation through clicks; EditResponse has no clicked method.
        if output.clicks > 0 {
            play_preview(app, ui);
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
                if let Some(i) = grid_pick(
                    ui,
                    TileGrid::new("Transitions").groups(&groups).card_columns(8).thumb_size(ThumbSize::Large),
                    all.len(),
                    more_selected,
                    |i| {
                        let x = all[i];
                        Tile::new(x.1).thumb(ThumbAspect::new(1, 1), move |cx, r| paint_transition_tile(cx, r, x.0))
                    },
                ) {
                    more_pick = Some(all[i].0.to_string());
                    cx.request_close();
                }
            };
            let output = Gallery::new("Transitions", &items, selected.as_ref())
                .tiles(8, 4)
                // Wide slide-proportioned tiles so visible transition names read whole instead of truncating to 1-2 letters.
                .aspect(ThumbAspect::new(2, 1))
                .caption(CaptionPlace::Below)
                .more(GalleryMore::Body(&mut more))
                .show(ui);
            if let Some(kind) = output.picked.and_then(|i| shown.get(i).map(|x| x.0.to_string())).or(more_pick)
                && app.run("transition.set", json!({"kind": kind})).is_ok()
                && kind != "none"
                && app.ui.auto_preview_transitions
            {
                play_preview(app, ui);
            }
            let options = transition_effect_rows(&kind, cur.as_ref().map(|t| t.option.as_str()));
            let button = Button::new(tl!("Effect\nOptions"))
                .icon(Icon::EffectOptions.id())
                .arrangement(Arrangement::Stacked)
                .enabled(!options.is_empty())
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new(tl!("Effect Options")).opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                for &(option, on) in &options {
                    if MenuItem::new(deckcraft_model::anim::transition_option_label(&kind, option)).radio_mark(on).show(ui).ran
                        && app.run("transition.options", json!({"option": option})).is_ok()
                        && kind != "none"
                        && app.ui.auto_preview_transitions
                    {
                        play_preview(app, ui);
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
        let other = Entry::new(SoundChoice::Other, tl!("Other Sound…")).stepped(false);
        entries.push(if app.host.files().can_pick() { other } else { other.disabled_reason(tl!("Choosing a sound file needs the desktop app")) });
        let mut field = Field::new(tl!("Sound")).id_salt("sound").show(ui, |ui, _| {
            Select::new(tl!("Sound"), Bind::given(value.clone()), &entries).placeholder(name.clone()).show(ui).events.committed().cloned()
        });
        let looping = cur.as_ref().is_some_and(|t| t.sound_loop);
        if let Some(choice) = field.settle(|_, value| value.take()).flatten() {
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
    });
    row.group(RibbonGroup::new("timing", "Timing", Icon::Duration.id().into()), |ui| {
        // Duration, On Mouse Click and After stand in three rows, as the old ribbon stacked them.
        Stack::new().show(ui, |ui, _| timing(app, ui, cur.as_ref()));
    });
    row.group(RibbonGroup::new("apply", "Apply To All", Icon::ApplyToAll.id().into()), |ui| {
        Button::command(CommandRef::with_params("transition.applyAll", apply_all_params(cur.is_some())))
            .label(tl!("Apply\nTo All"))
            .icon(Icon::ApplyToAll.id())
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
}

/// The Timing group's labelled Duration field, On Mouse Click, and the After check box with its field, over the
/// current transition `cur`.
fn timing(app: &mut SlideApp, ui: &mut Ui, cur: Option<&deckcraft_model::Transition>) {
    let duration = cur.map(|t| t.duration_ms as f64 / 1000.0).unwrap_or(1.0);
    let mut field = Field::new(tl!("Duration")).id_salt("duration").show(ui, |ui, _| {
        NumberField::new(tl!("Duration"), Bind::given(Some(duration)))
            .range(0.0..=f64::MAX)
            .step(0.25)
            .unit("s")
            .step_arrows(StepArrows::Trailing)
            .show(ui)
            .events
            .committed()
            .copied()
            .flatten()
    });
    if let Some(seconds) = field.settle(|_, value| value.take()).flatten() {
        let _ = app.run("transition.timing", json!({"duration": (seconds * 1000.0).round() as u64}));
    }
    let click = cur.is_none_or(|t| t.advance_on_click);
    let output = Checkbox::new(Bind::given(click)).label(tl!("On Mouse Click")).show(ui);
    if let Some(click) = output.events.committed() {
        let _ = app.run("transition.timing", json!({"onClick": click}));
    }
    ui.horizontal(|ui| {
        let after = cur.and_then(|t| t.advance_after_ms);
        let output = Checkbox::new(Bind::given(after.is_some())).label(tl!("After:")).show(ui);
        if let Some(on) = output.events.committed() {
            let _ = app.run("transition.timing", json!({"after": if *on { json!(after.unwrap_or(0)) } else { Value::Null }}));
        }
        let output = NumberField::new(tl!("After"), Bind::given(Some(after.unwrap_or(0) as f64 / 1000.0)))
            .range(0.0..=f64::MAX)
            .step(1.0)
            .unit("s")
            .step_arrows(StepArrows::Trailing)
            .show(ui);
        if let Some(seconds) = output.events.committed().and_then(|value| *value) {
            let _ = app.run("transition.timing", json!({"after": (seconds * 1000.0).round() as u64}));
        }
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

/// Plays the selected slide's transition (Preview, or picking a transition or an effect option
/// with automatic preview on, #1655): a Reading View show at that slide that only runs the
/// transition and then closes.
fn play_preview(app: &mut SlideApp, ui: &Ui) {
    let to = app.session.active().map(|d| d.selection.slide).unwrap_or(0);
    app.start_show(to, true);
    let now = ui.input(|i| i.time);
    if let (Some(s), Some(d)) = (app.show.as_mut(), app.session.active()) {
        s.start_transition_preview(&d.doc, now);
    }
}

#[cfg(test)]
mod tests {
    use deckcraft_engine::Session;
    use egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use serde_json::json;

    /// The Apply To All button on a slide with no transition removes every slide's transition,
    /// and on a slide with one copies it, where the bare command refuses the empty source.
    #[test]
    fn apply_to_all_from_a_slide_without_a_transition_clears_every_slide() {
        let mut s = Session::with_new();
        s.execute("transition.set", &json!({"kind": "fade"})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        let has = |s: &Session| s.active().unwrap().current_slide().unwrap().transition.is_some();
        assert!(!has(&s), "the new slide has no transition");
        assert!(s.execute("transition.applyAll", &json!({})).is_err());
        s.execute("transition.applyAll", &super::apply_all_params(has(&s))).unwrap();
        assert!(s.active().unwrap().doc.slides.iter().all(|sl| sl.transition.is_none()));

        s.execute("transition.set", &json!({"kind": "fade"})).unwrap();
        s.execute("transition.applyAll", &super::apply_all_params(has(&s))).unwrap();
        assert!(s.active().unwrap().doc.slides.iter().all(|sl| sl.transition.as_ref().is_some_and(|t| t.kind == "fade")));
    }

    #[test]
    fn transition_gallery_tiles_are_wide_enough_for_captions() {
        let mut h = crate::test_harness::harness_with(
            Session::with_new(),
            crate::Services::default(),
            Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
            |_| {},
        );
        h.state_mut().ui.tab = "Transitions".into();
        h.run_steps(4);
        for label in ["None", "Morph", "Fade", "Push", "Wipe", "Split", "Reveal", "Cut"] {
            let rect = h.get_by_role_and_label(Role::RadioButton, label).rect();
            assert!(rect.width() >= 48.0, "transition tile {label:?} is only {} px wide", rect.width());
        }
        assert!(h.query_by_label("Scroll ribbon right").is_none(), "Transitions ribbon fits within 1440 px without scrolling");
    }
}
