use std::cell::RefCell;

use craft::behavior::{ColumnKey, ColumnWidth, DisplayOrder, ItemSource, Mixed, Selection, SelectionModel as _};
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, CollectionEvent, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _};
use craft::ui::display::{Divider, Icon as DisplayIcon, Shade, Text};
use craft::ui::list::{List, ListRow};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::env::{Env, Label};
use craft::ui::value_drag::{RangeSlider, RangeSliderForm};
use deckcraft_model::{AnimClass, AnimStart, Animation, ShapeId};
use egui::Ui;
use serde_json::json;

use super::{animtimeline, run};
use crate::{SlideApp, icons::Icon};

const CLICK: ColumnKey = ColumnKey::new("click");
const NAME: ColumnKey = ColumnKey::new("name");
const TIMING: ColumnKey = ColumnKey::new("timing");
const REPEAT: ColumnKey = ColumnKey::new("repeat");

/// The rows selected in the pane.
#[derive(Default)]
pub struct AnimPaneState {
    picked: Option<Picked>,
}

/// A selection made in the pane. It stands while the document, the slide, the set of effects and
/// the slide's object selection are what they were; otherwise the pane follows the objects. It
/// goes with its effects when they are reordered.
struct Picked {
    doc: u64,
    slide: usize,
    /// The effects as last seen, so that a reorder shows even between two of the same kind.
    anims: Vec<Animation>,
    shapes: Vec<ShapeId>,
    rows: Selection<usize>,
}

/// Where each effect of `old` is in `new`, if `new` is `old` reordered or unchanged. Equal effects
/// keep their order among themselves.
fn reordered(old: &[Animation], new: &[Animation]) -> Option<Vec<usize>> {
    if old.len() != new.len() {
        return None;
    }
    old.iter()
        .enumerate()
        .map(|(i, a)| {
            let earlier = old.iter().take(i).filter(|b| *b == a).count();
            new.iter().enumerate().filter(|(_, b)| *b == a).nth(earlier).map(|(k, _)| k)
        })
        .collect()
}

/// Whether `new` has the same kinds of effect on the same shapes as `old`, row by row. Timing and
/// options may differ.
fn same_rows(old: &[Animation], new: &[Animation]) -> bool {
    old.len() == new.len() && old.iter().zip(new).all(|(a, b)| (a.shape, a.class, &a.effect) == (b.shape, b.class, &b.effect))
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

/// Brings the pick up to date with the document: moved rows are followed (Move, Undo, Redo, from
/// anywhere), and a pick that no longer matches is dropped. It also runs every frame while the pane
/// is hidden: once outdated a pick is gone, and going back to the same object selection must not
/// revive it.
pub(crate) fn drop_stale_pick(app: &mut SlideApp) {
    let Some(p) = &mut app.anim_pane.picked else { return };
    let anims = app
        .session
        .active()
        .filter(|st| st.uid == p.doc && st.selection.slide == p.slide && st.selection.shapes == p.shapes)
        .and_then(|st| st.current_slide())
        .map(|s| &s.animations);
    match anims {
        Some(anims) if *anims == p.anims => {}
        Some(anims) => {
            if let Some(to) = reordered(&p.anims, anims) {
                let row = |i: usize| to.get(i).copied();
                p.rows.items = p.rows.items.iter().filter_map(|&i| row(i)).collect();
                p.rows.items.sort_unstable();
                p.rows.lead = p.rows.lead.and_then(row);
                p.rows.anchor = p.rows.anchor.and_then(row);
            } else if !same_rows(&p.anims, anims) {
                app.anim_pane.picked = None;
                return;
            }
            p.anims.clone_from(anims);
        }
        None => app.anim_pane.picked = None,
    }
}

/// Render the animation pane and route its controls through registered commands.
pub(super) fn animation(app: &mut SlideApp, ui: &mut Ui) {
    drop_stale_pick(app);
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
                    .label(format!("Timing bar {}", i + 1));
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
            _ => {}
        }
    }
    if changed {
        next.items.retain(|&i| i < anims.len());
        pick(app, uid, slide_index, &anims, next.clone());
    }
    // The selected rows, not the list's cursor: Ctrl+click may have left the cursor on a dropped row.
    if delete {
        remove(app, &next.items);
    }
    if let Some(request) = out.menu.filter(|request| request.key < anims.len()) {
        let i = request.key;
        Menu::context("Animation", &out.response).show(ui, |ui, _| {
            for (label, start) in [("Start On Click", "onClick"), ("Start With Previous", "withPrevious"), ("Start After Previous", "afterPrevious")]
            {
                if MenuItem::new(label).show(ui).ran {
                    run(app, "animation.timing", json!({"index": i, "start": start}));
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
fn pick(app: &mut SlideApp, doc: u64, slide: usize, anims: &[Animation], rows: Selection<usize>) {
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
    let shapes = st.selection.shapes.clone();
    app.anim_pane.picked = Some(Picked { doc, slide, anims: anims.to_vec(), shapes, rows });
}

/// Moves the effect in row `from` to row `to` and leaves it, alone, picked.
fn move_row(app: &mut SlideApp, doc: u64, slide: usize, from: usize, to: usize) {
    app.anim_pane.picked = None;
    run(app, "animation.move", json!({"index": from, "to": to}));
    let Some(anims) = app.session.active().and_then(|st| st.current_slide()).map(|s| s.animations.clone()) else { return };
    // The command puts a row moved past the end last.
    let to = to.min(anims.len().saturating_sub(1));
    pick(app, doc, slide, &anims, Selection::new(vec![to], Some(to), Some(to)));
}

/// Removes the effects in `rows` as one undo step.
fn remove(app: &mut SlideApp, rows: &[usize]) {
    if rows.is_empty() {
        return;
    }
    app.anim_pane.picked = None;
    // Its own command: an engine without it refuses, where `animation.remove` would ignore the
    // list and remove every effect of the selected objects.
    run(app, "animation.removeEffects", json!({"indices": rows}));
    // A selected object stands for all its effects, so a second Delete would take ones never picked
    // (or, with the list gone, the object itself).
    // Not `edit.deselect`: during a text edit that selects the edited shape instead.
    run(app, "edit.select", json!({"ids": []}));
}
