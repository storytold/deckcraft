//! Per-actor undo and redo over the ordered journal (RFC-0020, ADR-style per-user history).
//!
//! Undo is not a rollback: it is a new ordered change set that puts the **before** image of the
//! objects one actor's step touched back, sent with `base = head` and applied through the same
//! [`crate::Session::apply`] path as any other set. What is remembered per step is the exact
//! before and after image of every object it touched:
//!
//! - the before image becomes the restoring operations ([`Image::to_op`]);
//! - the after image is the expectation: if an object no longer holds it, someone else changed
//!   that object and the undo is refused with [`crate::RejectCode::UndoConflict`] instead of
//!   overwriting their edit. This is the "refuse on a crossing edit" rule of the per-user undo.
//!
//! A step that touches an object this adapter cannot image exactly (a shape nested in a group for
//! a structural restore) is recorded as a **barrier**: it keeps its place in the history so an
//! older step is never undone across it, but asking to undo it answers `Invalid`.
//!
//! The history is rebuilt from the ordered journal: an edit records a step from the before/after
//! images of the objects it touched, and an undo or redo set names the step it moves, so a room
//! that replays the journal reaches the same stacks. A replica that joins without the earlier
//! edits still applies the restores and keeps no stack, which is enough for convergence.

use std::collections::HashMap;
use std::sync::Arc;

use deckcraft_model::{Presentation, Shape, ShapeId, ShapeKind, Slide, TextBody, find_shape};

use crate::contract::Reject;
use crate::keys::{ShapeKey, SlideKey};
use crate::ops::{CellKey, Op};

/// What one step touched, for redo invalidation. A body is keyed by its shape **and** cell so a
/// peer editing another cell of the same table does not discard the branch.
/// One object a step touched. `Size` is the presentation canvas: it has no exact image here, so a
/// step that resizes the canvas is recorded as a barrier and never imaged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ObjectKey {
    Slide(u32),
    Shape { slide: u32, shape: u32 },
    Body { shape: ShapeKey, cell: Option<CellKey> },
    Size,
}

/// Whether two touched objects overlap. A slide contains every shape and body on it, a shape
/// contains its body, and a whole-body image (`cell: None`) covers every cell of that shape; two
/// different cells of one table stay independent.
fn overlaps(a: ObjectKey, b: ObjectKey) -> bool {
    use ObjectKey::{Body, Shape, Slide};
    match (a, b) {
        (Slide(x), Slide(y)) => x == y,
        (Slide(x), Shape { slide, .. }) | (Shape { slide, .. }, Slide(x)) => x == slide,
        (Slide(x), Body { shape, .. }) | (Body { shape, .. }, Slide(x)) => x == shape.slide,
        (Shape { slide: s1, shape: h1 }, Shape { slide: s2, shape: h2 }) => s1 == s2 && h1 == h2,
        (Shape { slide, shape: h }, Body { shape, .. }) | (Body { shape, .. }, Shape { slide, shape: h }) => slide == shape.slide && h == shape.shape,
        (Body { shape: s1, cell: c1 }, Body { shape: s2, cell: c2 }) => s1 == s2 && (c1 == c2 || c1.is_none() || c2.is_none()),
        // The canvas is its own scope: a size step touches nothing else in the presentation.
        (ObjectKey::Size, ObjectKey::Size) => true,
        (ObjectKey::Size, _) | (_, ObjectKey::Size) => false,
    }
}

/// A redo entry is discarded when any object it would restore overlaps any object the accepted
/// step changed. The hash-set `contains` check is not enough: a body key must not survive its
/// enclosing shape's deletion.
fn overlaps_any(left: &[ObjectKey], right: &[ObjectKey]) -> bool {
    left.iter().any(|a| right.iter().any(|b| overlaps(*a, *b)))
}

/// Whether one image holds the same object value as another, ignoring the index and the captured
/// memberships: a dependency is about the value the next step expects to find, not its position.
fn same_value(left: &Image, right: &Image) -> bool {
    match (left, right) {
        (Image::Slide { id: a, value: one, .. }, Image::Slide { id: b, value: two, .. }) => a == b && one == two,
        (Image::Shape { slide: s1, shape: h1, value: one, .. }, Image::Shape { slide: s2, shape: h2, value: two, .. }) => {
            s1 == s2 && h1 == h2 && one == two
        }
        (Image::Body { shape: s1, cell: c1, body: one }, Image::Body { shape: s2, cell: c2, body: two }) => s1 == s2 && c1 == c2 && one == two,
        _ => false,
    }
}

/// The state a pending redo entry will see when its turn comes: the document, plus everything the
/// retained entries above it put back. The stack replays from its top, so a retained entry's after
/// image has to be visible to the entries tested after it even though it is not written yet.
struct Projection<'a> {
    document: &'a Presentation,
    /// Slides a retained redo touched, copied on first write so every untouched slide stays shared
    /// with the document. `None` is a slide a retained redo restored as absent.
    slides: HashMap<u32, Option<Arc<Slide>>>,
}

impl<'a> Projection<'a> {
    fn new(document: &'a Presentation) -> Self {
        Projection { document, slides: HashMap::new() }
    }

    /// The slide's projected state, materialised on first write.
    fn page_mut(&mut self, id: u32) -> &mut Option<Arc<Slide>> {
        let document = self.document;
        self.slides.entry(id).or_insert_with(|| document.slides.iter().find(|slide| slide.id.0 == id).cloned())
    }

    /// Whether the projected state still holds `expected`, the way [`Image::matches`] does. A
    /// value a retained redo restores counts as present; a slide's saved index is a placement
    /// hint and is not compared, just as the shape neighbours are not.
    fn holds(&self, expected: &Image) -> bool {
        match expected {
            Image::Slide { id, value, sections, custom_shows, .. } => match self.slides.get(id) {
                Some(page) => {
                    let (held_sections, held_shows) = memberships(self.document, *id);
                    page.as_deref() == value.as_deref() && held_sections == *sections && held_shows == *custom_shows
                }
                None => expected.matches(self.document),
            },
            Image::Shape { slide, shape, value, .. } => match self.slides.get(&slide.0) {
                Some(page) => match page.as_ref().and_then(|page| page.shapes.iter().find(|current| current.id.0 == *shape)) {
                    Some(current) => value.as_deref() == Some(current),
                    None => value.is_none(),
                },
                None => expected.matches(self.document),
            },
            Image::Body { shape, cell, body } => match self.slides.get(&shape.slide) {
                Some(Some(page)) => find_shape(&page.shapes, ShapeId(shape.shape))
                    .and_then(|target| body_of(target, *cell))
                    .is_some_and(|current| current == body.as_ref()),
                Some(None) => false,
                None => expected.matches(self.document),
            },
        }
    }

    /// Carry one retained entry's after image into the projection, in replay order.
    fn write(&mut self, after: &[Image]) {
        for image in after {
            match image {
                Image::Slide { id, value, .. } => {
                    self.slides.insert(*id, value.as_deref().map(|slide| Arc::new(slide.clone())));
                }
                Image::Shape { slide, shape, index, value, .. } => {
                    let page = self.page_mut(slide.0);
                    let Some(page) = page else { continue };
                    let page = Arc::make_mut(page);
                    page.shapes.retain(|current| current.id.0 != *shape);
                    if let Some(value) = value {
                        let at = (*index).min(page.shapes.len());
                        page.shapes.insert(at, (**value).clone());
                    }
                }
                Image::Body { shape, cell, body } => {
                    let page = self.page_mut(shape.slide);
                    let Some(page) = page else { continue };
                    set_body(&mut Arc::make_mut(page).shapes, shape.shape, *cell, body.as_ref());
                }
            }
        }
    }
}

/// Discard every redo entry whose change overlaps `changed`, then every entry that can no longer
/// run against the state its predecessors leave behind.
///
/// A redo replays from the top of the stack, so an entry deeper down will see the output of every
/// retained entry above it. Testing `before.matches(document)` alone keeps an entry whose
/// expectation holds only because that output is still missing: after the preceding redo writes it,
/// the entry can only answer `UndoConflict`, and it blocks the independent entries below it. The
/// projection carries each retained entry's after image forward, so an entry is kept exactly when
/// the state at its turn still holds its before image. If Alice set X to `B`, then back to `A`,
/// then to `C`, and undoes all three, a peer edit that removes the middle step keeps the first, drops
/// the third (it expects the `A` that will never return) and leaves an independent body edit
/// reachable.
fn invalidate_redo(redo: &mut Vec<Step>, changed: &[ObjectKey], document: &Presentation) {
    // A step the accepted change overlaps is gone together with what it produced.
    redo.retain(|entry| !overlaps_any(&entry.keys, changed));
    // `redo` pops from its end, so replay order is the reverse of the vector: an entry's
    // predecessors sit at a higher index and are visited first.
    let mut projection = Projection::new(document);
    let mut keep = vec![true; redo.len()];
    for index in (0..redo.len()).rev() {
        let holds = redo[index].before.as_ref().is_none_or(|before| before.iter().all(|image| projection.holds(image)));
        if holds {
            if let Some(after) = &redo[index].after {
                projection.write(after);
            }
        } else {
            keep[index] = false;
        }
    }
    let mut index = 0;
    redo.retain(|_| {
        let kept = keep[index];
        index += 1;
        kept
    });
}

/// The exact value of one object at one side of a step. `None` is a real state: a slide or shape
/// that did not exist, or a shape whose text body had not been materialised yet.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Image {
    Slide {
        id: u32,
        index: usize,
        value: Option<Box<Slide>>,
        /// The sections and custom shows the slide belonged to, as
        /// `(container index, container name, position)`: the index names the container even when
        /// two share a name, and every repeated occurrence in a show is captured. The engine drops
        /// these references on `slide.delete`, so a restore that only put the slide value back
        /// would leave it outside its section.
        sections: Vec<(usize, String, usize)>,
        custom_shows: Vec<(usize, String, usize)>,
    },
    Shape {
        slide: SlideKey,
        shape: u32,
        index: usize,
        /// The top-level neighbours on each side at capture time, so a restore can find its slot
        /// after a peer shifted the list instead of trusting the saved index blindly.
        before: Option<u32>,
        after: Option<u32>,
        value: Option<Box<Shape>>,
    },
    Body {
        shape: ShapeKey,
        cell: Option<CellKey>,
        body: Option<TextBody>,
    },
}

impl Image {
    /// The image of one slide, present or absent. `None` only when the presentation has no such
    /// slide **and** the caller needed it to be there; absence is an image of its own.
    pub(crate) fn slide(document: &Presentation, id: u32) -> Option<Image> {
        let index = document.slides.iter().position(|slide| slide.id.0 == id);
        let (sections, custom_shows) = memberships(document, id);
        Some(Image::Slide {
            id,
            index: index.unwrap_or(0),
            value: index.map(|index| Box::new((*document.slides[index]).clone())),
            sections,
            custom_shows,
        })
    }

    /// The image of one **top-level** shape. A shape nested in a group cannot be put back by a
    /// top-level restore, so its image is refused (`None`) and the step becomes a barrier.
    pub(crate) fn shape(document: &Presentation, slide: SlideKey, shape: u32) -> Option<Image> {
        let page = find_slide(document, slide.0)?;
        let index = page.shapes.iter().position(|candidate| candidate.id.0 == shape);
        if index.is_none() && find_shape(&page.shapes, ShapeId(shape)).is_some() {
            return None;
        }
        let neighbours = index.map(|index| {
            let before = index.checked_sub(1).map(|previous| page.shapes[previous].id.0);
            (before, page.shapes.get(index + 1).map(|next| next.id.0))
        });
        Some(Image::Shape {
            slide,
            shape,
            index: index.unwrap_or(0),
            before: neighbours.and_then(|(before, _)| before),
            after: neighbours.and_then(|(_, after)| after),
            value: index.map(|index| Box::new(page.shapes[index].clone())),
        })
    }

    /// The image of one text body: a shape's own body (`None`: no body yet) or one table cell's.
    pub(crate) fn body(document: &Presentation, shape: ShapeKey, cell: Option<CellKey>) -> Option<Image> {
        let page = find_slide(document, shape.slide)?;
        let target = find_shape(&page.shapes, shape.shape_id())?;
        let body = body_of(target, cell)?.cloned();
        Some(Image::Body { shape, cell, body })
    }

    /// Whether the document still holds exactly this image. A step's after image is the
    /// expectation an undo must meet; the before image is the expectation a redo must meet.
    ///
    /// For a shape the neighbours are placement hints, not part of its value: a peer deleting or
    /// reordering another shape on the slide moves the saved neighbours without changing the
    /// restored shape, so `redo` keeps the value comparison but ignores where the shape sits.
    pub(crate) fn matches(&self, document: &Presentation) -> bool {
        match self {
            Image::Slide { id, .. } => Image::slide(document, *id).as_ref() == Some(self),
            Image::Shape { slide, shape, .. } => Image::shape(document, *slide, *shape).is_some_and(|current| same_value(&current, self)),
            Image::Body { shape, cell, .. } => Image::body(document, *shape, *cell).as_ref() == Some(self),
        }
    }

    /// The operation that puts this value back. A restore carries the whole model value, so an
    /// undo of any edit — text, formatting or a structural delete — is exact.
    pub(crate) fn to_op(&self) -> Op {
        match self {
            Image::Slide { id, index, value, sections, custom_shows } => {
                Op::SlideRestore { id: *id, index: *index, value: value.clone(), sections: sections.clone(), custom_shows: custom_shows.clone() }
            }
            Image::Shape { slide, shape, index, before, after, value } => {
                Op::ShapeRestore { slide: *slide, shape: *shape, index: *index, value: value.clone(), before: *before, after: *after }
            }
            Image::Body { shape, cell, body } => Op::BodyRestore { shape: *shape, cell: *cell, body: body.clone().map(Box::new) },
        }
    }

    /// Whether this image is small enough for [`check_restore`] to accept. A step whose image
    /// would be refused on redo is recorded as a barrier instead of being called reversible, so
    /// the room never accepts an edit it then cannot put back.
    pub(crate) fn within_restore_limit(&self) -> bool {
        match self {
            Image::Slide { value, .. } => value.as_ref().is_none_or(|slide| slide.shapes.len() <= MAX_SHAPES),
            Image::Shape { value, .. } => {
                value.as_ref().is_none_or(|shape| !matches!(&shape.kind, ShapeKind::Group { children, .. } if children.len() > MAX_SHAPES))
            }
            Image::Body { body, .. } => body.as_ref().is_none_or(|body| {
                body.paragraphs.len() <= MAX_PARAGRAPHS && body.paragraphs.iter().map(|paragraph| paragraph.runs.len()).sum::<usize>() <= MAX_RUNS
            }),
        }
    }
}

const MAX_SHAPES: usize = 4096;
const MAX_PARAGRAPHS: usize = 4096;
const MAX_RUNS: usize = 16_384;

/// One accepted [`crate::ChangeSet`] as the actor's history sees it.
#[derive(Clone, Debug)]
pub(crate) struct Step {
    /// The journal id of the edit; the undo and redo ids are derived from it.
    pub id: String,
    pub actor: String,
    pub keys: Vec<ObjectKey>,
    /// `None` on both sides: a barrier (an edit this adapter cannot image exactly).
    pub before: Option<Vec<Image>>,
    pub after: Option<Vec<Image>>,
}

impl Step {
    pub(crate) fn barrier(id: String, actor: String, keys: Vec<ObjectKey>) -> Self {
        Step { id, actor, keys, before: None, after: None }
    }

    pub(crate) fn reversible(&self) -> bool {
        self.before.is_some() && self.after.is_some()
    }
}

#[derive(Default)]
struct ActorHistory {
    undo: Vec<Step>,
    redo: Vec<Step>,
}

/// Every actor's undo and redo stack. One participant's stack never holds another's step, so an
/// undo only ever reverses the caller's own edit.
#[derive(Default)]
pub(crate) struct Histories {
    actors: HashMap<String, ActorHistory>,
}

impl Histories {
    /// Record an accepted edit. A new edit from an actor discards that actor's redo branch; any
    /// edit discards every other actor's redo entries that touch one of its objects, because
    /// replaying them would overwrite the edit that just landed.
    pub(crate) fn record(&mut self, step: Step, document: &Presentation) {
        for (actor, history) in &mut self.actors {
            if *actor == step.actor {
                history.redo.clear();
            } else {
                invalidate_redo(&mut history.redo, &step.keys, document);
            }
        }
        self.actors.entry(step.actor.clone()).or_default().undo.push(step);
    }

    /// The step a call to `undo` would take back, without moving the history.
    pub(crate) fn peek_undo(&self, actor: &str) -> Result<Step, Reject> {
        self.actors.get(actor).and_then(|history| history.undo.last()).cloned().ok_or_else(|| Reject::invalid("this actor has nothing to undo"))
    }

    pub(crate) fn peek_redo(&self, actor: &str) -> Result<Step, Reject> {
        self.actors.get(actor).and_then(|history| history.redo.last()).cloned().ok_or_else(|| Reject::invalid("this actor has nothing to redo"))
    }

    /// Move the top of `undo` to `redo` after the restoring set was accepted. Another actor's
    /// redo entries on the restored objects are discarded: the document they expected is gone.
    pub(crate) fn commit_undo(&mut self, actor: &str, document: &Presentation) {
        let Some(step) = self.actors.get_mut(actor).and_then(|history| history.undo.pop()) else { return };
        self.invalidate_others(actor, &step, document);
        self.actors.entry(actor.to_string()).or_default().redo.push(step);
    }

    /// Move the top of `redo` back to `undo` after the replaying set was accepted.
    pub(crate) fn commit_redo(&mut self, actor: &str, document: &Presentation) {
        let Some(step) = self.actors.get_mut(actor).and_then(|history| history.redo.pop()) else { return };
        self.invalidate_others(actor, &step, document);
        self.actors.entry(actor.to_string()).or_default().undo.push(step);
    }

    fn invalidate_others(&mut self, actor: &str, step: &Step, document: &Presentation) {
        for (other, history) in &mut self.actors {
            if other != actor {
                invalidate_redo(&mut history.redo, &step.keys, document);
            }
        }
    }
}

fn find_slide(document: &Presentation, id: u32) -> Option<&Slide> {
    document.slides.iter().find(|slide| slide.id.0 == id).map(|slide| slide.as_ref())
}

/// The sections and custom shows a slide belongs to, as `(container index, container name,
/// position)`. The index names the container even when two share a name, and every repeated
/// occurrence is captured; the engine drops these references on `slide.delete`, so a restore that
/// only put the slide value back would leave it outside its section.
fn memberships(document: &Presentation, id: u32) -> (Vec<(usize, String, usize)>, Vec<(usize, String, usize)>) {
    let mut sections = Vec::new();
    for (container, section) in document.sections.iter().enumerate() {
        for (position, held) in section.slides.iter().enumerate() {
            if held.0 == id {
                sections.push((container, section.name.clone(), position));
            }
        }
    }
    let mut custom_shows = Vec::new();
    for (container, show) in document.custom_shows.iter().enumerate() {
        for (position, held) in show.slides.iter().enumerate() {
            if held.0 == id {
                custom_shows.push((container, show.name.clone(), position));
            }
        }
    }
    (sections, custom_shows)
}

/// The body one image addresses, or `None` when the shape does not hold a body of that kind. The
/// outer `None` inside means "not materialised yet", which is a real state a step can capture.
fn body_of(target: &Shape, cell: Option<CellKey>) -> Option<Option<&TextBody>> {
    match (cell, &target.kind) {
        (Some(cell), ShapeKind::Table(table)) => Some(table.cell(cell.row as usize, cell.col as usize).map(|cell| &cell.text)),
        (Some(_), _) => None,
        (None, ShapeKind::Shape | ShapeKind::Connector { .. }) => Some(target.text.as_ref()),
        (None, _) => None,
    }
}

/// Apply a body image to the shape tree of a projected slide, the way `restore_body` writes it.
/// Returns whether the shape was found.
fn set_body(shapes: &mut [Shape], shape: u32, cell: Option<CellKey>, body: Option<&TextBody>) -> bool {
    for target in shapes.iter_mut() {
        if target.id.0 == shape {
            match (cell, &mut target.kind) {
                (Some(cell), ShapeKind::Table(table)) => {
                    if let Some(cell) = table.cell_mut(cell.row as usize, cell.col as usize) {
                        cell.text = body.cloned().unwrap_or_default();
                    }
                }
                (None, ShapeKind::Shape | ShapeKind::Connector { .. }) => target.text = body.cloned(),
                _ => {}
            }
            return true;
        }
        if let ShapeKind::Group { children, .. } = &mut target.kind
            && set_body(children, shape, cell, body)
        {
            return true;
        }
    }
    false
}

/// The refusal an undo or redo reports when a peer changed a touched object after the step.
pub(crate) fn crossing_edit() -> Reject {
    Reject::undo_conflict("another participant changed this object after the step; undo would overwrite it")
}

/// A quick check that a restore operation cannot smuggle an unbounded document in: the model
/// types are deserialised by serde before this runs, so the bound is on the value we would write.
pub(crate) fn check_restore(op: &Op) -> Result<(), Reject> {
    let too_big = match op {
        Op::SlideRestore { value, .. } => value.as_ref().is_some_and(|slide| slide.shapes.len() > MAX_SHAPES),
        Op::ShapeRestore { value, .. } => {
            value.as_ref().is_some_and(|shape| matches!(&shape.kind, ShapeKind::Group { children, .. } if children.len() > MAX_SHAPES))
        }
        Op::BodyRestore { body, .. } => body.as_ref().is_some_and(|body| {
            body.paragraphs.len() > MAX_PARAGRAPHS || body.paragraphs.iter().map(|paragraph| paragraph.runs.len()).sum::<usize>() > MAX_RUNS
        }),
        _ => false,
    };
    if too_big { Err(Reject::invalid("the restore value is larger than a document can hold")) } else { Ok(()) }
}
