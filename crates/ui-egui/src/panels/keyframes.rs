//! The keyframe timeline of a keyframes effect, docked under the canvas: on the left the shape's
//! values at the playhead and the keyframe navigator, on the right a ruler whose playhead holds
//! the canvas at that moment of the effect and a lane with the effect's keyframes. Every change
//! runs a command.

use craft::behavior::{EditEvent, Selection, SelectionChange};
use craft::timeline::ui::{KeyframeId, KeyframeInterpolation, KeyframeLane, KeyframeMark, KeyframeNavigator, TimelineRuler, TimelineView};
use craft::timeline::{FrameRate, Tick, TimeDisplay, TimeFormat, TimeRange, TimeView};
use craft::ui::contract::{Bind, Entry, FieldLayout, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::{UnitKind, Word};
use craft::ui::text::{NumberField, StepArrows};
use deckcraft_model::anim::{KEYFRAMES_EFFECT, KeyEase, Keyframe};
use egui::Ui;
use serde_json::{Value, json};

use super::run;
use crate::SlideApp;

/// The keyframe timeline's own state: its playhead (in the effect's time), key selection and zoom.
#[derive(Default)]
pub struct KeyTimeline {
    /// `(document, slide, effect)` the state belongs to; another effect starts afresh.
    owner: Option<(u64, usize, usize)>,
    playhead: Tick,
    selection: Vec<KeyframeId>,
    view: Option<TimeView>,
    /// The fitted view last shown: while the view is still that one, it refits to the room.
    fitted: Option<TimeView>,
    /// The playhead was moved: the canvas shows the slide at that moment.
    scrubbing: bool,
    /// The pane's height, once resized.
    pub(crate) height: Option<f32>,
}

/// The pane's height until resized.
pub(crate) const HEIGHT: f32 = 240.0;
/// Width of the values column beside the timeline.
const VALUES_WIDTH: f32 = 250.0;

/// The keyframes effect the timeline shows: the one picked in the Animation Pane, else the first
/// keyframes effect of a selected shape on the current slide.
pub(crate) fn shown(app: &SlideApp) -> Option<usize> {
    let st = app.session.active()?;
    if st.selection.target != deckcraft_engine::Target::Slides {
        return None;
    }
    let slide = st.current_slide()?;
    let keyed = |i: &usize| slide.animations.get(*i).is_some_and(|a| a.effect == KEYFRAMES_EFFECT);
    app.anim_pane
        .picked_on(st.uid, st.selection.slide)
        .filter(|i| keyed(i) && slide.animations.get(*i).is_some_and(|a| st.selection.shapes.contains(&a.shape)))
        .or_else(|| (0..slide.animations.len()).find(|i| keyed(i) && st.selection.shapes.contains(&slide.animations[*i].shape)))
}

/// Room after the last key, so a key can be added past it.
const TAIL_SECS: f64 = 1.0;

fn ms_of(t: Tick) -> u32 {
    (t.seconds() * 1000.0).round().clamp(0.0, 600_000.0) as u32
}

fn tick_of(ms: u32) -> Tick {
    Tick::from_seconds_f64(f64::from(ms) / 1000.0)
}

fn interpolation(e: KeyEase) -> KeyframeInterpolation {
    match e {
        KeyEase::Linear => KeyframeInterpolation::Linear,
        KeyEase::EaseIn => KeyframeInterpolation::EaseIn,
        KeyEase::EaseOut => KeyframeInterpolation::EaseOut,
        KeyEase::EaseInOut => KeyframeInterpolation::AutoBezier,
        KeyEase::Hold => KeyframeInterpolation::Hold,
    }
}

/// One value row: a labelled number field; the committed value when it changed.
fn number(ui: &mut Ui, label: &'static str, value: f64, step: f64, unit: UnitKind) -> Option<f64> {
    let mut field = Field::new(Word::plain(label)).layout(FieldLayout::Beside).id_salt(("keyframe", label)).show(ui, |ui, _| {
        NumberField::new(Word::plain(label), Bind::given(Some(value))).step(step).unit_kind(unit).step_arrows(StepArrows::Trailing).show(ui)
    });
    field.settle(|_, output| output.events.committed().copied().flatten()).flatten().filter(|v| (*v - value).abs() > 1e-9)
}

/// Shows the keyframe timeline of effect `index` (a keyframes effect) of the current slide.
pub(crate) fn keyframes(app: &mut SlideApp, ui: &mut Ui, index: usize) {
    let Some(st) = app.session.active() else { return };
    let Some(slide) = st.current_slide() else { return };
    let Some(effect) = slide.animations.get(index).filter(|a| a.effect == KEYFRAMES_EFFECT) else { return };
    let owner = (st.uid, st.selection.slide, index);
    let name = st
        .shapes()
        .iter()
        .find(|sh| sh.id == effect.shape)
        .map(|sh| sh.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("Shape {}", effect.shape));
    let keys: Vec<Keyframe> = effect.keyframes.clone();
    let start = deckcraft_anim::Timeline::new(slide, st.doc.slide_size.width, st.doc.slide_size.height).start_of(index);
    let state = &mut app.anim_pane.keys;
    if state.owner != Some(owner) {
        *state = KeyTimeline { owner: Some(owner), height: state.height, ..Default::default() };
    }
    let end_ms = keys.last().map_or(0, |k| k.at_ms);
    let end = Tick::from_seconds_f64(f64::from(end_ms) / 1000.0 + TAIL_SECS);
    let mut playhead = state.playhead.clamp(Tick::ZERO, end);
    let at = ms_of(playhead);
    let marks: Vec<KeyframeMark> =
        keys.iter().map(|k| KeyframeMark::new(KeyframeId::new(u64::from(k.at_ms)), tick_of(k.at_ms), interpolation(k.ease))).collect();
    let selection = Selection::new(state.selection.clone(), state.selection.last().copied(), None);
    // Until zoomed or scrolled, the whole effect fits the room beside the values.
    let fit = TimeView::fit(TimeRange::new(Tick::ZERO, end), (ui.available_width() - VALUES_WIDTH).clamp(120.0, 4000.0), 0.0);
    let mut view = match state.view {
        Some(v) if state.fitted != Some(v) => v,
        _ => fit,
    };
    let now = deckcraft_anim::keyframe_state(&keys, f64::from(at));
    let here = keys.iter().find(|k| k.at_ms == at).copied();
    let (before, after) = (keys.iter().any(|k| k.at_ms < at), keys.iter().any(|k| k.at_ms > at));

    let mut commands: Vec<(&'static str, Value)> = Vec::new();
    let mut moved_playhead = false;
    let format = TimeFormat::timecode(FrameRate::FPS_30).display(TimeDisplay::Seconds);
    Row::new().show(ui, |ui, _| {
        // The values column: the shape, the navigator, and its values at the playhead.
        Stack::new().show(ui, |ui, _| {
            ui.set_width(VALUES_WIDTH);
            Text::new(name.clone()).show(ui);
            Row::new().show(ui, |ui, _| {
                let nav = KeyframeNavigator::new("Keyframe navigator", before, after, here.is_some()).show(ui);
                if nav.previous {
                    if let Some(k) = keys.iter().rev().find(|k| k.at_ms < at) {
                        playhead = tick_of(k.at_ms);
                        moved_playhead = true;
                    }
                } else if nav.next {
                    if let Some(k) = keys.iter().find(|k| k.at_ms > at) {
                        playhead = tick_of(k.at_ms);
                        moved_playhead = true;
                    }
                } else if nav.toggle {
                    commands.push(match here {
                        Some(_) => ("animation.keyframeRemove", json!({"index": index, "at": at})),
                        None => ("animation.keyframe", json!({"index": index, "at": at})),
                    });
                }
                Text::new(format!("{:.2} s", f64::from(at) / 1000.0)).shade(Shade::Muted).show(ui);
            });
            // Changing a value sets the keyframe at the playhead, or adds one there.
            let mut set = |key: &str, v: f64| commands.push(("animation.keyframe", json!({"index": index, "at": at, key: v})));
            if let Some(v) = number(ui, "X", now.offset_x, 1.0, UnitKind::Points) {
                set("x", v);
            }
            if let Some(v) = number(ui, "Y", now.offset_y, 1.0, UnitKind::Points) {
                set("y", v);
            }
            if let Some(v) = number(ui, "Width scale", now.scale_x * 100.0, 1.0, UnitKind::Percent) {
                set("scaleX", v / 100.0);
            }
            if let Some(v) = number(ui, "Height scale", now.scale_y * 100.0, 1.0, UnitKind::Percent) {
                set("scaleY", v / 100.0);
            }
            if let Some(v) = number(ui, "Rotation", now.rotate, 1.0, UnitKind::Degrees) {
                set("rotate", v);
            }
            if let Some(v) = number(ui, "Opacity", now.opacity * 100.0, 1.0, UnitKind::Percent) {
                set("opacity", (v / 100.0).clamp(0.0, 1.0));
            }
            if let Some(k) = here {
                let eases = [
                    ("Linear", KeyEase::Linear),
                    ("Ease In", KeyEase::EaseIn),
                    ("Ease Out", KeyEase::EaseOut),
                    ("Ease In and Out", KeyEase::EaseInOut),
                    ("Hold", KeyEase::Hold),
                ];
                let entries: Vec<_> = eases.iter().map(|(name, e)| Entry::new(e.name().to_owned(), Word::plain(name))).collect();
                let current = k.ease.name().to_owned();
                let mut field = Field::new(Word::plain("To next keyframe"))
                    .layout(FieldLayout::Beside)
                    .id_salt("keyframe_ease")
                    .show(ui, |ui, _| Select::new(Word::plain("To next keyframe"), Bind::given(current.clone()), &entries).show(ui));
                if let Some(picked) = field.settle(|_, output| output.events.committed().cloned()).flatten().filter(|p| *p != current) {
                    commands.push(("animation.keyframe", json!({"index": index, "at": at, "ease": picked})));
                }
            } else {
                Text::new(Word::plain("No keyframe at the playhead: changing a value adds one.")).shade(Shade::Muted).show(ui);
            }
            if start.is_none() {
                Text::new(Word::plain("A triggered effect has no place on the slide's timeline, so the canvas can't show it at the playhead."))
                    .shade(Shade::Muted)
                    .show(ui);
            }
        });
        // The time area: the ruler with the playhead and the keyframe lane.
        Stack::new().fill_width().show(ui, |ui, _| {
            let shown = TimelineView::new("Keyframe timeline", Bind::bound(&mut view), format, end).strip().show(ui, |ui, _| {
                let ruler = TimelineRuler::new("Playhead", Bind::bound(&mut playhead)).show(ui);
                let lane = KeyframeLane::new("Keyframes", &marks, &selection).playhead(playhead).bounds(TimeRange::new(Tick::ZERO, end)).show(ui);
                (ruler.playhead.events.value().is_some(), lane)
            });
            let Some((scrubbed, lane)) = shown.inner else { return };
            moved_playhead |= scrubbed;
            if let Some(change) = &lane.select {
                let sel = &mut app.anim_pane.keys.selection;
                match change {
                    SelectionChange::Set(ids) => *sel = ids.clone(),
                    SelectionChange::Toggle(id) => {
                        if let Some(i) = sel.iter().position(|x| x == id) {
                            sel.remove(i);
                        } else {
                            sel.push(*id);
                        }
                    }
                    SelectionChange::Clear => sel.clear(),
                    _ => {}
                }
            }
            let moving: Vec<u32> = app.anim_pane.keys.selection.iter().filter_map(|id| u32::try_from(id.get()).ok()).collect();
            if let Some(EditEvent::Commit { after: delta, .. } | EditEvent::Set { after: delta, .. }) = &lane.delta {
                let shift = |ms: u32| ms_of(tick_of(ms) + *delta);
                // Later keys first when moving right (earlier first when moving left), so no key lands on one still to move.
                let mut order = moving.clone();
                order.sort_unstable();
                if delta.0 > 0 {
                    order.reverse();
                }
                for ms in order {
                    commands.push(("animation.keyframeMove", json!({"index": index, "at": ms, "to": shift(ms)})));
                }
                app.anim_pane.keys.selection = moving.iter().map(|ms| KeyframeId::new(u64::from(shift(*ms)))).collect();
            }
            if lane.delete {
                for ms in &moving {
                    commands.push(("animation.keyframeRemove", json!({"index": index, "at": ms})));
                }
                app.anim_pane.keys.selection.clear();
            }
            if let Some(id) = lane.double_clicked {
                playhead = Tick::from_seconds_f64(id.get() as f64 / 1000.0);
                moved_playhead = true;
            }
        });
    });

    let state = &mut app.anim_pane.keys;
    state.playhead = playhead;
    state.view = Some(view);
    state.fitted = Some(fit);
    state.scrubbing |= moved_playhead;
    let scrubbing = state.scrubbing;
    let edited = !commands.is_empty();
    for (id, params) in commands {
        run(app, id, params);
    }
    // The canvas shows the slide at the playhead while the timeline is being worked; an edit
    // replaces the slide (which ends the preview), so hold it again on the new slide.
    if let Some(start) = start
        && scrubbing
        && (moved_playhead || edited || !app.anim_preview_active())
    {
        // A held preview keeps the timeline it started with: start it again on the edited slide.
        if edited {
            app.stop_anim_preview();
        }
        let _ = app.hold_anim_preview(Some(start + playhead.seconds()));
    }
}

/// The canvas leaves the playhead: the timeline stops holding the preview.
pub(crate) fn release(app: &mut SlideApp) {
    if std::mem::take(&mut app.anim_pane.keys.scrubbing) {
        app.stop_anim_preview();
    }
}
