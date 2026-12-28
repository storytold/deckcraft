use std::cell::RefCell;

use craft::behavior::{ColumnKey, ColumnWidth, DisplayOrder, ItemSource, Mixed, Selection, SelectionChange};
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, CollectionEvent, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _};
use craft::ui::display::{Divider, Icon as DisplayIcon, Shade, Text};
use craft::ui::list::{List, ListRow};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::env::{Env, Label};
use craft::ui::value_drag::{RangeSlider, RangeSliderForm};
use deckcraft_model::{AnimClass, AnimStart};
use egui::Ui;
use serde_json::json;

use super::{animtimeline, run};
use crate::{SlideApp, icons::Icon};

const CLICK: ColumnKey = ColumnKey::new("click");
const NAME: ColumnKey = ColumnKey::new("name");
const TIMING: ColumnKey = ColumnKey::new("timing");
const REPEAT: ColumnKey = ColumnKey::new("repeat");

/// Pane ownership survives an empty effect list; the optional pick only identifies an effect.
#[derive(Default)]
pub struct AnimPaneState {
    picked: Option<(u64, usize, usize)>,
    owner: Option<(u64, usize, deckcraft_model::ShapeId)>,
    held_delete: [bool; 2],
}

impl AnimPaneState {
    pub(crate) fn clear_selection(&mut self) {
        self.picked = None;
        self.owner = None;
    }

    pub(crate) fn retire_released(&mut self, ctx: &egui::Context) {
        if !self.held_delete.iter().any(|held| *held) {
            return;
        }
        let down = craft::ui::runtime::keys::held(ctx);
        for (held, key) in self.held_delete.iter_mut().zip([craft::keymap::Key::Delete, craft::keymap::Key::Backspace]) {
            *held &= down.contains(&key);
        }
    }
}

impl SlideApp {
    /// Both framework command and canvas-tool deletion routes share this owner.
    pub(crate) fn delete_pane_effect(&mut self, key: Option<egui::Key>) -> bool {
        let held = match key {
            Some(egui::Key::Delete) => Some(0),
            Some(egui::Key::Backspace) => Some(1),
            _ => None,
        };
        let was_held = held.is_some_and(|held| self.anim_pane.held_delete[held]);
        if !was_held && self.anim_pane.owner.is_none() {
            return false;
        }
        let owned = self.ui.pane.as_deref() == Some("animation")
            && self.session.active().is_some_and(|st| {
                st.selection.text.is_none()
                    && self
                        .anim_pane
                        .owner
                        .is_some_and(|(uid, slide, shape)| uid == st.uid && slide == st.selection.slide && st.selection.shapes.as_slice() == [shape])
            });
        if !owned {
            self.anim_pane.clear_selection();
            return was_held;
        }
        let pick = self.anim_pane.picked.and_then(|(uid, slide, i)| {
            let st = self.session.active()?;
            (uid == st.uid && slide == st.selection.slide)
                .then(|| st.current_slide()?.animations.get(i).filter(|a| st.selection.shapes.contains(&a.shape)).map(|_| i))
                .flatten()
        });
        if let Some(held) = held {
            self.anim_pane.held_delete[held] = true;
        }
        if let Some(i) = pick {
            if self.run("animation.remove", json!({"index": i})).is_err() {
                return true;
            }
            let next = self.session.active().and_then(|st| {
                let animations = &st.current_slide()?.animations;
                let index = i.min(animations.len().checked_sub(1)?);
                Some((st.uid, st.selection.slide, index, animations.get(index)?.shape))
            });
            self.anim_pane.picked = None;
            if let Some((uid, slide, index, shape)) = next {
                let _ = self.run("edit.select", json!({"ids": [shape.0]}));
                self.anim_pane.picked = Some((uid, slide, index));
                self.anim_pane.owner = Some((uid, slide, shape));
            }
        } else {
            self.anim_pane.picked = None;
        }
        true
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
    let tl = deckcraft_anim::Timeline::new(slide, st.doc.slide_size.width, st.doc.slide_size.height);
    let bars = animtimeline::bars(anims.len(), &tl.effects());
    let selected: Vec<usize> = anims.iter().enumerate().filter(|(_, a)| st.selection.shapes.contains(&a.shape)).map(|(i, _)| i).collect();
    // Triggered effects have no position on the click sequence.
    let eligible = |i| selected.contains(&i) && tl.start_of(i).is_some();
    let pick = app.anim_pane.picked.filter(|&(doc, slide, i)| doc == uid && slide == slide_index && selected.contains(&i)).map(|(_, _, i)| i);
    let from = pick.filter(|&i| eligible(i)).or_else(|| (0..anims.len()).find(|&i| eligible(i)));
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
        .select(SelectMode::Single)
        .selection(Bind::given(Selection::new(pick.into_iter().collect(), None, None)))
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
            let mut row = row.icon(IconSpec::svg(icon.id())).selected(pick == Some(i));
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
    for event in out.events {
        let pick = match event {
            CollectionEvent::Selection { change, .. } => match change {
                SelectionChange::Set(keys) => Some(keys.last().copied()),
                SelectionChange::Toggle(key) => Some((!selected.contains(&key)).then_some(key)),
                SelectionChange::Clear => Some(None),
                _ => None,
            },
            CollectionEvent::Picked { key, .. } | CollectionEvent::Activate(key) => Some(Some(key)),
            _ => None,
        };
        if let Some(pick) = pick {
            if let Some(i) = pick.filter(|&i| i < anims.len()) {
                run(app, "edit.select", json!({"ids": [anims[i].shape.0]}));
                app.anim_pane.picked = Some((uid, slide_index, i));
                app.anim_pane.owner = Some((uid, slide_index, anims[i].shape));
            } else {
                app.anim_pane.picked = None;
                run(app, "edit.deselect", json!({}));
            }
        }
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
