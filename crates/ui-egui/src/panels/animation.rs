use std::cell::RefCell;

use craft::behavior::{ColumnKey, ColumnWidth, DisplayOrder, ItemSource, Mixed, Selection, SelectionChange, SelectionModel as _};
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, CollectionEvent, Props as _, Show as _, ShowCollection as _, ShowContainer as _};
use craft::ui::display::{Divider, Icon as DisplayIcon, Shade, Text};
use craft::ui::list::{List, ListRow};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::env::{Env, Label};
use craft::ui::value_drag::{RangeSlider, RangeSliderForm};
use deckcraft_model::{AnimClass, AnimStart, ShapeId};
use egui::Ui;
use serde_json::json;

use super::{animtimeline, run};
use crate::{SlideApp, icons::Icon};

const CLICK: ColumnKey = ColumnKey::new("click");
const NAME: ColumnKey = ColumnKey::new("name");
const TIMING: ColumnKey = ColumnKey::new("timing");
const REPEAT: ColumnKey = ColumnKey::new("repeat");

/// The effects selected in the animation pane, scoped to their document, slide, and shape selection.
#[derive(Default)]
pub struct AnimPaneState {
    picked: Option<PickedAnims>,
}

impl AnimPaneState {
    /// Drop cached row picks (e.g. when the pane is hidden so external selection changes are not observed).
    pub(super) fn clear(&mut self) {
        self.picked = None;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AnimKey {
    shape: ShapeId,
    class: AnimClass,
    effect: String,
    option: String,
    start: AnimStart,
    duration_ms: u32,
    delay_ms: u32,
    repeat: u32,
    paragraph: Option<u32>,
    trigger: Option<ShapeId>,
}

impl AnimKey {
    fn from_anim(a: &deckcraft_model::anim::Animation) -> Self {
        Self {
            shape: a.shape,
            class: a.class,
            effect: a.effect.clone(),
            option: a.option.clone(),
            start: a.start,
            duration_ms: a.duration_ms,
            delay_ms: a.delay_ms,
            repeat: a.repeat,
            paragraph: a.paragraph,
            trigger: a.trigger,
        }
    }
}

struct PickedAnims {
    uid: u64,
    slide: usize,
    selected: Vec<usize>,
    lead: Option<usize>,
    anchor: Option<usize>,
    /// Shape selection written when these rows were picked; a different canvas selection resets this.
    shapes: Vec<ShapeId>,
    /// Per-row effect identity when picked; catches external add/remove/reorder even for the same shape.
    anim_keys: Vec<AnimKey>,
}

impl PickedAnims {
    /// Whether these picks still describe this document, slide, effect list and canvas selection.
    fn matches(&self, uid: u64, slide: usize, anim_keys: &[AnimKey], shapes: &[ShapeId]) -> bool {
        self.uid == uid && self.slide == slide && self.anim_keys == anim_keys && same_shapes(&self.shapes, shapes)
    }
}

fn same_shapes(a: &[ShapeId], b: &[ShapeId]) -> bool {
    a.len() == b.len() && a.iter().all(|id| b.contains(id))
}

/// The effect identities of the active slide as they are now.
fn current_keys(app: &SlideApp) -> Option<Vec<AnimKey>> {
    let slide = app.session.active()?.current_slide()?;
    Some(slide.animations.iter().map(AnimKey::from_anim).collect())
}

/// After a timing command from the pane itself: keep the row picks that matched just before it
/// by following the effects' new timing, so the command does not reset them to the whole shape.
fn follow_timing(app: &mut SlideApp, still_picked: bool) {
    if !still_picked {
        return;
    }
    let Some(keys) = current_keys(app) else { return };
    if let Some(p) = app.anim_pane.picked.as_mut() {
        p.anim_keys = keys;
    }
}

struct Rows {
    names: Vec<String>,
    clicks: Vec<String>,
}

impl DisplayOrder<usize> for Rows {
    fn len(&self) -> usize {
        self.names.len() + 1
    }

    fn key(&self, at: usize) -> usize {
        at
    }

    // PLAN: plan error: List has no non-selectable plain row for a ruler
    fn is_section(&self, at: usize) -> bool {
        at == self.names.len()
    }
}

impl ItemSource<usize> for Rows {}

/// Render the animation pane and route its controls through registered commands.
pub(super) fn animation(app: &mut SlideApp, ui: &mut Ui) {
    let Some(st) = app.session.active() else { return };
    let Some(slide) = st.current_slide() else { return };
    let uid = st.uid;
    let slide_index = st.selection.slide;
    let anims = slide.animations.clone();
    let mut anim_keys: Vec<AnimKey> = anims.iter().map(AnimKey::from_anim).collect();
    let anim_shapes_exist: Vec<bool> = anims.iter().map(|a| st.shape(a.shape).is_some()).collect();
    let sel_shapes = st.selection.shapes.clone();
    let tl = deckcraft_anim::Timeline::new(slide, st.doc.slide_size.width, st.doc.slide_size.height);
    let bars = animtimeline::bars(anims.len(), &tl.effects());
    let still_picked = app.anim_pane.picked.as_ref().is_some_and(|p| p.matches(uid, slide_index, &anim_keys, &sel_shapes));
    let (selected, lead, anchor) = match app.anim_pane.picked.as_ref().filter(|p| p.matches(uid, slide_index, &anim_keys, &sel_shapes)) {
        Some(p) => (
            p.selected.iter().copied().filter(|&i| i < anims.len()).collect::<Vec<_>>(),
            p.lead.filter(|&i| i < anims.len()),
            p.anchor.filter(|&i| i < anims.len()),
        ),
        None => {
            app.anim_pane.picked = None;
            let selected: Vec<usize> = anims.iter().enumerate().filter(|(_, a)| sel_shapes.contains(&a.shape)).map(|(i, _)| i).collect();
            let anchor = selected.first().copied();
            (selected, None, anchor)
        }
    };
    // Triggered effects have no position on the click sequence.
    let eligible_sel = |i| selected.contains(&i) && tl.start_of(i).is_some();
    let eligible_shape = |i: usize| anims.get(i).is_some_and(|a| sel_shapes.contains(&a.shape)) && tl.start_of(i).is_some();
    let from = lead
        .filter(|&i| eligible_sel(i))
        .or_else(|| (0..anims.len()).find(|&i| eligible_sel(i)))
        .or_else(|| (0..anims.len()).find(|&i| eligible_shape(i)));
    let names = anims
        .iter()
        .map(|a| {
            st.shapes()
                .iter()
                .find(|s| s.id == a.shape)
                .map(|s| s.name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| format!("Shape {}", a.shape))
        })
        .collect();
    // Click numbers count only OnClick; timing labels count every effect.
    let mut click = 0;
    let clicks = anims
        .iter()
        .map(|a| {
            if a.start == AnimStart::OnClick {
                click += 1;
                click.to_string()
            } else {
                String::new()
            }
        })
        .collect();
    let source = Rows { names, clicks };
    let playing = app.anim_preview_active();
    let label = match (playing, from) {
        (true, _) => "■ Stop",
        (false, Some(_)) => "▶ Play From",
        (false, None) => "▶ Play All",
    };
    if Button::new(label).show(ui).clicked() {
        let params = match (playing, from) {
            (false, Some(i)) => json!({"on": true, "from": i}),
            _ => json!({"on": !playing}),
        };
        run(app, "animation.preview", params);
    }
    Divider::horizontal().show(ui);
    if anims.is_empty() {
        Text::new(tl!("Select an object on the slide and add an animation from the Animations tab.")).shade(Shade::Muted).show(ui);
        return;
    }
    let seconds = animtimeline::ruler_seconds(&bars);
    let range = 0.0..=f64::from(seconds);
    let every = (seconds / 6).max(1);
    // The name and the timeline share the row, so a long name elides and the timeline keeps its column.
    let columns = vec![
        craft::ui::contract::ColumnSpec::new(CLICK, Label::Empty, ColumnWidth::Content),
        craft::ui::contract::ColumnSpec::new(NAME, Label::Empty, ColumnWidth::fill(2.0)),
        craft::ui::contract::ColumnSpec::new(TIMING, Label::Empty, ColumnWidth::fill(3.0)).at_least(Env::of(ui).tokens.size.length.track),
        craft::ui::contract::ColumnSpec::new(REPEAT, Label::Empty, ColumnWidth::Controls(1.0)),
    ];
    let mut selection = Selection::new(selected.clone(), lead, anchor);
    let commits = RefCell::new(Vec::new());
    let out = List::<usize>::new("Animations")
        .id_salt(("animations", uid, slide_index))
        .selection(Bind::given(selection.clone()))
        .current(from)
        .header(false)
        .natural_height(true)
        .columns(columns)
        .show_items(ui, &source, &mut |&i, icx| {
            let row = ListRow::new(source.names.get(i).cloned().unwrap_or_default())
                .cells(icx.cells())
                .cell(CLICK, source.clicks.get(i).cloned().unwrap_or_default())
                .cell_muted(CLICK)
                .cell(TIMING, Label::Empty)
                .cell(REPEAT, Label::Empty);
            if i == anims.len() {
                let axis = RangeSlider::new(Bind::given((Mixed::Same(0.0), Mixed::Same(f64::from(seconds)))), range.clone())
                    .form(RangeSliderForm::Axis)
                    .marks_labelled((0..=seconds).step_by(every as usize).map(|s| (f64::from(s), format!("{s}s"))))
                    .label("Seconds");
                return row.node(false).cell_field(TIMING, axis, |_| {});
            }
            let a = &anims[i];
            let (icon, series) = match a.class {
                AnimClass::Entrance => (Icon::AnimEntrance, 3),
                AnimClass::Emphasis => (Icon::AnimEmphasis, 1),
                AnimClass::Exit => (Icon::AnimExit, 0),
                _ => (Icon::AnimPath, 5),
            };
            let mut row = row.icon(IconSpec::svg(icon.id())).selected(selected.contains(&i));
            if let Some(b) = &bars[i] {
                let pair = (Mixed::Same(b.start), Mixed::Same(b.start + b.span));
                let slider = RangeSlider::new(Bind::given(pair), range.clone())
                    .form(RangeSliderForm::Span)
                    .step(f64::from(animtimeline::SNAP_MS) / 1000.0)
                    .min_span(f64::from(animtimeline::MIN_DURATION_MS) / 1000.0)
                    .series(series)
                    .readout(format!("Start: {:.2}s, End: {:.2}s", b.start, b.start + b.span))
                    .label(crate::i18n::fmt(tl!("Timing bar {n}"), &[("n", &(i + 1).to_string())]));
                let commits = &commits;
                row = row.cell_field(TIMING, slider, move |out| {
                    if let Some((Mixed::Same(start), Mixed::Same(end))) = out.events.committed() {
                        commits.borrow_mut().push((i, (*start, *end)));
                    }
                });
            }
            if a.repeat == u32::MAX {
                row = row.cell_field(REPEAT, DisplayIcon::new(IconSpec::svg(Icon::Loop.id())).label("Repeat"), |_| {});
            }
            row
        });
    for (i, pair) in commits.into_inner() {
        let Some(bar) = &bars[i] else { continue };
        match animtimeline::timing_of(bar, &anims[i], pair) {
            Some(animtimeline::Retime::Delay(delay)) => run(app, "animation.timing", json!({"index": i, "delay": delay})),
            Some(animtimeline::Retime::Duration(duration)) => run(app, "animation.timing", json!({"index": i, "duration": duration})),
            None => {}
        }
    }
    follow_timing(app, still_picked);
    if still_picked && let Some(keys) = current_keys(app) {
        anim_keys = keys;
    }
    let mut selection_changed = false;
    for event in out.events {
        match event {
            CollectionEvent::Selection { change, .. } => {
                selection.apply(change);
                selection_changed = true;
            }
            CollectionEvent::Picked { key, mods, .. } if selection_changed || mods.cmd || mods.shift || key >= anims.len() => {}
            CollectionEvent::Picked { key, .. } | CollectionEvent::Activate(key) if key < anims.len() => {
                selection.apply(SelectionChange::Set(vec![key]));
                selection_changed = true;
            }
            _ => {}
        }
    }
    if selection_changed {
        let new_selected: Vec<usize> = (0..anims.len()).filter(|i| selection.contains(i)).collect();
        let new_lead = selection.lead.filter(|&i| i < anims.len());
        let new_anchor = selection.anchor.filter(|&i| i < anims.len());
        if new_selected.is_empty() {
            app.anim_pane.picked = None;
            run(app, "edit.select", json!({"ids": []}));
        } else {
            let mut shapes = Vec::new();
            for &i in &new_selected {
                let id = anims[i].shape;
                if anim_shapes_exist[i] && !shapes.contains(&id) {
                    shapes.push(id);
                }
            }
            let ids: Vec<u32> = shapes.iter().map(|id| id.0).collect();
            app.anim_pane.picked =
                Some(PickedAnims { uid, slide: slide_index, selected: new_selected, lead: new_lead, anchor: new_anchor, shapes, anim_keys });
            run(app, "edit.select", json!({"ids": ids}));
        }
    }
    if let Some(request) = out.menu.filter(|request| request.key < anims.len()) {
        let i = request.key;
        Menu::context("Animation", &out.response).show(ui, |ui, _| {
            for (label, start) in [("Start On Click", "onClick"), ("Start With Previous", "withPrevious"), ("Start After Previous", "afterPrevious")]
            {
                if MenuItem::new(label).show(ui).ran {
                    run(app, "animation.timing", json!({"index": i, "start": start}));
                    follow_timing(app, still_picked);
                }
            }
            Divider::horizontal().show(ui);
            for (label, command, params) in [
                ("Move Up", "animation.move", json!({"index": i, "to": i.saturating_sub(1)})),
                ("Move Down", "animation.move", json!({"index": i, "to": i + 1})),
                ("Remove", "animation.remove", json!({"index": i})),
            ] {
                if MenuItem::new(tl!(label)).show(ui).ran {
                    app.anim_pane.picked = None;
                    run(app, command, params);
                }
            }
        });
    }
}
