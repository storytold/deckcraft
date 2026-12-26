//! The keyframe timeline of a keyframes effect, docked under the canvas: on the left the shape's
//! values at the playhead and the keyframe navigator, on the right a ruler whose playhead holds
//! the canvas at that moment of the effect and a lane with the effect's keyframes. Every change
//! runs a command. A right click on the lane opens the keyframe's menu: pictures, videos, sounds
//! and effects that come in at that moment, its easing, copying its values, and more.

use craft::behavior::{EditEvent, Selection, SelectionChange};
use craft::timeline::clock::FollowMode;
use craft::timeline::ui::{KeyframeId, KeyframeInterpolation, KeyframeLane, KeyframeMark, KeyframeNavigator, TimelineRuler, TimelineView};
use craft::timeline::{FrameRate, Tick, TimeDisplay, TimeFormat, TimeRange, TimeView};
use craft::ui::contract::{Bind, Entry, FieldLayout, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::{UnitKind, Word};
use craft::ui::text::{NumberField, StepArrows};
use deckcraft_model::anim::{ANIMATIONS, KEYFRAMES_EFFECT, KeyEase, Keyframe};
use deckcraft_model::{ShapeId, ShapeKind};
use egui::Ui;
use serde_json::{Value, json};

use super::run;
use crate::SlideApp;

/// The keyframe timeline's own state: its playhead (in the effect's time), key selection and zoom.
#[derive(Default)]
pub struct KeyTimeline {
    /// `(document, slide, effect, its shape)` the state belongs to; another effect (or another
    /// one moved into the same place) starts afresh.
    owner: Option<(u64, usize, usize, ShapeId)>,
    /// The key times last shown, to notice keys that moved outside this timeline.
    seen: Vec<u32>,
    /// This timeline moved or removed keys itself, so its selection already follows them.
    own_edit: bool,
    playhead: Tick,
    selection: Vec<KeyframeId>,
    view: Option<TimeView>,
    /// The fitted view last shown: while the view is still that one, it refits to the room.
    fitted: Option<TimeView>,
    /// The playhead was moved: the canvas shows the slide at that moment.
    scrubbing: bool,
    /// A keyframe time to put the playhead on, from outside the timeline (a mark on the slide).
    jump: Option<u32>,
    /// The pane's height, once resized.
    pub(crate) height: Option<f32>,
    /// The keyframe (its time) the lane's menu was opened on; `None` on the empty lane.
    menu_key: Option<u32>,
    /// Values copied with Copy Values.
    copied: Option<Keyframe>,
    /// Where the keyframe marks sit on the slide this frame (screen): a press there is theirs.
    pub(crate) marks: Vec<egui::Rect>,
}

impl KeyTimeline {
    /// Is `pos` on one of the keyframe marks drawn over the slide?
    pub(crate) fn on_mark(&self, pos: egui::Pos2) -> bool {
        self.marks.iter().any(|r| r.contains(pos))
    }
}

/// Shows effect `index`'s timeline with its playhead on the keyframe at `ms`, so the slide
/// shows that moment.
pub(crate) fn stand_on(app: &mut SlideApp, index: usize, ms: u32) {
    if let Some(st) = app.session.active() {
        app.anim_pane.pick(st.uid, st.selection.slide, index);
    }
    app.anim_pane.keys.jump = Some(ms);
}

/// What a menu row asks for, done once the menu has been shown.
enum Act {
    Run(&'static str, Value),
    Pick(&'static str, u32),
    GoTo(u32),
    Copy(u32),
}

/// Effects a keyframe can play on its own shape, by gallery id.
const SELF_EFFECTS: &[&str] = &["pulse", "teeter", "spin", "growShrink", "colorPulse", "wave", "transparency", "fadeOut", "disappear"];
/// Effects a keyframe can play on another shape: bring it in, stress it, take it out.
const OTHER_EFFECTS: &[&str] = &["appear", "fade", "zoom", "fly", "pulse", "spin", "teeter", "fadeOut", "disappear"];

/// The gallery label of effect `id` (its class decides between same-named entrance and exit effects).
fn effect_label(id: &str) -> String {
    ANIMATIONS.iter().find(|a| a.0 == id).map_or_else(
        || id.to_string(),
        |a| match a.2 {
            deckcraft_model::AnimClass::Exit => format!("{} (out)", a.1),
            deckcraft_model::AnimClass::Entrance if ["fade", "zoom", "fly"].contains(&id) => format!("{} (in)", a.1),
            _ => a.1.to_string(),
        },
    )
}

/// The pane's height until resized.
pub(crate) const HEIGHT: f32 = 240.0;
/// Width of the values column beside the timeline.
const VALUES_WIDTH: f32 = 330.0;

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
    let owner = (st.uid, st.selection.slide, index, effect.shape);
    let name = st
        .shapes()
        .iter()
        .find(|sh| sh.id == effect.shape)
        .map(|sh| sh.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("Shape {}", effect.shape));
    let keys: Vec<Keyframe> = effect.keyframes.clone();
    let start = deckcraft_anim::Timeline::new(slide, st.doc.slide_size.width, st.doc.slide_size.height).start_of(index);
    // The slide's other shapes, for effects on them; media shapes can also be played.
    let others: Vec<(ShapeId, String, bool)> = slide
        .shapes
        .iter()
        .filter(|sh| sh.id != effect.shape)
        .map(|sh| {
            let label = if sh.name.is_empty() { format!("Shape {}", sh.id) } else { sh.name.clone() };
            (sh.id, label, matches!(sh.kind, ShapeKind::Media(_)))
        })
        .collect();
    let name_of = |id: Option<ShapeId>| match id {
        None => "this shape".to_string(),
        Some(id) => others.iter().find(|o| o.0 == id).map_or_else(|| format!("Shape {id}"), |o| o.1.clone()),
    };
    if app.anim_pane.keys.owner != Some(owner) {
        // The preview held for the effect shown before belongs to that effect.
        release(app);
    }
    let state = &mut app.anim_pane.keys;
    if state.owner != Some(owner) {
        *state = KeyTimeline {
            owner: Some(owner),
            height: state.height,
            copied: state.copied.take(),
            jump: state.jump.take(),
            marks: std::mem::take(&mut state.marks),
            ..Default::default()
        };
    }
    let jumped = state.jump.take().map(|ms| state.playhead = tick_of(ms)).is_some();
    // Keys retimed, undone or merged elsewhere: a kept time could name another key now.
    let times: Vec<u32> = keys.iter().map(|k| k.at_ms).collect();
    // A move of its own whose key times came back (undo before this pass) leaves stale times too.
    if state.seen != times || state.own_edit {
        if state.own_edit && state.seen != times {
            state.selection.retain(|id| u32::try_from(id.get()).is_ok_and(|ms| times.contains(&ms)));
        } else {
            state.selection.clear();
        }
        state.seen = times;
    }
    state.own_edit = false;
    let copied = state.copied.clone();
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
    let here = keys.iter().find(|k| k.at_ms == at).cloned();
    let (before, after) = (keys.iter().any(|k| k.at_ms < at), keys.iter().any(|k| k.at_ms > at));

    let mut commands: Vec<(&'static str, Value)> = Vec::new();
    let mut moved_playhead = jumped;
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
            let pair = |ui: &mut Ui, a: (&'static str, f64, f64, UnitKind), b: (&'static str, f64, f64, UnitKind)| {
                let mut out = (None, None);
                Row::new().show(ui, |ui, _| {
                    out.0 = number(ui, a.0, a.1, a.2, a.3);
                    out.1 = number(ui, b.0, b.1, b.2, b.3);
                });
                out
            };
            let (x, y) = pair(ui, ("X", now.offset_x, 1.0, UnitKind::Points), ("Y", now.offset_y, 1.0, UnitKind::Points));
            let (w, h) = pair(ui, ("Width", now.scale_x * 100.0, 1.0, UnitKind::Percent), ("Height", now.scale_y * 100.0, 1.0, UnitKind::Percent));
            let (r, o) = pair(ui, ("Rotation", now.rotate, 1.0, UnitKind::Degrees), ("Opacity", now.opacity * 100.0, 1.0, UnitKind::Percent));
            if let Some(v) = x {
                set("x", v);
            }
            if let Some(v) = y {
                set("y", v);
            }
            if let Some(v) = w {
                set("scaleX", v / 100.0);
            }
            if let Some(v) = h {
                set("scaleY", v / 100.0);
            }
            if let Some(v) = r {
                set("rotate", v);
            }
            if let Some(v) = o {
                set("opacity", (v / 100.0).clamp(0.0, 1.0));
            }
            if let Some(k) = &here {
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
                if !k.actions.is_empty() {
                    let list: Vec<String> = k.actions.iter().map(|a| format!("{} on {}", effect_label(&a.effect), name_of(a.shape))).collect();
                    Text::new(format!("Here: {}", list.join(", "))).shade(Shade::Muted).show(ui);
                }
            } else {
                Text::new(Word::plain("No keyframe at the playhead: changing a value adds one. Right-click the lane for more."))
                    .shade(Shade::Muted)
                    .show(ui);
            }
            if start.is_none() {
                Text::new(Word::plain("A triggered effect has no place on the slide's timeline, so the canvas can't show it at the playhead."))
                    .shade(Shade::Muted)
                    .show(ui);
            }
        });
        // The time area: the ruler with the playhead and the keyframe lane.
        Stack::new().fill_width().show(ui, |ui, _| {
            let shown = TimelineView::new("Keyframe timeline", Bind::bound(&mut view), format, end)
                .strip()
                .follow(FollowMode::None, false, playhead)
                .show(ui, |ui, _| {
                    let ruler = TimelineRuler::new("Playhead", Bind::bound(&mut playhead)).show(ui);
                    let lane = KeyframeLane::new("Keyframes", &marks, &selection).playhead(playhead).bounds(TimeRange::new(Tick::ZERO, end)).show(ui);
                    (ruler.playhead.events.value().is_some(), lane)
                });
            let Some((scrubbed, lane)) = shown.inner else { return };
            moved_playhead |= scrubbed;
            if let Some(id) = lane.context {
                app.anim_pane.keys.menu_key = u32::try_from(id.get()).ok();
            } else if lane.response.secondary_clicked() {
                app.anim_pane.keys.menu_key = None;
            }
            let menu_key = app.anim_pane.keys.menu_key.and_then(|ms| keys.iter().find(|k| k.at_ms == ms).cloned());
            let t = menu_key.as_ref().map_or(at, |k| k.at_ms);
            let mut acts: Vec<Act> = Vec::new();
            Menu::context("Keyframe", &lane.response).show(ui, |ui, _| {
                key_menu(ui, &mut acts, menu_key.as_ref(), t, &others, copied.as_ref());
            });
            for act in acts {
                match act {
                    Act::Run(id, mut params) => {
                        // Only the effect this timeline shows, not every keyframes effect of the shape.
                        if let Some(o) = params.as_object_mut() {
                            o.insert("index".into(), json!(index));
                        }
                        commands.push((id, params));
                    }
                    Act::Pick(kind, at) => {
                        app.pick_and_run(kind, "animation.keyframeMedia", json!({"index": index, "at": at, "kind": kind}));
                    }
                    Act::GoTo(ms) => {
                        playhead = tick_of(ms);
                        moved_playhead = true;
                    }
                    Act::Copy(ms) => app.anim_pane.keys.copied = keys.iter().find(|k| k.at_ms == ms).cloned(),
                }
            }
            if let Some(change) = &lane.select {
                let sel = &mut app.anim_pane.keys.selection;
                match change {
                    SelectionChange::Set(ids) => {
                        *sel = ids.clone();
                        // A click on one keyframe stands the playhead on it, so the slide shows it.
                        if let [id] = ids.as_slice() {
                            playhead = Tick::from_seconds_f64(id.get() as f64 / 1000.0);
                            moved_playhead = true;
                        }
                    }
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
                // One shift for the whole group, bounded so no selected key leaves 0..=600 s.
                let lo = moving.iter().min().copied().unwrap_or(0);
                let hi = moving.iter().max().copied().unwrap_or(0);
                let want = (delta.seconds() * 1000.0).round();
                let by = want.clamp(-f64::from(lo), f64::from(600_000_u32.saturating_sub(hi))) as i64;
                let shift = |ms: u32| u32::try_from(i64::from(ms) + by).unwrap_or(ms);
                // Later keys first when moving right (earlier first when moving left), so no key lands on one still to move.
                let mut order = moving.clone();
                order.sort_unstable();
                if by > 0 {
                    order.reverse();
                }
                for ms in order {
                    commands.push(("animation.keyframeMove", json!({"index": index, "at": ms, "to": shift(ms)})));
                }
                app.anim_pane.keys.selection = moving.iter().map(|ms| KeyframeId::new(u64::from(shift(*ms)))).collect();
                app.anim_pane.keys.own_edit = true;
            }
            if lane.delete {
                for ms in &moving {
                    commands.push(("animation.keyframeRemove", json!({"index": index, "at": ms})));
                }
                app.anim_pane.keys.selection.clear();
                app.anim_pane.keys.own_edit = true;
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

/// The rows of the lane's menu for the keyframe `key` (or the empty lane, acting at `t`, the playhead).
fn key_menu(ui: &mut Ui, acts: &mut Vec<Act>, key: Option<&Keyframe>, t: u32, others: &[(ShapeId, String, bool)], copied: Option<&Keyframe>) {
    let run = |acts: &mut Vec<Act>, id: &'static str, params: Value| acts.push(Act::Run(id, params));
    match key {
        Some(_) => {
            if MenuItem::new(Word::plain("Go to Keyframe")).show(ui).ran {
                acts.push(Act::GoTo(t));
            }
        }
        None => {
            if MenuItem::new(Word::plain("Add Keyframe at Playhead")).show(ui).ran {
                run(acts, "animation.keyframe", json!({"at": t}));
            }
        }
    }
    let _ = Divider::horizontal().show(ui);
    for (label, kind) in [("Add Picture Here…", "picture"), ("Add Video Here…", "video"), ("Add Sound Here…", "audio")] {
        if MenuItem::new(Word::plain(label)).show(ui).ran {
            acts.push(Act::Pick(kind, t));
        }
    }
    let _ = Menu::submenu_row(ui, Word::plain("Add Effect Here"), |ui, _| {
        let _ = Menu::submenu_row(ui, Word::plain("On This Shape"), |ui, _| {
            for id in SELF_EFFECTS {
                if MenuItem::new(effect_label(id)).show(ui).ran {
                    run(acts, "animation.keyframeAction", json!({"at": t, "effect": id}));
                }
            }
        });
        if !others.is_empty() {
            let _ = Divider::horizontal().show(ui);
        }
        for (shape, name, media) in others {
            let _ = Menu::submenu_row(ui, name.clone(), |ui, _| {
                for id in OTHER_EFFECTS.iter().copied().chain(media.then_some("play")) {
                    if MenuItem::new(effect_label(id)).show(ui).ran {
                        run(acts, "animation.keyframeAction", json!({"at": t, "effect": id, "shape": shape.0}));
                    }
                }
            });
        }
    });
    if let Some(k) = key {
        if !k.actions.is_empty() {
            let _ = Menu::submenu_row(ui, Word::plain("Remove Effect Here"), |ui, _| {
                for (n, a) in k.actions.iter().enumerate() {
                    let target = a.shape.and_then(|id| others.iter().find(|o| o.0 == id)).map_or("this shape", |o| o.1.as_str());
                    if MenuItem::new(format!("{} on {target}", effect_label(&a.effect))).show(ui).ran {
                        run(acts, "animation.keyframeActionRemove", json!({"at": t, "action": n}));
                    }
                }
            });
        }
        let _ = Menu::submenu_row(ui, Word::plain("To Next Keyframe"), |ui, _| {
            for (label, e) in [
                ("Linear", KeyEase::Linear),
                ("Ease In", KeyEase::EaseIn),
                ("Ease Out", KeyEase::EaseOut),
                ("Ease In and Out", KeyEase::EaseInOut),
                ("Hold", KeyEase::Hold),
            ] {
                if MenuItem::new(Word::plain(label)).radio_mark(k.ease == e).show(ui).ran {
                    run(acts, "animation.keyframe", json!({"at": t, "ease": e.name()}));
                }
            }
        });
    }
    let _ = Divider::horizontal().show(ui);
    if key.is_some() && MenuItem::new(Word::plain("Copy Values")).show(ui).ran {
        acts.push(Act::Copy(t));
    }
    if MenuItem::new(Word::plain("Paste Values Here")).enabled(copied.is_some()).show(ui).ran
        && let Some(c) = copied
    {
        run(
            acts,
            "animation.keyframe",
            json!({"at": t, "x": c.x, "y": c.y, "scaleX": c.scale_x, "scaleY": c.scale_y, "rotate": c.rotate, "opacity": c.opacity, "ease": c.ease.name()}),
        );
    }
    if key.is_some() && MenuItem::new(Word::plain("Delete Keyframe")).show(ui).ran {
        run(acts, "animation.keyframeRemove", json!({"at": t}));
    }
}

/// The canvas leaves the playhead: the timeline stops holding the preview.
pub(crate) fn release(app: &mut SlideApp) {
    if std::mem::take(&mut app.anim_pane.keys.scrubbing) {
        app.stop_anim_preview();
    }
}
