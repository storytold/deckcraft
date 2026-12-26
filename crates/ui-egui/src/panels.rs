//! The editor's thumbnail, outline, notes and task panes.

use std::cell::RefCell;

use craft::ui::contract::{BodyCx, PaneEdge, SizeLimits};
use craft::ui::patterns::dock::{PaneArea, PaneContent, PaneEdges, PaneRequest, PaneSpec, PaneState, SidePolicy};
use craft::ui::runtime::env::{Env, Label};
use egui::{Ui, vec2};
use serde_json::{Value, json};

use crate::SlideApp;
use crate::ribbon::cref_param;
use crate::state::ViewMode;

pub mod animation;
mod background;
pub(crate) mod color_row;
pub(crate) mod comments;
mod designer;
mod effect_presets;
pub mod format_shape;
mod preset_grid;
// PLAN: plan error: panels-w13 must supply panels/revisions.rs and revisions(app, ui).
mod revisions;
mod smartart;
mod thesaurus;

use animation::animation;
use background::background;
use comments::comments;
use designer::designer;
use format_shape::format_shape;
pub(crate) use format_shape::text_transparency_slider;
use revisions::revisions;
use smartart::smartart;
use thesaurus::thesaurus;

craft::ui::words! {
    /// Titles of the editor panes, resolved in the editor's language.
    struct TaskPaneWords {
        format: plain = "Format Shape";
        background: plain = "Format Background";
        animation: plain = "Animation Pane";
        selection: plain = "Selection";
        comments: plain = "Comments";
        designer: plain = "Design Ideas";
        smartart: plain = "Text Pane";
        thesaurus: plain = "Thesaurus";
        revisions: plain = "Revisions";
        pane: plain = "Pane";
        slides: plain = "Slides";
        outline: plain = "Outline";
        notes: plain = "Notes";
        timeline: plain = "Timeline";
        editor: plain = "Editor";
    }
}

/// An editor pane or named task pane.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Pane {
    /// Slide or master thumbnails at the start edge.
    Thumbs,
    /// The presentation's text outline at the start edge.
    Outline,
    /// Speaker notes below the canvas.
    Notes,
    /// The keyframe timeline of the effect `keyframes::shown` picks, right under the canvas.
    Timeline,
    /// The task identified by the saved `view.pane` parameter.
    Task(String),
}

struct Content<'a, 'b> {
    app: &'a RefCell<&'b mut SlideApp>,
    words: &'a TaskPaneWords,
}

impl Content<'_, '_> {
    fn title(&self, pane: &Pane) -> Label {
        let words = self.words;
        match pane {
            Pane::Thumbs => &words.slides,
            Pane::Outline => &words.outline,
            Pane::Notes => &words.notes,
            Pane::Timeline => &words.timeline,
            Pane::Task(id) => match id.as_str() {
                "format" => &words.format,
                "background" => &words.background,
                "animation" => &words.animation,
                "selection" => &words.selection,
                "comments" => &words.comments,
                "designer" => &words.designer,
                "smartart" => &words.smartart,
                "thesaurus" => &words.thesaurus,
                "revisions" => &words.revisions,
                _ => &words.pane,
            },
        }
        .clone()
    }

    fn apply(&self, requests: Vec<PaneRequest<Pane>>) {
        let mut app = self.app.borrow_mut();
        for request in requests {
            match request {
                PaneRequest::Close(Pane::Task(_)) => run(&mut app, "view.pane", json!({"pane": null})),
                PaneRequest::Resize(Pane::Thumbs, size) => app.ui.thumbs_width = size,
                PaneRequest::Resize(Pane::Notes, size) => app.ui.notes_height = size,
                PaneRequest::Resize(Pane::Timeline, size) => app.anim_pane.keys.height = Some(size),
                PaneRequest::Resize(Pane::Task(_), size) => app.ui.pane_width = size,
                _ => {}
            }
        }
    }
}

impl PaneContent<Pane> for Content<'_, '_> {
    fn spec(&self, pane: &Pane) -> PaneSpec {
        let (edge, size, min, max) = match pane {
            Pane::Thumbs => (PaneEdge::Start, 236.0, 150.0, 420.0),
            Pane::Outline => (PaneEdge::Start, 360.0, 240.0, 520.0),
            // Two lines of notes: the notes pane opens at its least height, as 0.19's did.
            Pane::Notes => (PaneEdge::Bottom, 160.0, 78.0, 400.0),
            Pane::Timeline => (PaneEdge::Bottom, keyframes::HEIGHT, 150.0, 520.0),
            Pane::Task(_) => (PaneEdge::End, 300.0, 240.0, 520.0),
        };
        let mut spec = PaneSpec::new(self.title(pane), PaneState::docked(edge, size), vec2(size, size));
        spec.movable = false;
        spec.closable = matches!(pane, Pane::Task(_));
        spec.title_bar = spec.closable;
        spec.menu = false;
        spec.collection_body = matches!(pane, Pane::Thumbs | Pane::Outline);
        if matches!(pane, Pane::Task(_)) {
            spec.edges = PaneEdges::SIDES;
        }
        spec.limits = if matches!(pane, Pane::Notes | Pane::Timeline) {
            SizeLimits { min: vec2(0.0, min), max: Some(vec2(SizeLimits::BOUND, max)) }
        } else {
            SizeLimits { min: vec2(min, 0.0), max: Some(vec2(max, SizeLimits::BOUND)) }
        };
        spec
    }

    fn state(&self, pane: &Pane) -> Option<PaneState> {
        let app = self.app.borrow();
        Some(match pane {
            Pane::Thumbs => PaneState::docked(PaneEdge::Start, app.ui.thumbs_width),
            Pane::Outline => PaneState::docked(PaneEdge::Start, 360.0),
            Pane::Notes => PaneState::docked(PaneEdge::Bottom, app.ui.notes_height),
            Pane::Timeline => PaneState::docked(PaneEdge::Bottom, app.anim_pane.keys.height.unwrap_or(keyframes::HEIGHT)),
            Pane::Task(_) => PaneState::docked(PaneEdge::End, app.ui.pane_width),
        })
    }

    fn body(&mut self, pane: &Pane, ui: &mut Ui, cx: &mut BodyCx<'_>) {
        let mut app = self.app.borrow_mut();
        match pane {
            Pane::Thumbs => thumbs::body(&mut app, ui, cx),
            Pane::Outline => crate::sorter::outline_body(&mut app, ui, cx),
            // PLAN: plan error: notes::pane_body remains a panels-w7 stub despite its pn.A2 id.
            Pane::Notes => notes::pane_body(&mut app, ui, cx),
            Pane::Timeline => {
                if let Some(i) = keyframes::shown(&app) {
                    keyframes::keyframes(&mut app, ui, i);
                }
            }
            Pane::Task(id) => match id.as_str() {
                "format" => format_shape(&mut app, ui),
                "background" => background(&mut app, ui),
                "animation" => animation(&mut app, ui),
                "selection" => selpane::show(&mut app, ui),
                "comments" => comments(&mut app, ui),
                "designer" => designer(&mut app, ui),
                "smartart" => smartart(&mut app, ui),
                "thesaurus" => thesaurus(&mut app, ui),
                "revisions" => revisions(&mut app, ui),
                _ => {}
            },
        }
    }
}

/// Shows the editor panes around the canvas, with notes inside the side panes.
pub(crate) fn show_editor(app: &mut SlideApp, ui: &mut Ui) {
    let words = Env::of(ui).view().words::<TaskPaneWords>();
    let mut outer = Vec::new();
    if app.ui.view == ViewMode::Outline {
        outer.push(Pane::Outline);
    } else if app.session.active().is_some_and(|doc| !doc.selection.target.is_page_master()) {
        outer.push(Pane::Thumbs);
    }
    if let Some(id) = &app.ui.pane {
        outer.push(Pane::Task(id.clone()));
    }
    let inner = if app.ui.notes && app.session.active().is_some_and(|doc| doc.selection.target == deckcraft_engine::Target::Slides) {
        vec![Pane::Notes]
    } else {
        Vec::new()
    };
    // The keyframe timeline sits right under the canvas while a keyframes effect is picked or selected.
    let timeline = if keyframes::shown(app).is_some() {
        vec![Pane::Timeline]
    } else {
        keyframes::release(app);
        Vec::new()
    };
    let shared = RefCell::new(app);
    let mut content = Content { app: &shared, words: &words };
    let out = PaneArea::new(words.editor.clone(), &outer, &mut content).policy(SidePolicy::OneSlot).show(ui, |ui, _| {
        let mut notes = Content { app: &shared, words: &words };
        let out = PaneArea::new(words.notes.clone(), &inner, &mut notes).policy(SidePolicy::OneSlot).show(ui, |ui, _| {
            let mut keys = Content { app: &shared, words: &words };
            let out = PaneArea::new(words.timeline.clone(), &timeline, &mut keys).policy(SidePolicy::OneSlot).show(ui, |ui, _| {
                crate::canvas::show(&mut shared.borrow_mut(), ui);
            });
            keys.apply(out.requests);
        });
        notes.apply(out.requests);
    });
    content.apply(out.requests);
}

fn run(app: &mut SlideApp, id: &str, p: Value) {
    let _ = app.run(id, p);
}

pub mod animtimeline;
pub mod fillui;
pub mod keyframes;
pub mod notes;
pub mod selpane;
pub mod thumbs;

#[cfg(test)]
mod background_tests;
#[cfg(test)]
mod effect_presets_tests;
#[cfg(test)]
mod pattern_fill_tests;
#[cfg(test)]
mod smartart_tests;
#[cfg(test)]
mod thesaurus_tests;
// PLAN: plan error: panels-w8 must supply panels/format_shape_tests.rs with the moved tests.
#[cfg(test)]
mod format_shape_tests;
