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

use deckcraft_model::{Presentation, Shape, ShapeId, ShapeKind, Slide, TextBody, find_shape};

use crate::contract::Reject;
use crate::keys::{ShapeKey, SlideKey};
use crate::ops::{CellKey, Op};

/// What one step touched, for redo invalidation. A body is keyed by its shape **and** cell so a
/// peer editing another cell of the same table does not discard the branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ObjectKey {
    Slide(u32),
    Shape { slide: u32, shape: u32 },
    Body { shape: ShapeKey, cell: Option<CellKey> },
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

/// The object an image names, without its value: dependencies and the pruning index key on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ImageKey {
    Slide(u32),
    Shape { slide: u32, shape: u32 },
    Body { shape: ShapeKey, cell: Option<CellKey> },
}

impl Image {
    fn key(&self) -> ImageKey {
        match self {
            Image::Slide { id, .. } => ImageKey::Slide(*id),
            Image::Shape { slide, shape, .. } => ImageKey::Shape { slide: slide.0, shape: *shape },
            Image::Body { shape, cell, .. } => ImageKey::Body { shape: *shape, cell: *cell },
        }
    }
}

/// Whether a redo entry's `before` image needs an object that a discarded branch supplied.
///
/// A prerequisite that already holds does not depend on anything: if the object and value the
/// redo expects are still in the document, skipping the discarded step leaves the redo applicable.
/// Only a missing prerequisite is chased through the discarded branch — the value comparison
/// catches the same object, and the containment arms catch a body whose enclosing shape, or a
/// shape or body whose enclosing slide, only exists because of a discarded restore. A `Shape`
/// after-image therefore invalidates a later `Body` redo on the same shape, which an exact-value
/// comparison misses, while a discarded slide move no longer prunes a redo inside the still-present
/// slide.
fn depends_on_discarded(before: &Image, discarded: &HashMap<ImageKey, Vec<Image>>, document: &Presentation) -> bool {
    if before.matches(document) {
        return false;
    }
    if discarded.get(&before.key()).is_some_and(|gone| gone.iter().any(|gone| same_value(before, gone))) {
        return true;
    }
    match before {
        Image::Slide { .. } => false,
        Image::Shape { slide, .. } => discarded.contains_key(&ImageKey::Slide(slide.0)),
        Image::Body { shape, .. } => {
            discarded.contains_key(&ImageKey::Shape { slide: shape.slide, shape: shape.shape })
                || discarded.contains_key(&ImageKey::Slide(shape.slide))
        }
    }
}

/// Discard every redo entry whose change overlaps `changed`, then every entry that expects the
/// output of a discarded one. If Alice edited X and Y together and then X alone, a peer deleting
/// Y's shape removes the first branch; the second expects X to exist only because of the first, so
/// it goes too. Independent entries stay available.
///
/// The redo stack is walked in the order it replays (from its top), so a discarded entry is added
/// to the unavailable index before the entry that depends on it is tested: one pass, one lookup
/// per image, instead of rescanning the remaining entries against a growing list each round.
fn invalidate_redo(redo: &mut Vec<Step>, changed: &[ObjectKey], document: &Presentation) {
    let mut discarded: HashMap<ImageKey, Vec<Image>> = HashMap::new();
    redo.retain(|entry| {
        if overlaps_any(&entry.keys, changed) {
            if let Some(after) = &entry.after {
                for image in after {
                    discarded.entry(image.key()).or_default().push(image.clone());
                }
            }
            false
        } else {
            true
        }
    });
    // `redo` pops from its end, so replay order is the reverse of the vector. An entry depends on
    // entries recorded before it, which sit at a higher index and are visited first.
    let mut keep = vec![true; redo.len()];
    for index in (0..redo.len()).rev() {
        if redo[index].before.as_ref().is_some_and(|before| before.iter().any(|image| depends_on_discarded(image, &discarded, document))) {
            keep[index] = false;
            if let Some(after) = &redo[index].after {
                for image in after {
                    discarded.entry(image.key()).or_default().push(image.clone());
                }
            }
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
        let mut sections = Vec::new();
        for (container, section) in document.sections.iter().enumerate() {
            // A section can name the same slide twice, just like a custom show: every position is
            // part of the image, not only the first one.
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
        let body = match (cell, &target.kind) {
            (Some(cell), ShapeKind::Table(table)) => Some(table.cell(cell.row as usize, cell.col as usize)?.text.clone()),
            (Some(_), _) => return None,
            (None, ShapeKind::Shape | ShapeKind::Connector { .. }) => target.text.clone(),
            (None, _) => return None,
        };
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
