use std::cell::RefCell;
use std::sync::Arc;

use craft::behavior::{ColumnKey, ColumnWidth, DisplayOrder, ItemSource, Mixed, Selection, SelectionModel as _};
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, CollectionEvent, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _};
use craft::ui::display::{Divider, Icon as DisplayIcon, Shade, Text};
use craft::ui::list::{List, ListRow};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::env::{Env, Label};
use craft::ui::value_drag::{RangeSlider, RangeSliderForm};
use deckcraft_model::{AnimClass, AnimStart, ShapeId, Slide};
use egui::Ui;
use serde_json::json;

use super::{animtimeline, run};
use crate::{SlideApp, icons::Icon};

const CLICK: ColumnKey = ColumnKey::new("click");
const NAME: ColumnKey = ColumnKey::new("name");
const TIMING: ColumnKey = ColumnKey::new("timing");
const REPEAT: ColumnKey = ColumnKey::new("repeat");

/// Most earlier slide states a pick is remembered for.
const KNOWN_STATES: usize = 64;

/// The rows selected in the pane.
#[derive(Default)]
pub struct AnimPaneState {
    picked: Option<Picked>,
    /// The row a context menu was last asked for and the slide it was asked in.
    menu: Option<(usize, Arc<Slide>)>,
}

/// A selection made in the pane. It stands while the document, the slide and the slide's object
/// selection are what they were; otherwise the pane follows the objects.
///
/// Rows name effects only in the slide state they were picked in, and equal or retimed effects
/// can't be told apart from moved ones. So a change made elsewhere leaves no row picked, unless it
/// is a single edit that leaves the effects alone, or it brings back a state the pick is known in
/// (Undo, Redo). Equal effect lists after several edits prove nothing: two moves can exchange two
/// identical effects.
struct Picked {
    doc: u64,
    slide: usize,
    /// The slide as last seen. An edit makes a new `Arc` and history brings back the old one, so
    /// the same `Arc` is the same state.
    seen: Arc<Slide>,
    /// The document revision at which `seen` was last current. Every edit counts it up.
    revision: u64,
    shapes: Vec<ShapeId>,
    rows: Selection<usize>,
    /// Earlier states of the slide.
    known: Vec<Known>,
}

/// What the pick was in an earlier state of the slide.
struct Known {
    slide: Arc<Slide>,
    /// The object selection history brings back along with the state.
    shapes: Vec<ShapeId>,
    rows: Selection<usize>,
}

impl Picked {
    /// Records the rows that stand for the pick in the state `slide`.
    fn remember(&mut self, slide: Arc<Slide>, shapes: Vec<ShapeId>, rows: Selection<usize>) {
        self.known.retain(|k| !Arc::ptr_eq(&k.slide, &slide));
        if self.known.len() >= KNOWN_STATES {
            self.known.remove(0);
        }
        self.known.push(Known { slide, shapes, rows });
    }

    /// Moves to the state `slide`, in which `rows` are picked.
    fn advance(&mut self, slide: Arc<Slide>, rows: Selection<usize>) {
        self.remember(self.seen.clone(), self.shapes.clone(), self.rows.clone());
        self.seen = slide;
        self.rows = rows;
    }
}

fn no_rows() -> Selection<usize> {
    Selection::new(Vec::new(), None, None)
}

/// The current slide of the active document.
fn shown_slide(app: &SlideApp) -> Option<Arc<Slide>> {
    let st = app.session.active()?;
    st.doc.slides.get(st.selection.slide).cloned()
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

/// Brings the pick up to date with the document (see [`Picked`]). It also runs every frame while
/// the pane is hidden: once outdated a pick is gone, and going back to the same object selection
/// must not revive it.
pub(crate) fn drop_stale_pick(app: &mut SlideApp) {
    let Some(p) = &mut app.anim_pane.picked else { return };
    let now =
        app.session.active().filter(|st| st.uid == p.doc && st.selection.slide == p.slide).and_then(|st| Some((st, st.doc.slides.get(p.slide)?)));
    let Some((st, slide)) = now else {
        app.anim_pane.picked = None;
        return;
    };
    let shapes = &st.selection.shapes;
    // Revert also counts once, but swaps in another document and empties the history.
    let one_edit = st.revision == p.revision.wrapping_add(1) && !(st.history.undo.is_empty() && st.history.redo.is_empty());
    p.revision = st.revision;
    if Arc::ptr_eq(slide, &p.seen) {
        // Nothing was edited: another object selection is the user's own.
        if *shapes != p.shapes {
            app.anim_pane.picked = None;
        }
        return;
    }
    // Dropping the pick instead would widen it to every effect of the selected objects, so an
    // unknown state keeps a pick of no rows.
    let rows = match p.known.iter().find(|k| Arc::ptr_eq(&k.slide, slide)) {
        Some(k) if *shapes == k.shapes => k.rows.clone(),
        // Selected after history brought the state back: the newer choice is the user's.
        Some(_) => {
            app.anim_pane.picked = None;
            return;
        }
        None if one_edit && slide.animations == p.seen.animations && *shapes == p.shapes => p.rows.clone(),
        None => no_rows(),
    };
    p.advance(slide.clone(), rows);
    p.shapes.clone_from(shapes);
}

/// Render the animation pane and route its controls through registered commands.
pub(super) fn animation(app: &mut SlideApp, ui: &mut Ui) {
    drop_stale_pick(app);
    let Some(seen) = shown_slide(app) else { return };
    let Some(st) = app.session.active() else { return };
    let Some(slide) = st.current_slide() else { return };
    let uid = st.uid;
    let slide_index = st.selection.slide;
    let anims = slide.animations.clone();
    let tl = deckcraft_anim::Timeline::new(slide, st.doc.slide_size.width, st.doc.slide_size.height);
    let bars = animtimeline::bars(anims.len(), &tl.effects());
    let rows = app.anim_pane.picked.as_ref().map(|p| p.rows.clone()).unwrap_or_else(|| {
        let items: Vec<usize> = anims.iter().enumerate().filter(|(_, a)| st.selection.shapes.contains(&a.shape)).map(|(i, _)| i).collect();
        let anchor = items.first().copied();
        Selection::new(items, None, anchor)
    });
    let selected = rows.items.clone();
    // Triggered effects have no position on the click sequence. From the clicked row, else the first
    // selected one, else the first effect of a selected object.
    let on_sequence = |i: &usize| tl.start_of(*i).is_some();
    let from = rows
        .lead
        .filter(|i| selected.contains(i) && on_sequence(i))
        .or_else(|| (0..anims.len()).find(|i| selected.contains(i) && on_sequence(i)))
        .or_else(|| (0..anims.len()).find(|i| on_sequence(i) && st.selection.shapes.contains(&anims[*i].shape)));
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
    let commits = RefCell::new(Vec::new());
    let out = List::<usize>::new("Animations")
        .id_salt(("animations", uid, slide_index))
        .select(SelectMode::Multi)
        .deletable(true)
        .selection(Bind::given(rows.clone()))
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
            Some(animtimeline::Retime::Delay(delay)) => retime(app, json!({"index": i, "delay": delay})),
            Some(animtimeline::Retime::Duration(duration)) => retime(app, json!({"index": i, "duration": duration})),
            None => {}
        }
    }
    let mut next = rows.clone();
    let (mut changed, mut delete) = (false, false);
    for event in out.events {
        match event {
            CollectionEvent::Selection { change, .. } => {
                next.apply(change);
                changed = true;
            }
            // A press on the only selected row changes nothing but still names it.
            CollectionEvent::Picked { key, .. } | CollectionEvent::Activate(key) if next.contains(&key) => {
                next.lead = Some(key);
                changed = true;
            }
            CollectionEvent::Delete(_) => delete = true,
            CollectionEvent::ContextMenu(request) => app.anim_pane.menu = Some((request.key, seen.clone())),
            _ => {}
        }
    }
    if changed {
        next.items.retain(|&i| i < anims.len());
        pick(app, uid, slide_index, next.clone());
    }
    // The selected rows, not the list's cursor: Ctrl+click may have left the cursor on a dropped row.
    if delete {
        remove(app, &next.items);
    }
    // The menu's items name effects by row, so it shows only over the slide it was asked for on.
    let asked_here = |key: usize| app.anim_pane.menu.as_ref().is_some_and(|(k, s)| *k == key && Arc::ptr_eq(s, &seen));
    if let Some(request) = out.menu.filter(|request| asked_here(request.key) && request.key < anims.len()) {
        let i = request.key;
        Menu::context("Animation", &out.response).show(ui, |ui, _| {
            for (label, start) in [("Start On Click", "onClick"), ("Start With Previous", "withPrevious"), ("Start After Previous", "afterPrevious")]
            {
                if MenuItem::new(label).show(ui).ran {
                    retime(app, json!({"index": i, "start": start}));
                }
            }
            Divider::horizontal().show(ui);
            for (label, to) in [("Move Up", i.saturating_sub(1)), ("Move Down", i + 1)] {
                if MenuItem::new(tl!(label)).show(ui).ran {
                    move_row(app, uid, slide_index, i, to);
                }
            }
            if MenuItem::new(tl!("Remove")).show(ui).ran {
                remove(app, if selected.contains(&i) { &selected } else { std::slice::from_ref(&i) });
            }
        });
    }
}

/// Keeps the pane's rows and selects their objects on the slide.
fn pick(app: &mut SlideApp, doc: u64, slide: usize, rows: Selection<usize>) {
    let Some(anims) = shown_slide(app).map(|s| s.animations.clone()) else { return };
    let mut ids: Vec<u32> = Vec::new();
    for a in rows.items.iter().filter_map(|&i| anims.get(i)) {
        if !ids.contains(&a.shape.0) {
            ids.push(a.shape.0);
        }
    }
    if ids.is_empty() {
        // Disarms the painters, or the next click on a shape would still paint it.
        run(app, "edit.deselect", json!({}));
    }
    // Also with no ids: `edit.deselect` keeps the shape of an open text edit selected.
    run(app, "edit.select", json!({"ids": ids}));
    let Some(st) = app.session.active() else { return };
    let (shapes, revision) = (st.selection.shapes.clone(), st.revision);
    let Some(seen) = shown_slide(app) else { return };
    app.anim_pane.picked = Some(Picked { doc, slide, seen, revision, shapes, rows, known: Vec::new() });
}

/// Changes an effect's timing from the pane. That moves no row, so the pick stays.
fn retime(app: &mut SlideApp, params: serde_json::Value) {
    run(app, "animation.timing", params);
    let Some(now) = shown_slide(app) else { return };
    let Some(revision) = app.session.active().map(|st| st.revision) else { return };
    if let Some(p) = &mut app.anim_pane.picked
        && !Arc::ptr_eq(&p.seen, &now)
    {
        let rows = p.rows.clone();
        p.advance(now, rows);
        p.revision = revision;
    }
}

/// Moves the effect in row `from` to row `to` and leaves it, alone, picked.
fn move_row(app: &mut SlideApp, doc: u64, slide: usize, from: usize, to: usize) {
    // Only a pick of this effect alone says where it was in earlier states.
    let earlier = app.anim_pane.picked.take().filter(|p| p.rows.items == [from]).map(|p| p.known).unwrap_or_default();
    let before = shown_slide(app);
    let shapes = app.session.active().map(|st| st.selection.shapes.clone()).unwrap_or_default();
    run(app, "animation.move", json!({"index": from, "to": to}));
    let Some(len) = shown_slide(app).map(|s| s.animations.len()) else { return };
    // The command puts a row moved past the end last.
    let to = to.min(len.saturating_sub(1));
    pick(app, doc, slide, Selection::new(vec![to], Some(to), Some(to)));
    // Undo brings the old order back, with the effect in its old row.
    if let (Some(p), Some(before)) = (&mut app.anim_pane.picked, before) {
        p.known = earlier;
        p.remember(before, shapes, Selection::new(vec![from], Some(from), Some(from)));
    }
}

/// Removes the effects in `rows` as one undo step.
fn remove(app: &mut SlideApp, rows: &[usize]) {
    if rows.is_empty() {
        return;
    }
    app.anim_pane.picked = None;
    let before = shown_slide(app);
    let selected = app.session.active().map(|st| st.selection.shapes.clone()).unwrap_or_default();
    // Its own command: an engine without it refuses, where `animation.remove` would ignore the
    // list and remove every effect of the selected objects.
    run(app, "animation.removeEffects", json!({"indices": rows}));
    // A selected object stands for all its effects, so a second Delete would take ones never picked
    // (or, with the list gone, the object itself).
    // Not `edit.deselect`: during a text edit that selects the edited shape instead.
    run(app, "edit.select", json!({"ids": []}));
    // Undo brings the removed effects back with them, and no others, picked.
    let (Some(st), Some(before), Some(seen)) = (app.session.active(), before, shown_slide(app)) else { return };
    let removed = Selection::new(rows.to_vec(), rows.first().copied(), rows.first().copied());
    app.anim_pane.picked = Some(Picked {
        doc: st.uid,
        slide: st.selection.slide,
        seen,
        revision: st.revision,
        shapes: st.selection.shapes.clone(),
        rows: no_rows(),
        known: vec![Known { slide: before, shapes: selected, rows: removed }],
    });
}
