//! Playback pieces the windowed show keeps in `deckcraft-ui-egui`, which the engine cannot depend
//! on: animated shape state, pointer hit testing through an animation, Morph frames between visited
//! slides and transition layers when the show goes backwards. Built on public renderer and
//! animation APIs only.

use deckcraft_anim::{AnimState, Layer, Source, StepStamp, Timeline, TriggerPlay};
use deckcraft_geom::{Affine, Point, Rect, Vec2, Xfrm, group_child_affine};
use deckcraft_model::{Presentation, Shape, ShapeId, ShapeKind, Slide, anim::Transition, find_shape, resolve, resolve::Ctx};
use deckcraft_render::{self as render, Image, ParaState, PathMorph, PlacedShape, RenderOpts, ShapeState, TextMorph};

/// A shape and its paragraph builds at the slideshow's ordered playheads.
pub(super) fn shape_state(timeline: &Timeline, id: ShapeId, step: usize, elapsed: f64, plays: &[TriggerPlay], stamps: &[StepStamp]) -> ShapeState {
    let state = |paragraph| timeline.state_ordered(id, paragraph, step, elapsed, plays, stamps);
    ShapeState {
        paras: timeline.paragraph_targets(id).into_iter().map(|p| (p, ParaState::from(state(Some(p))))).collect(),
        ..ShapeState::from(state(None))
    }
}

/// Whether slide point `p` is on placed shape `i` drawn with `state`, inverting the renderer's
/// `parent · offset · xfrm · (center · rotate · scale · center⁻¹)` into the shape's own box.
pub(super) fn hit(pres: &Presentation, slide: usize, shapes: &[PlacedShape], i: usize, p: (f64, f64), state: AnimState) -> bool {
    let Some(slide) = pres.slides.get(slide) else { return false };
    let Some(ctx) = Ctx::for_slide(pres, slide) else { return false };
    let Some((parent, x, _)) = placement(&ctx, slide, shapes, i, 0) else { return false };
    if state.scale_x.abs() <= f64::EPSILON || state.scale_y.abs() <= f64::EPSILON {
        return false;
    }
    let c = Vec2::new(x.w / 2.0, x.h / 2.0);
    let around = Affine::translate(c)
        * Affine::rotate(state.rotate.to_radians())
        * Affine::scale_non_uniform(state.scale_x, state.scale_y)
        * Affine::translate(-c);
    let m = parent * Affine::translate((state.offset_x, state.offset_y)) * x.affine() * around;
    let local = m.inverse() * Point::new(p.0, p.1);
    0.0 <= local.x && local.x <= x.w && 0.0 <= local.y && local.y <= x.h
}

/// Placed shape `i`'s parent-to-slide transform, its frame and the shape, as the renderer places it.
fn placement<'a>(ctx: &Ctx, slide: &'a Slide, shapes: &[PlacedShape], i: usize, depth: usize) -> Option<(Affine, Xfrm, &'a Shape)> {
    let placed = shapes.get(i)?;
    let shape = find_shape(&slide.shapes, placed.id)?;
    let parent = match placed.parent {
        Some(group) if depth <= 32 => {
            let (outer, gx, group) = placement(ctx, slide, shapes, group, depth + 1)?;
            let ShapeKind::Group { child, .. } = &group.kind else { return None };
            outer * group_child_affine(&gx, Rect::new(child.x, child.y, child.x + child.w, child.y + child.h))
        }
        Some(_) => return None,
        None => Affine::IDENTITY,
    };
    Some((parent, resolve::xfrm(ctx, shape), shape))
}

/// Draw a Morph between the two visited slide indices, including non-adjacent slides. `None` once
/// the Morph has finished (`t` at 1), when the new slide is drawn as it is. `spec` is the running
/// transition, which going back takes from the departed slide.
pub(super) fn render_morph(
    pres: &Presentation,
    (from, to): (usize, usize),
    spec: &Transition,
    t: f64,
    opts: RenderOpts,
    hidden: &dyn Fn(ShapeId) -> bool,
) -> Option<Image> {
    let old = pres.slides.get(from)?;
    let new = pres.slides.get(to)?;
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    if t >= 1.0 {
        return None;
    }
    // `morph_frame` reads the Morph option from the slide it arrives at.
    let retimed;
    let new = if new.transition.as_ref().map_or("", |tr| tr.option.as_str()) == spec.option {
        new
    } else {
        retimed = Slide { transition: Some(spec.clone()), ..Slide::clone(new) };
        &retimed
    };
    let m = deckcraft_anim::morph_frame(pres, old, new, t, hidden);
    let state = |id: ShapeId| ShapeState { opacity: m.opacity_of(id), ..Default::default() };
    let opts = RenderOpts { state: Some(&state), ..opts };
    let text: Vec<TextMorph> =
        m.text.iter().map(|x| TextMorph { old: x.old, new: x.new, from: x.from, to: x.to, chars: x.chars, t: m.mix }).collect();
    let paths: Vec<PathMorph> =
        m.paths.iter().map(|x| PathMorph { id: x.id, from: x.from.clone(), from_box: x.from_box, to_box: x.to_box, t: m.mix }).collect();
    Some(render::render_blend(pres, (from, to), m.mix, &m.shapes, &text, &paths, &opts))
}

/// Transition layers at `p`; going back exchanges sources while running the departed slide's transition backwards.
pub(super) fn transition_layers(kind: &str, option: &str, reverse: bool, p: f64, aspect: f64) -> Vec<Layer> {
    if !reverse {
        return deckcraft_anim::transition_frame(kind, option, p, aspect);
    }
    let mut layers = deckcraft_anim::transition_frame(kind, option, 1.0 - p, aspect);
    for layer in &mut layers {
        layer.source = swap_old_new(layer.source);
    }
    layers
}

fn swap_old_new(source: Source) -> Source {
    match source {
        Source::Old => Source::New,
        Source::New => Source::Old,
        Source::OldBack => Source::NewBack,
        Source::NewBack => Source::OldBack,
        Source::OldContent => Source::NewContent,
        Source::NewContent => Source::OldContent,
        Source::Black | Source::White => source,
    }
}
