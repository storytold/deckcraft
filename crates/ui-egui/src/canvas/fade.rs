//! View-only fading of objects on the editing canvas.
//!
//! @rcmola 2026-11-29 (#2455): Isolate draws every object that is not selected at 10% opacity, so
//! the selection stands out on a crowded slide. The fade is a per-shape opacity passed to the
//! renderer as `RenderOpts::state`; the document, the undo history, the slide show, thumbnails
//! and export never see it. [`Fade`] is kept independent of Isolate so other view-only fades (#2456:
//! fading the objects in front of a hovered Selection Pane row) can reuse the same hook.

use std::hash::{Hash, Hasher};

use deckcraft_model::{Shape, ShapeId, ShapeKind};

// @rcmola 2026-11-29 (#2455): the issue asks for 90% transparent.
/// How opaque Isolate draws the objects that are not selected (90% transparent).
pub const ISOLATE_OPACITY: f64 = 0.1;

/// Shapes the editing canvas draws faded, and how opaque they are drawn. View only.
// @rcmola 2026-11-29 (#2455): kept apart from Isolate so #2456's hover fade can build one too.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fade {
    /// Sorted and without repeats, for a binary search per drawn shape.
    ids: Vec<ShapeId>,
    opacity: f64,
}

impl Fade {
    /// Fade `ids` to `opacity` (clamped to 0..=1; a non-finite value fades nothing).
    // @rcmola 2026-11-29 (#2455): the one constructor every fade (Isolate now, #2456 next) goes
    // through, so the renderer always gets a sorted list and a usable opacity.
    pub fn new(mut ids: Vec<ShapeId>, opacity: f64) -> Fade {
        if !opacity.is_finite() {
            return Fade::default();
        }
        ids.sort_unstable();
        ids.dedup();
        Fade { ids, opacity: opacity.clamp(0.0, 1.0) }
    }

    /// Nothing is faded.
    // @rcmola 2026-11-29 (#2455): lets the canvas skip the state closure, as before Isolate.
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// The opacity factor the canvas draws shape `id` with: 1 unless it is faded.
    // @rcmola 2026-11-29 (#2455): multiplied into the renderer's per-shape state; a group's
    // opacity applies to its children too, so only the outermost faded shape is listed.
    pub fn opacity_of(&self, id: ShapeId) -> f64 {
        if self.ids.binary_search(&id).is_ok() { self.opacity } else { 1.0 }
    }

    /// A fingerprint for the canvas texture cache: 0 for no fade, so the at-rest texture is
    /// reused, and a different value whenever the faded shapes or the opacity change.
    // @rcmola 2026-11-29 (#2455): the cached slide texture must be redrawn when the fade
    // changes (a new selection under Isolate) and only then.
    pub fn key(&self) -> u64 {
        if self.is_empty() {
            return 0;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.ids.hash(&mut h);
        self.opacity.to_bits().hash(&mut h);
        h.finish() | 1
    }
}

/// Isolate: fade every shape of `shapes` that is not selected. A selected shape keeps full opacity
/// with everything in it; a group that holds a selected shape keeps full opacity itself while its
/// other members fade. With nothing selected nothing fades, so the slide never goes blank.
// @rcmola 2026-11-29 (#2455): selection can sit inside a group, and the renderer applies a
// group's opacity to all its children, so the walk stops at the outermost shape to fade.
pub fn isolate_fade(shapes: &[Shape], selected: &[ShapeId]) -> Fade {
    fn holds(s: &Shape, selected: &[ShapeId], depth: usize) -> bool {
        if selected.contains(&s.id) {
            return true;
        }
        match &s.kind {
            ShapeKind::Group { children, .. } if depth < 32 => children.iter().any(|c| holds(c, selected, depth + 1)),
            _ => false,
        }
    }
    fn walk(v: &[Shape], selected: &[ShapeId], depth: usize, out: &mut Vec<ShapeId>) {
        for s in v {
            if selected.contains(&s.id) {
                continue;
            }
            match &s.kind {
                ShapeKind::Group { children, .. } if depth < 32 && holds(s, selected, depth) => walk(children, selected, depth + 1, out),
                _ => out.push(s.id),
            }
        }
    }
    // @rcmola 2026-11-29 (#2455): nothing selected in this tree (none, or ids of another
    // slide's shapes) fades nothing.
    if !shapes.iter().any(|s| holds(s, selected, 0)) {
        return Fade::default();
    }
    let mut out = Vec::new();
    walk(shapes, selected, 0, &mut out);
    Fade::new(out, ISOLATE_OPACITY)
}

// @rcmola 2026-11-29 (#2455): unit tests of the fade rules on hand-built shape trees.
#[cfg(test)]
mod tests {
    use super::*;

    // @rcmola 2026-11-29 (#2455): a plain shape and a group, the two cases the walk tells apart.
    fn shape(id: u32) -> Shape {
        Shape { id: ShapeId(id), ..Default::default() }
    }

    fn group(id: u32, children: Vec<Shape>) -> Shape {
        Shape { id: ShapeId(id), kind: ShapeKind::Group { children, child: Default::default() }, ..Default::default() }
    }

    // @rcmola 2026-11-29 (#2455): the selection keeps full opacity, everything else fades.
    #[test]
    fn isolate_fades_what_is_not_selected() {
        let shapes = [shape(1), shape(2), shape(3)];
        let f = isolate_fade(&shapes, &[ShapeId(2)]);
        assert!(f.opacity_of(ShapeId(2)) > f.opacity_of(ShapeId(1)));
        assert!(f.opacity_of(ShapeId(2)) > f.opacity_of(ShapeId(3)));
        assert!(f.opacity_of(ShapeId(1)) < 1.0);
    }

    // @rcmola 2026-11-29 (#2455): an empty selection must not fade the whole slide.
    #[test]
    fn nothing_selected_fades_nothing() {
        let f = isolate_fade(&[shape(1), shape(2)], &[]);
        assert!(f.is_empty());
    }

    // @rcmola 2026-11-29 (#2455): a selection that is not in this tree fades nothing.
    #[test]
    fn a_selection_from_elsewhere_fades_nothing() {
        assert!(isolate_fade(&[shape(1), shape(2)], &[ShapeId(99)]).is_empty());
    }

    // @rcmola 2026-11-29 (#2455): a group's opacity reaches its children, so the group holding the
    // selection stays opaque and only its other members fade.
    #[test]
    fn a_selected_group_member_keeps_its_group_opaque() {
        let shapes = [group(10, vec![shape(11), shape(12)]), shape(20)];
        let f = isolate_fade(&shapes, &[ShapeId(11)]);
        assert!(f.opacity_of(ShapeId(10)) >= 1.0, "the group holding the selection is not faded");
        assert!(f.opacity_of(ShapeId(11)) >= 1.0);
        assert!(f.opacity_of(ShapeId(12)) < 1.0, "its other member fades");
        assert!(f.opacity_of(ShapeId(20)) < 1.0);
    }

    // @rcmola 2026-11-29 (#2455): the texture cache redraws when the faded set changes.
    #[test]
    fn the_cache_key_changes_with_the_faded_shapes() {
        let shapes = [shape(1), shape(2), shape(3)];
        let a = isolate_fade(&shapes, &[ShapeId(1)]);
        let b = isolate_fade(&shapes, &[ShapeId(2)]);
        assert_ne!(a.key(), b.key());
        assert_ne!(a.key(), 0);
    }
}
