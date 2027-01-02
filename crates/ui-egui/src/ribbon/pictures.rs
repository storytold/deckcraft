//! The small pictures of the Harvey ball and checkbox menus. Menu pictures only; the slide's elements
//! are the groups of shapes the engine draws.

use std::sync::LazyLock;

use craft::ui::contract::{MemoKey, MemoProps};
use craft::ui::primitives::{Glyph, IconSpec};
use craft::ui::style::UiTokens;
use egui::{Color32, CornerRadius, Painter, Rect, Stroke, vec2};

use super::insert::CHECK_STATES;

/// What a menu picture shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Visual {
    /// A ball filled `value` of `of` from 12 o'clock.
    Ball {
        /// The parts filled.
        value: u16,
        /// The parts it is divided into.
        of: u16,
    },
    /// A checkbox in a state (`checked`, `unchecked`, `crossed`).
    Check(&'static str),
}

impl MemoProps for Visual {
    fn key(&self, key: &mut MemoKey) {
        key.feed_hash(self);
    }
}

impl Glyph for Visual {
    fn paint(&self, painter: &Painter, _: &UiTokens, rect: Rect, ink: Color32, _: bool) {
        match *self {
            Visual::Ball { value, of } => paint_ball(painter, rect, value, of, ink),
            Visual::Check(state) => paint_checkbox(painter, rect, state, ink),
        }
    }
}

/// The most parts a ball's menu picture is divided into.
const MOST_PARTS: u16 = 10;

/// Every picture the menus show (an icon borrows its glyph for the whole run).
static VISUALS: LazyLock<Vec<Visual>> = LazyLock::new(|| {
    let balls = (1..=MOST_PARTS).flat_map(|of| (0..=of).map(move |value| Visual::Ball { value, of }));
    let checks = CHECK_STATES.into_iter().map(|(state, _)| Visual::Check(state));
    balls.chain(checks).collect()
});

/// The icon showing `visual`; `None` for a ball of more parts than the pictures go to.
pub(super) fn picture(visual: Visual) -> Option<IconSpec<'static>> {
    VISUALS.iter().find(|v| **v == visual).map(|v| IconSpec::glyph(v))
}

/// A Harvey ball `value` of `of` filled from 12 o'clock.
fn paint_ball(p: &Painter, r: Rect, value: u16, of: u16, ink: Color32) {
    let c = r.center();
    let radius = (r.width().min(r.height()) / 2.0 - 1.0).max(1.0);
    if of > 0 && value > 0 {
        let sweep = std::f32::consts::TAU * f32::from(value.min(of)) / f32::from(of);
        let n = 48u32;
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(c, ink);
        for i in 0..=n {
            let a = -std::f32::consts::FRAC_PI_2 + sweep * i as f32 / n as f32;
            mesh.colored_vertex(c + vec2(a.cos(), a.sin()) * radius, ink);
            if i > 0 {
                mesh.add_triangle(0, i, i + 1);
            }
        }
        p.add(egui::Shape::mesh(mesh));
    }
    p.circle_stroke(c, radius, Stroke::new(1.0, ink));
}

/// A checkbox in `state`.
fn paint_checkbox(p: &Painter, r: Rect, state: &str, ink: Color32) {
    let s = (r.width().min(r.height()) - 2.0).max(2.0);
    let sq = Rect::from_center_size(r.center(), vec2(s, s));
    p.rect_stroke(sq, CornerRadius::ZERO, Stroke::new(1.0, ink), egui::StrokeKind::Inside);
    let at = |x: f32, y: f32| sq.min + vec2(sq.width() * x, sq.height() * y);
    let mark = Stroke::new(1.6, ink);
    match state {
        "checked" => {
            p.line_segment([at(0.20, 0.55), at(0.42, 0.75)], mark);
            p.line_segment([at(0.42, 0.75), at(0.80, 0.28)], mark);
        }
        "crossed" => {
            p.line_segment([at(0.25, 0.25), at(0.75, 0.75)], mark);
            p.line_segment([at(0.75, 0.25), at(0.25, 0.75)], mark);
        }
        _ => {}
    }
}
