//! Ordered change sets: the unit of collaboration.
//!
//! A set names the version its author wrote against. The server refuses a structural set whose
//! base is not the head (the slide list moved under it); a command may still apply, because it
//! addresses one object by key. Every operation maps to a `deckcraft-engine` command in
//! [`crate::Session::run_op`] — the adapter never edits the model itself.

use deckcraft_model::anim::{AnimStart, TextBuild};
use deckcraft_model::style::{Fill, Glow, Gradient, Line, PatternFill, Shadow};
use deckcraft_model::text::{Align, Anchor};
use deckcraft_model::{Animation, MediaId, Shape, ShapeId, Slide, TextBody, Transition};
use serde::{Deserialize, Serialize};

pub use deckcraft_model::SmartArtChange;
pub use deckcraft_model::chart::{ChartDataValue, ChartOptionsValue, ChartSeriesData, ChartType};

use crate::contract::{Class, Scope};
use crate::keys::{ShapeKey, SlideKey};

/// Why a set exists. An undo or redo is itself an ordered set, so the room applies it like any
/// other; the engine's own history is not shared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    #[default]
    Edit,
    Undo,
    Redo,
}

/// Which way one actor's history moves, carried by an undo or a redo change set. The target is
/// the journal id of the edit being taken back or replayed; a replica that never saw that edit
/// still applies the restore operations, while the room uses the id to move its own stack.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryMove {
    /// `true` for an undo, `false` for a redo.
    pub undo: bool,
    pub step: String,
}

/// One ordered set of operations, authored against `version`.
///
/// `id` is the client's idempotency key: a resend after a lost answer is recognised and replayed
/// without touching the document twice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChangeSet {
    pub id: String,
    pub version: u64,
    pub actor: String,
    #[serde(default)]
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<HistoryMove>,
    pub ops: Vec<Op>,
    /// The author's base, kept only on a journaled set. `version` is rewritten to the head the set
    /// was accepted at so a structural step passes staleness on replay; the offset resolver still
    /// needs the base its author actually wrote against, or a tombstone created between the two
    /// makes a same-caret insert replay at a different place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authored: Option<u64>,
}

impl ChangeSet {
    pub fn new(id: impl Into<String>, version: u64, actor: impl Into<String>, ops: Vec<Op>) -> Self {
        ChangeSet { id: id.into(), version, actor: actor.into(), origin: Origin::Edit, history: None, ops, authored: None }
    }

    /// A set with any structural step needs the head its author wrote against.
    pub fn is_structural(&self) -> bool {
        self.ops.iter().any(|op| op.class().is_structural())
    }
}

/// One cell of a table shape, addressed by row and column. A cell body has its own character
/// offsets (§`CellInsert`), and the cell can be removed by a structural row/column step while the
/// table shape itself stays alive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellKey {
    pub row: u32,
    pub col: u32,
}

impl CellKey {
    pub fn new(row: u32, col: u32) -> Self {
        CellKey { row, col }
    }
}

/// Where a shape goes among its siblings, back to front: the contract's `ZOrder` (storytold/craft-libs#8547,
/// head `b257afb4`) instantiated with the wire's [`ShapeKey`]. `Before`/`After` name a sibling, `Back`/`Front`
/// an edge. The contract's own key (`ObjectId`/`GroupId`) is an opaque string with no slide, while a shape id
/// repeats across slides, so the wire keeps the slide in the key; the contract's `serde` feature carries the
/// key type, so this is an instantiation, not a second vocabulary. The JSON is pinned by
/// `the_arrangement_vocabulary_round_trips_the_wire`.
pub type ZOrder = craft_structure::ZOrder<ShapeKey>;

/// A whole placement: the container and the position among its children, the contract's `Place` with the
/// app's key for the sibling and the parent. Parent and z travel in one value, so two concurrent placements
/// of one shape cannot mix a parent from one with a z from the other.
///
/// The engine has no reparent command: a shape is moved within the list that holds it, and a
/// `parent` other than its current container is refused instead of guessed. A reparent is the
/// engine's own `arrange.group`/`arrange.ungroup` pair.
pub type Place = craft_structure::Place<ShapeKey, ShapeKey>;

/// One arrangement change, the app-side counterpart of `craft_structure::StructureOp`. A group id
/// is not carried: the contract's rule is that the authoring session mints it, and this engine's
/// `alloc_id` is a pure counter over the document it applies, so the author names the id the
/// engine will mint and every replica derives the same one; the wire would have to carry a second
/// key space to share the contract's `GroupId`, so the id stays derived (see
/// `docs/collab/adapters.md`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "camelCase")]
pub enum Arrange {
    /// Put one shape at a whole placement inside the container it already lives in.
    Move { shape: ShapeKey, to: Place },
    /// Replace two or more top-level siblings of one slide with a group at the topmost member's
    /// slot, keeping their relative paint order (the contract's one node substitution).
    Group { members: Vec<ShapeKey> },
    /// Dissolve a group and splice its children back into the group's slot.
    Ungroup { group: ShapeKey },
}

impl Arrange {
    /// The slide a change is applied on, once its keys agree on one.
    pub fn slide(&self) -> Option<SlideKey> {
        match self {
            Arrange::Move { shape, .. } => Some(shape.slide_id().into()),
            Arrange::Group { members } => members.first().map(|member| member.slide_id().into()),
            Arrange::Ungroup { group } => Some(group.slide_id().into()),
        }
    }
}

/// Final run properties a formatting step writes, one `Option` per property it names. Values are
/// absolute, never relative: a replica that applies the step twice or applies it after a
/// concurrent one still reaches the same runs. `underline`/`strike`/`caps` carry the engine's own
/// names (`none`, `sng`, `dbl`, `small`, `all`); `highlight: "none"` clears a highlight.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RunFormat {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bold: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub underline: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strike: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caps: Option<String>,
}

impl RunFormat {
    /// A step that names no property would apply nothing; the session refuses it as `Invalid`
    /// instead of acknowledging an empty change.
    pub fn is_empty(&self) -> bool {
        self.font.is_none()
            && self.size.is_none()
            && self.bold.is_none()
            && self.italic.is_none()
            && self.underline.is_none()
            && self.strike.is_none()
            && self.color.is_none()
            && self.highlight.is_none()
            && self.caps.is_none()
    }
}

/// The final fill of a shape, in the adapter's vocabulary. A plain solid colour, a gradient and a
/// pattern travel as their model value; an explicit `noFill` (`None`) and an inherited/cleared fill
/// (`Clear`) are kept distinct because the model keeps them apart. A picture fill has no step: its
/// media id is local to one document, so the capture refuses it rather than pointing a replica at
/// bytes it does not hold.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FillValue {
    Solid {
        color: String,
    },
    /// A gradient: stops, shape (linear or path) and the flip/tile options the engine models. The
    /// replica rebuilds it through `shape.fill`, so a gradient the command cannot reproduce (a
    /// non-zero tile rectangle, a scaled linear gradient) is refused by the capture's proof.
    Gradient(Gradient),
    /// A pattern: a preset and its foreground/background colours, exactly the three fields the
    /// model keeps.
    Pattern(PatternFill),
    /// `a:noFill`: the shape paints nothing.
    None,
    /// No explicit fill: the shape inherits a style fill again (the engine's `reset`).
    Clear,
}

/// One effect field in a step: absent when the field did not change, `Clear` when the effect was
/// removed, `Set` when it was replaced. The explicit state keeps a cleared effect apart from one
/// the step never mentioned, which `Option<Option<T>>` cannot carry through serde.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state", content = "value")]
pub enum EffectChange<T> {
    Clear,
    Set(T),
}

/// A change to one shape's effects, field by field. Each field is `None` when the effect did not
/// change; values are absolute, so applying the step twice reaches the same effects. `reset`
/// clears the whole set (the engine's `reset`). Effects the adapter does not carry — reflection, a
/// fill overlay, a 3-D camera or material — are not named here, so a change to one of them fails
/// the capture's proof and is refused.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EffectsValue {
    /// `Clear` removes both the outer and the inner shadow; a `Set` shadow carries which one it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow: Option<EffectChange<Shadow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glow: Option<EffectChange<Glow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soft_edge: Option<EffectChange<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bevel: Option<EffectChange<String>>,
    /// Clear every effect (`shape.effects` with `reset: true`). No other field is then read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reset: bool,
}

impl EffectsValue {
    /// A step that names no effect would apply nothing; the session refuses it as `Invalid`.
    pub fn is_empty(&self) -> bool {
        !self.reset && self.shadow.is_none() && self.glow.is_none() && self.soft_edge.is_none() && self.bevel.is_none()
    }
}

/// The complete timing fields of one animation, as final values. A per-index timing edit writes
/// all of them, so applying the step twice or after a peer's option edit reaches the same
/// animation; the shape, effect, option and build are not part of it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimationTimingValue {
    pub start: AnimStart,
    pub duration_ms: u32,
    pub delay_ms: u32,
    pub repeat: u32,
    pub rewind: bool,
    #[serde(default)]
    pub trigger: Option<ShapeId>,
    pub smooth_start: f64,
    pub smooth_end: f64,
    pub bounce_end: f64,
}

/// The option fields of one animation, as final values: the effect option, the text build and the
/// motion path (only a path-class effect carries one). The timing fields and the rest of the
/// animation stay as the list has them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimationOptionsValue {
    pub option: String,
    pub text_build: TextBuild,
    #[serde(default)]
    pub path: Option<String>,
}

/// One per-index edit of a slide's ordered animation list. Index edits shift the list, so the
/// step is `Class::Structural` on the slide's own `slide:<key>` scope: the slide lock serializes
/// them and a replica runs the engine's exact command at the head. The payloads are final model
/// values, never rebuilds through the lossy `animation.set`/`add` commands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AnimationEdit {
    /// Replace the animation at `index` with the exact value; the list length does not change.
    Set { index: u32, animation: Animation },
    /// Append the exact animation (the engine's `animation.add` appends); the list must stay
    /// under [`deckcraft_model::anim::MAX_ANIMATIONS`].
    Add { animation: Animation },
    /// Remove the animation at `index`; a later index shifts down.
    Remove { index: u32 },
    /// Move the animation at `index` to its final position `to` (clamped like `animation.move`).
    Move { index: u32, to: u32 },
    /// Write the complete timing fields of the animation at `index`.
    Timing { index: u32, timing: AnimationTimingValue },
    /// Write the option, text build and path of the animation at `index`.
    Options { index: u32, options: AnimationOptionsValue },
    /// Clear the slide's animation list.
    Clear,
}

/// One slide's final transition in a presentation-wide Apply To All step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlideTransition {
    pub slide: SlideKey,
    #[serde(default)]
    pub transition: Option<Transition>,
}

/// A structural table edit, applied under a lock on `shape:<slide>.<shape>` because grid indices
/// shift. The replica runs the engine's own `table.*` command, so merge normalisation, column
/// templates and draw/erase geometry stay in the engine on both sides. Coordinates for `DrawLine`
/// and `EraseLine` are table-local points (from the table's top-left corner).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TableStructure {
    /// Insert an empty row before index `at` (the old row index `at`; `at == rows` appends).
    InsertRow {
        at: u32,
    },
    DeleteRow {
        at: u32,
    },
    /// Insert a column at index `at` of the new table. `from_right` copies the formatting of the
    /// column on its right (the engine's `table.insertColumnLeft`); otherwise the column on its
    /// left (`table.insertColumnRight`). `keep_width` scales the other columns so the table keeps
    /// its total width.
    InsertColumn {
        at: u32,
        from_right: bool,
        keep_width: bool,
    },
    DeleteColumn {
        at: u32,
    },
    /// Merge cells `from`..`to` (inclusive rectangle, either corner order); the engine grows the
    /// rectangle over existing merges and combines the cell text in grid order.
    Merge {
        from: CellKey,
        to: CellKey,
    },
    Split {
        cell: CellKey,
    },
    DrawLine {
        from: [f64; 2],
        to: [f64; 2],
    },
    EraseLine {
        at: [f64; 2],
        tol: f64,
    },
}

/// The table style options as final booleans, using the model's field names.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TableOptionsValue {
    pub first_row: bool,
    pub first_col: bool,
    pub last_row: bool,
    pub last_col: bool,
    pub band_row: bool,
    pub band_col: bool,
}

impl From<&deckcraft_model::Table> for TableOptionsValue {
    fn from(table: &deckcraft_model::Table) -> Self {
        TableOptionsValue {
            first_row: table.first_row,
            first_col: table.first_col,
            last_row: table.last_row,
            last_col: table.last_col,
            band_row: table.band_row,
            band_col: table.band_col,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellFillValue {
    pub cell: CellKey,
    /// `None` clears the explicit fill; otherwise the final fill value (solid, gradient, pattern).
    pub fill: Option<Fill>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellBordersValue {
    pub cell: CellKey,
    pub borders: [Option<Line>; 4],
    #[serde(default)]
    pub diag_down: Option<Line>,
    #[serde(default)]
    pub diag_up: Option<Line>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellMarginsValue {
    pub cell: CellKey,
    pub margins: Option<[f64; 4]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellAlignValue {
    pub cell: CellKey,
    /// Absent when the anchor did not change; `Clear` sets `None`, `Set` writes the final anchor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<EffectChange<Anchor>>,
    /// Absent when paragraph alignment did not change; `Clear`/`Set` write every paragraph's
    /// `align` to the final value (the engine's `table.cellAlign` applies it to all paragraphs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<EffectChange<Align>>,
}

/// A property edit on one table. Every payload carries final model values, so applying the step
/// twice or after a concurrent property step reaches the same cells/sizes; the step is
/// `Class::Command` on the table's own `shape:` scope and needs no lock. Cell text stays on the
/// lock-free `cell:` body path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TableProperty {
    Style { style: String },
    Options { options: TableOptionsValue },
    CellFill { cells: Vec<CellFillValue> },
    Borders { cells: Vec<CellBordersValue> },
    CellMargins { cells: Vec<CellMarginsValue> },
    CellAlign { cells: Vec<CellAlignValue> },
    ColumnWidth { col: u32, width: f64 },
    RowHeight { row: u32, height: f64 },
    DistributeRows,
    DistributeColumns,
}

/// One operation. The payload is the final model value, not a derived one: group frames, routes
/// and autofit stay with the engine on each replica.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Op {
    /// Insert a slide at `at`, from a layout name or kind.
    SlideInsert {
        layout: String,
        at: usize,
    },
    SlideDelete {
        slide: SlideKey,
    },
    /// Move one slide so it starts at index `to` (counted without the moved slide).
    SlideMove {
        slide: SlideKey,
        to: usize,
    },
    /// Insert a preset shape on `slide` at `rect` (points) with optional text.
    ShapeInsert {
        slide: SlideKey,
        preset: String,
        rect: [f64; 4],
        #[serde(default)]
        text: Option<String>,
    },
    ShapeDelete {
        shape: ShapeKey,
    },
    /// Insert a picture whose bytes live in the room's media-by-id store (`media`, behind
    /// `PUT /rooms/<room>/media/<id>`). The change set carries no bytes: the media inventory
    /// entry for `media` (name/content type, a placeholder until the store fills it) and the
    /// picture shape are written deterministically from the step on every replica, and the
    /// authoring replica uploads the payload under that id before the set travels. Structural on
    /// the slide scope, because the new shape id is minted from the document counter at the head.
    PictureInsert {
        slide: SlideKey,
        media: MediaId,
        name: String,
        content_type: String,
        #[serde(default)]
        descr: String,
        rect: [f64; 4],
        #[serde(default)]
        crop: [f64; 4],
    },
    /// Grouping and z-order as one ordered structural step over slide keys. See [`Arrange`] and
    /// [`Place`]; every replica runs the engine's own `arrange.*` command, so group frames, the
    /// topmost-member slot and refit stay in the engine on both sides.
    Arrange {
        change: Arrange,
    },
    /// The box of one top-level shape in points, `[x, y, w, h]`. A move and a resize are one step;
    /// the replica applies the engine's `shape.setBounds`, so clamping and the rotation-centre rule
    /// stay in the engine on both sides. Rotation and flips are [`Op::ShapeRotation`], a step of
    /// their own, because a flip mirrors the rotation and the two are not one box.
    ShapeGeometry {
        shape: ShapeKey,
        rect: [f64; 4],
    },
    /// A shape's solid, gradient or pattern fill, an explicit `noFill` or a cleared (inherited)
    /// fill. See [`FillValue`].
    ShapeFill {
        shape: ShapeKey,
        fill: FillValue,
    },
    /// The rotation and both flips of one top-level shape: absolute degrees and booleans. The
    /// replica flips each axis whose bit differs and then applies `shape.rotate` with the absolute
    /// angle, because the engine's flip mirrors the rotation (its `rot` becomes `360 - rot`).
    ShapeRotation {
        shape: ShapeKey,
        rot: f64,
        flip_h: bool,
        flip_v: bool,
    },
    /// A shape's outline, the model `Line`, or none when it is cleared (`reset`). The replica
    /// applies `shape.line` with every field the command can name; a custom dash, a non-solid
    /// outline fill or an arrowhead size the command cannot express is refused, never dropped.
    ShapeOutline {
        shape: ShapeKey,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outline: Option<Box<Line>>,
    },
    /// A shape's effects, field by field. The replica applies `shape.effects`; see [`EffectsValue`]
    /// for what travels and what the capture refuses.
    ShapeEffects {
        shape: ShapeKey,
        effects: EffectsValue,
    },
    /// The slide canvas size in points (the deck's own page). The replica applies the engine's
    /// `design.slideSize` with `scale: "none"`; the masters and layouts stretch to the new size on
    /// both sides by the same command. A resize that also rescales slide content is not modelled.
    SlideSize {
        width: f64,
        height: f64,
    },
    /// A slide's speaker notes as plain text with `\n` between paragraphs. The engine keeps the
    /// formatting of paragraphs that were not retyped; the proof refuses a notes change that does
    /// not round-trip, so a formatting-only edit is neither shared nor dropped silently.
    Notes {
        slide: SlideKey,
        text: String,
    },
    /// A slide's whole transition, or `None` to clear it. The value is the final model type, so
    /// unmodelled XML (`raw`), the sound id and the advance flags travel exactly; `transition.*`
    /// commands rebuild the value and drop `raw`. Validation refuses a sound id absent from the
    /// document and an animation list over the cap (`Invalid`, the version does not move).
    Transition {
        slide: SlideKey,
        #[serde(default)]
        transition: Option<Transition>,
    },
    /// A slide's whole animation list, in order. The final model values travel exactly —
    /// `preset_id`/`preset_subtype`, `trigger`, `text_build` and `sound` included — so a replica
    /// never rebuilds them through `animation.set`/`add`. The list is replaced whole, the way
    /// [`Op::Transition`] replaces the transition; every shape or trigger id must be on the slide
    /// and the list stays under the model cap.
    Animations {
        slide: SlideKey,
        animations: Vec<Animation>,
    },
    /// One per-index animation edit on a slide's ordered list. Index edits shift the list, so
    /// the step is `Class::Structural` on the slide's `slide:<key>` scope; every replica runs the
    /// engine's exact command at the head.
    AnimationEdit {
        slide: SlideKey,
        edit: AnimationEdit,
    },
    /// Apply a transition to several slides (Transitions › Apply To All): the final transition of
    /// each slide it names. Command-class on the presentation scope, last accepted wins per slide;
    /// a named slide that is gone is refused as `Dead`.
    TransitionApply {
        slides: Vec<SlideTransition>,
    },
    /// A structural table edit (insert/delete row or column, merge/split, draw/erase line) under
    /// the table's own `shape:<slide>.<shape>` lock. Grid indices shift, so a structural set is
    /// accepted only at the head.
    TableStructure {
        shape: ShapeKey,
        change: TableStructure,
    },
    /// A table property edit (style, options, cell fill/borders/margins/align, row/column size,
    /// distribute) carrying exact final values on the table's `shape:` scope; lock-free as a
    /// `Class::Command`.
    TableProperty {
        shape: ShapeKey,
        change: TableProperty,
    },
    /// A chart's whole data grid (categories, outer levels, series names and values) on the
    /// chart's `shape:` scope; lock-free as a `Class::Command`. The replica writes it through the
    /// engine's two-sided exact command, keeping series formatting by position and clearing `raw`,
    /// exactly as `chart.data` does. Series formatting and kept package parts are not in this
    /// payload: parts travel by media id in the document's store, not inside a change set.
    ChartData {
        shape: ShapeKey,
        data: ChartDataValue,
    },
    /// A chart's exact option set (title, legend, data labels, gridlines, palette, histogram
    /// bins, waterfall subtotals, quartiles, up/down bars, text colour, and the final series data
    /// labels / legend entries when the step touched them) on the same lock-free `shape:` scope.
    /// `raw` is cleared like the ordinary `chart.options` command.
    ChartOptions {
        shape: ShapeKey,
        options: ChartOptionsValue,
    },
    /// A chart's type change on the chart's own `shape:<slide>.<shape>` scope. It is
    /// `Class::Structural`: the new type explicitly resets the options it cannot carry (histogram
    /// bins, waterfall subtotals, treemap/sunburst category levels, box-and-whisker quartiles,
    /// stock up/down bars, combo series kinds/secondary axis), so the shape lock serializes a type
    /// change with structural edits on that chart. Every replica runs the engine's exact type
    /// setter, which drops those options, applies the vary-colours/gridlines rule and clears `raw`
    /// deterministically.
    ChartType {
        shape: ShapeKey,
        kind: ChartType,
    },
    /// One exact structural SmartArt change on the diagram group's own
    /// `shape:<slide>.<shape>` scope: the outline (`setNodes`/`addNode`/`removeNode`/`promote`/
    /// `demote`), the layout/style/colours, a picture node by media id, or a conversion
    /// (`fromText`/`toText`/`toShapes`). Regeneration mints the children's ids deterministically
    /// from the group and their ordinal, so every replica derives the same shape tree without the
    /// document's id counter; a picture node references media by id in the document's store, never
    /// bytes in the op. A conversion replaces the shape in its slot (callee `shape` is the shape
    /// converted before the step).
    SmartArt {
        shape: ShapeKey,
        change: SmartArtChange,
    },
    /// Replace a shape's whole text, keeping the first run's formatting (the engine's `text.set`).
    TextSet {
        shape: ShapeKey,
        text: String,
    },
    /// Insert `text` at a whole-body character offset (a paragraph break counts as one
    /// character). Offsets are rebased against the journal tail, so two authors typing in one
    /// body both keep their text and no lock is needed.
    TextInsert {
        shape: ShapeKey,
        at: u32,
        text: String,
    },
    /// Remove the characters in `[from, to)` of a shape's whole-body text. A range emptied by a
    /// concurrent edit is refused, never widened or moved to another object.
    TextDelete {
        shape: ShapeKey,
        from: u32,
        to: u32,
    },
    /// Apply `format` to the characters in `[from, to)` of a shape's whole-body text. Like a
    /// delete, the span is rebased past the journal tail, so a concurrent insert before it does
    /// not move the formatting to other characters; an empty span is refused.
    TextFormat {
        shape: ShapeKey,
        from: u32,
        to: u32,
        format: RunFormat,
    },
    /// Replace one table cell's whole text.
    CellSet {
        shape: ShapeKey,
        cell: CellKey,
        text: String,
    },
    /// Insert `text` at a character offset of a table cell's own body (a paragraph break counts
    /// as one character, the same coordinates `TextInsert` uses).
    CellInsert {
        shape: ShapeKey,
        cell: CellKey,
        at: u32,
        text: String,
    },
    /// Remove the characters in `[from, to)` of a table cell's body.
    CellDelete {
        shape: ShapeKey,
        cell: CellKey,
        from: u32,
        to: u32,
    },
    /// Apply run formatting to `[from, to)` of a table cell's body.
    CellFormat {
        shape: ShapeKey,
        cell: CellKey,
        from: u32,
        to: u32,
        format: RunFormat,
    },
    /// Undo/redo only: put a slide back at `index`, or remove it when `value` is `None`. The
    /// payload is the whole model slide, so a delete of any content is exactly reversible; it is
    /// never accepted with [`Origin::Edit`], only in a history move.
    SlideRestore {
        id: u32,
        index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Box<Slide>>,
        /// The sections and custom shows the slide was in, as
        /// `(container index, container name, position)`. The index names one container even when
        /// two share a name; the name guards against the list having shifted. Every occurrence of
        /// the slide in a show is a separate entry, so a repeated reference is restored in full.
        /// The engine drops those references on delete; the restore puts them back. Empty on a
        /// step that did not touch them, so a deck without sections restores exactly as before.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sections: Vec<(usize, String, usize)>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        custom_shows: Vec<(usize, String, usize)>,
    },
    /// Undo/redo only: put one top-level shape back at `index` on `slide` (with its group, text
    /// and formatting), or remove it when `value` is `None`.
    ShapeRestore {
        slide: SlideKey,
        shape: u32,
        index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Box<Shape>>,
        /// The top-level neighbours the shape had on each side when it was captured. A peer may
        /// delete or reorder other shapes before the restore lands, so the slot is resolved from
        /// a surviving neighbour instead of the saved index alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<u32>,
    },
    /// Undo/redo only: put a whole text body back. `None` restores a shape whose text body did
    /// not exist yet; a table cell always has one.
    BodyRestore {
        shape: ShapeKey,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cell: Option<CellKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<Box<TextBody>>,
    },
}

impl Op {
    pub fn class(&self) -> Class {
        match self {
            Op::TextSet { .. }
            | Op::TextInsert { .. }
            | Op::TextDelete { .. }
            | Op::TextFormat { .. }
            | Op::CellSet { .. }
            | Op::CellInsert { .. }
            | Op::CellDelete { .. }
            | Op::CellFormat { .. }
            | Op::ShapeGeometry { .. }
            | Op::ShapeFill { .. }
            | Op::ShapeRotation { .. }
            | Op::ShapeOutline { .. }
            | Op::ShapeEffects { .. }
            | Op::SlideSize { .. }
            | Op::Notes { .. }
            | Op::Transition { .. }
            | Op::Animations { .. }
            | Op::TransitionApply { .. }
            | Op::TableProperty { .. }
            | Op::ChartData { .. }
            | Op::ChartOptions { .. }
            | Op::SlideRestore { .. }
            | Op::ShapeRestore { .. }
            | Op::BodyRestore { .. } => Class::Command,
            _ => Class::Structural,
        }
    }

    /// A restore is the payload of an undo or redo, never a user edit: it carries an exact model
    /// value, so it would let an edit bypass every command's validation.
    pub fn is_restore(&self) -> bool {
        matches!(self, Op::SlideRestore { .. } | Op::ShapeRestore { .. } | Op::BodyRestore { .. })
    }

    /// The object the session's lock table keys on.
    pub fn scope(&self) -> Scope {
        match self {
            Op::SlideInsert { .. } => Scope::presentation(),
            Op::SlideDelete { slide, .. } | Op::SlideMove { slide, .. } | Op::ShapeInsert { slide, .. } | Op::PictureInsert { slide, .. } => {
                Scope::slide(*slide)
            }
            Op::Arrange { change } => change.slide().map_or_else(Scope::presentation, Scope::slide),
            Op::ShapeDelete { shape }
            | Op::ShapeGeometry { shape, .. }
            | Op::ShapeFill { shape, .. }
            | Op::ShapeRotation { shape, .. }
            | Op::ShapeOutline { shape, .. }
            | Op::ShapeEffects { shape, .. }
            | Op::TextSet { shape, .. }
            | Op::TextInsert { shape, .. }
            | Op::TextDelete { shape, .. }
            | Op::TextFormat { shape, .. }
            | Op::TableStructure { shape, .. }
            | Op::TableProperty { shape, .. }
            | Op::ChartData { shape, .. }
            | Op::ChartOptions { shape, .. }
            | Op::ChartType { shape, .. }
            | Op::SmartArt { shape, .. }
            | Op::CellSet { shape, .. }
            | Op::CellInsert { shape, .. }
            | Op::CellDelete { shape, .. }
            | Op::CellFormat { shape, .. } => Scope::shape(*shape),
            Op::SlideSize { .. } => Scope::presentation(),
            Op::Notes { slide, .. } | Op::Transition { slide, .. } | Op::Animations { slide, .. } | Op::AnimationEdit { slide, .. } => {
                Scope::slide(*slide)
            }
            Op::SlideRestore { .. } | Op::TransitionApply { .. } => Scope::presentation(),
            Op::ShapeRestore { slide, .. } => Scope::slide(*slide),
            Op::BodyRestore { shape, .. } => Scope::shape(*shape),
        }
    }

    /// The text body this operation writes: a shape's own body, or one table cell's body. Two
    /// operations edit the same body only when both this key and the cell match. A restore is a
    /// whole-object image, not an offset edit, so it names no body here.
    pub fn text_body_key(&self) -> Option<(ShapeKey, Option<CellKey>)> {
        match self {
            Op::TextSet { shape, .. } | Op::TextInsert { shape, .. } | Op::TextDelete { shape, .. } | Op::TextFormat { shape, .. } => {
                Some((*shape, None))
            }
            Op::CellSet { shape, cell, .. }
            | Op::CellInsert { shape, cell, .. }
            | Op::CellDelete { shape, cell, .. }
            | Op::CellFormat { shape, cell, .. } => Some((*shape, Some(*cell))),
            _ => None,
        }
    }

    /// The character span this operation addresses, in its body's offsets. An insertion is a
    /// point (`from == to`); a whole-body replacement has no span.
    pub fn offsets(&self) -> Option<(u32, u32)> {
        match self {
            Op::TextInsert { at, .. } | Op::CellInsert { at, .. } => Some((*at, *at)),
            Op::TextDelete { from, to, .. } | Op::TextFormat { from, to, .. } | Op::CellDelete { from, to, .. } | Op::CellFormat { from, to, .. } => {
                Some((*from, *to))
            }
            _ => None,
        }
    }

    /// Write a rebased span back. A point keeps `from`; a range keeps both ends.
    pub fn set_offsets(&mut self, from: u32, to: u32) {
        match self {
            Op::TextInsert { at, .. } | Op::CellInsert { at, .. } => *at = from,
            Op::TextDelete { from: f, to: t, .. }
            | Op::TextFormat { from: f, to: t, .. }
            | Op::CellDelete { from: f, to: t, .. }
            | Op::CellFormat { from: f, to: t, .. } => {
                *f = from;
                *t = to;
            }
            _ => {}
        }
    }

    /// A span operation, as opposed to an insertion point or a whole-body replacement.
    pub fn is_span(&self) -> bool {
        matches!(self, Op::TextDelete { .. } | Op::TextFormat { .. } | Op::CellDelete { .. } | Op::CellFormat { .. })
    }
}
