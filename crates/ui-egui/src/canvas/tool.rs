//! The framework owns pointer delivery; the engine owns document gestures and their undo boundaries.

use craft::behavior::geometry::quad::BoxPart;
use craft::behavior::kurbo::Rect as DocRect;
use craft::behavior::{CancelReason, Cursor, CursorIcon, PointerButton};
use craft::keymap::{Chord, Key, Mods as KeyMods};
use craft::ui::canvas::{CanvasTool, ToolAction, ToolClaims, ToolContext, ToolKey, ToolPath, ToolPointer, TurnAxis, wheel_turn};
use craft::ui::primitives::Draw;
use craft::ui::runtime::env::Env;
use craft::ui::style::StyleCx;
use deckcraft_engine::tools::Hit;
use deckcraft_engine::{Mods, PointerEvent, PointerKind, Session, Target, ToolKind};
use deckcraft_geom::Point;
use deckcraft_model::ShapeId;
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;

const FINISH_KEYS: &[Chord] = &[Chord::new(KeyMods::NONE, Key::Enter), Chord::new(KeyMods::NONE, Key::Escape)];
const ESCAPE_CHORD: Chord = Chord::new(KeyMods::NONE, Key::Escape);
const SHAPE_KEYS: &[Chord] = &[
    Chord::new(KeyMods::NONE, Key::Enter),
    Chord::new(KeyMods::SHIFT, Key::Enter),
    Chord::new(KeyMods::NONE, Key::F2),
    Chord::new(KeyMods::NONE, Key::Escape),
    Chord::new(KeyMods::NONE, Key::Tab),
    Chord::new(KeyMods::SHIFT, Key::Tab),
];
const SLIDE_KEYS: &[Chord] = &[
    Chord::new(KeyMods::NONE, Key::Enter),
    Chord::new(KeyMods::SHIFT, Key::Enter),
    Chord::new(KeyMods::NONE, Key::Tab),
    Chord::new(KeyMods::SHIFT, Key::Tab),
    Chord::new(KeyMods::NONE, Key::Home),
    Chord::new(KeyMods::NONE, Key::End),
    Chord::new(KeyMods::NONE, Key::PageUp),
    Chord::new(KeyMods::NONE, Key::PageDown),
];

/// `base` followed by the quick access chords: Alt+digit runs a slot wherever the slide has the keys.
const fn with_quick_access<const N: usize>(base: &[Chord]) -> [Chord; N] {
    let slots = crate::app::QAT_CLAIMS;
    assert!(N == base.len() + slots.len());
    let mut out = [slots[0]; N];
    let mut at = 0;
    while at < base.len() {
        out[at] = base[at];
        at += 1;
    }
    let mut slot = 0;
    while slot < slots.len() {
        out[base.len() + slot] = slots[slot];
        slot += 1;
    }
    out
}

/// The ruler's chord: while the ruler is visible the canvas takes Shift+F6 and hands it to the
/// engine, which turns the ruler's manipulation mode on and off.
const RULER_CHORD: Chord = Chord::new(KeyMods::SHIFT, Key::F6);

/// `base` with the ruler's chord at the end. The length is a literal, as an array's length must
/// be a constant expression.
macro_rules! with_ruler {
    ($base:expr, $len:expr) => {{
        let base: &[Chord] = $base;
        let mut out = [RULER_CHORD; $len];
        let mut at = 0;
        while at < base.len() {
            out[at] = base[at];
            at += 1;
        }
        out
    }};
}

/// `base` with Escape at the end: ruler manipulation claims Escape even on the slide's keys.
macro_rules! with_escape {
    ($base:expr, $len:expr) => {{
        let base: &[Chord] = $base;
        let mut out = [ESCAPE_CHORD; $len];
        let mut at = 0;
        while at < base.len() {
            out[at] = base[at];
            at += 1;
        }
        out
    }};
}

/// The keys of a context: the quick-access chords on the Windows-style keys and the plain ones on
/// the Mac, with the ruler's chord as well while the ruler is visible.
fn context_keys(
    slots: bool,
    plain: &'static [Chord],
    plain_ruler: &'static [Chord],
    qat: &'static [Chord],
    qat_ruler: &'static [Chord],
    ruler: bool,
) -> &'static [Chord] {
    match (slots, ruler) {
        (true, true) => qat_ruler,
        (true, false) => qat,
        (false, true) => plain_ruler,
        (false, false) => plain,
    }
}

static FINISH_KEYS_QAT: [Chord; 11] = with_quick_access(FINISH_KEYS);
static SHAPE_KEYS_QAT: [Chord; 15] = with_quick_access(SHAPE_KEYS);
static SLIDE_KEYS_QAT: [Chord; 17] = with_quick_access(SLIDE_KEYS);

static FINISH_KEYS_RULER: [Chord; 6] = with_ruler!(FINISH_KEYS, 6);
static FINISH_KEYS_QAT_RULER: [Chord; 12] = with_ruler!(&FINISH_KEYS_QAT, 12);
static SHAPE_KEYS_RULER: [Chord; 7] = with_ruler!(SHAPE_KEYS, 7);
static SHAPE_KEYS_QAT_RULER: [Chord; 16] = with_ruler!(&SHAPE_KEYS_QAT, 16);
static SLIDE_KEYS_RULER: [Chord; 9] = with_ruler!(SLIDE_KEYS, 9);
static SLIDE_KEYS_QAT_RULER: [Chord; 18] = with_ruler!(&SLIDE_KEYS_QAT, 18);
static SLIDE_KEYS_RULER_ESCAPE: [Chord; 10] = with_escape!(&SLIDE_KEYS_RULER, 10);
static SLIDE_KEYS_QAT_RULER_ESCAPE: [Chord; 19] = with_escape!(&SLIDE_KEYS_QAT_RULER, 19);

/// The engine pointer tool used by the editor canvas.
pub(crate) struct EngineTool<'a> {
    app: &'a mut SlideApp,
    ctx: &'a Context,
    env: &'a Env,
}

impl<'a> EngineTool<'a> {
    /// Borrows the editor and its scoped environment for one host pass.
    pub(super) fn new(app: &'a mut SlideApp, ctx: &'a Context, env: &'a Env) -> Self {
        Self { app, ctx, env }
    }

    fn blocked(&self) -> bool {
        crate::dialogs::modal_open(self.ctx) || crate::dialogs::top_dialog(self.ctx).is_some()
    }

    fn report(&mut self, result: deckcraft_engine::Result<Value>) {
        if let Err(error) = result {
            self.app.set_status(error.to_string());
        }
    }

    fn run(&mut self, id: &str, params: Value) {
        if let Err(error) = self.app.run(id, params) {
            self.app.set_status(error.to_string());
        }
    }

    fn twisting(&self) -> bool {
        self.app.session.active().and_then(|st| st.interaction.as_ref()).is_some_and(|interaction| interaction.label == "Rotation")
    }

    fn end_twist(&mut self) {
        self.app.twist_frame = None;
        if self.twisting() {
            self.run("shape.rotate", json!({"gesture": "end", "ids": []}));
        }
    }

    fn end_twist_on_input(&mut self, cx: &ToolContext<'_>) {
        let turned_this_frame = self.app.twist_frame == Some(self.ctx.cumulative_frame_nr());
        if !turned_this_frame && cx.space().and_then(|space| space.wheel()).is_none_or(|wheel| wheel.rotation == 0.0) {
            self.end_twist();
        }
    }

    fn transform_hit(&self, pointer: &ToolPointer, cx: &ToolContext<'_>) -> Option<Hit> {
        let space = cx.space()?;
        let st = self.app.session.active()?;
        if self.app.session.tool.editing_points(st).is_some() {
            return None;
        }
        let style = StyleCx::of_env(self.ctx, self.env);
        for id in st.selection.shapes.iter().rev() {
            let Some(shape) = st.shape(*id) else { continue };
            // PLAN: assumed fn selection_box(st: &DocState, sh: &Shape) -> Option<(BoxState, TransformBox<'static>)> (canvas-w9)
            let Some((state, control)) = super::handles::selection_box(st, shape) else { continue };
            let Some(part) = control.hit_part(&state, &space.view, cx.rect, pointer.pos, &style) else { continue };
            // Corners run NW, NE, SE, SW; edges run N, E, S, W. Thus Corner(1) is 2 and Edge(0) is 1.
            let hit = match part {
                BoxPart::Corner(k) if k < 4 => Hit::Resize { id: *id, handle: 2 * k },
                BoxPart::Edge(k) if k < 4 => Hit::Resize { id: *id, handle: 2 * k + 1 },
                BoxPart::Outside => Hit::Rotate { id: *id },
                _ => continue,
            };
            return Some(hit);
        }
        None
    }

    fn pointer(&mut self, pointer: &ToolPointer, cx: &ToolContext<'_>, kind: PointerKind) {
        let Some(space) = cx.space() else { return };
        let point = space.view.to_doc(pointer.pos);
        let event = PointerEvent {
            kind,
            x: point.x,
            y: point.y,
            mods: engine_mods(pointer.mods),
            tol: 4.0 / space.view.zoom,
            pressure: match pointer.kind {
                craft::behavior::PointerKind::Pen | craft::behavior::PointerKind::Touch => Some(pointer.sample.sanitized().pressure),
                _ => None,
            },
        };
        let result = if matches!(kind, PointerKind::Down | PointerKind::Move) {
            let hit = self.transform_hit(pointer, cx);
            self.app.session.pointer_with_hit(event, hit)
        } else {
            self.app.session.pointer(event)
        };
        self.report(result);
    }

    fn contextual_keys(&self) -> &'static [Chord] {
        let Some(st) = self.app.session.active() else { return &[] };
        // Alt+digit slots belong to the Windows-style keys; on a Mac the digits are the app's own chords.
        let slots = !self.app.session.mac_keys;
        // The ruler's chord belongs to the canvas while the ruler is visible.
        let ruler = self.app.session.view.ruler.visible;
        if st.selection.text.is_some() || self.blocked() || self.app.anim_preview_active() {
            &[]
        } else if self.app.session.tool.drawing_freeform() || self.app.session.tool.editing_points(st).is_some() {
            context_keys(slots, FINISH_KEYS, &FINISH_KEYS_RULER, &FINISH_KEYS_QAT, &FINISH_KEYS_QAT_RULER, ruler)
        } else if st.selection.shapes.is_empty() {
            if self.ruler_manipulating() {
                if slots { &SLIDE_KEYS_QAT_RULER_ESCAPE } else { &SLIDE_KEYS_RULER_ESCAPE }
            } else {
                context_keys(slots, SLIDE_KEYS, &SLIDE_KEYS_RULER, &SLIDE_KEYS_QAT, &SLIDE_KEYS_QAT_RULER, ruler)
            }
        } else {
            context_keys(slots, SHAPE_KEYS, &SHAPE_KEYS_RULER, &SHAPE_KEYS_QAT, &SHAPE_KEYS_QAT_RULER, ruler)
        }
    }

    /// Whether the ruler's manipulation mode owns the canvas keys.
    fn ruler_manipulating(&self) -> bool {
        let ruler = self.app.session.view.ruler;
        ruler.visible && ruler.manipulate
    }

    fn deletes_shapes(&self) -> bool {
        let keys = self.contextual_keys();
        keys == SHAPE_KEYS || keys == &SHAPE_KEYS_QAT[..] || keys == &SHAPE_KEYS_RULER[..] || keys == &SHAPE_KEYS_QAT_RULER[..]
    }
}

impl CanvasTool for EngineTool<'_> {
    fn each_pass(&mut self, cx: &mut ToolContext<'_>) {
        if self.blocked() {
            return;
        }
        self.end_twist_on_input(cx);
        let Some(space) = cx.space() else { return };
        let Some(wheel) = space.wheel() else { return };
        if self.app.anim_preview_active() || self.app.session.tool.dragging() {
            return;
        }
        let rotatable = self.app.session.active().is_some_and(|st| {
            st.selection.text.is_none()
                && st.selection.shapes.iter().any(|id| st.shape(*id).is_some_and(|shape| !shape.locked && shape.xfrm.is_some()))
        });
        if wheel.rotation.is_finite()
            && wheel.rotation != 0.0
            && rotatable
            && !self.app.backstage_open()
            && self.app.show.is_none()
            && !self.app.palette_open
        {
            let delta = wheel.rotation.clamp(-std::f32::consts::PI, std::f32::consts::PI);
            self.app.twist_frame = Some(self.ctx.cumulative_frame_nr());
            self.run("shape.rotate", json!({"by": f64::from(delta.to_degrees()), "gesture": "move"}));
        }
        if self.app.session.tool.marquee.is_some() || wheel.mods.cmd || wheel.mods.ctrl || wheel.zooms || wheel.zoom != 1.0 || wheel.touch_zoom != 1.0
        {
            return;
        }
        let Some(size) = space.document() else { return };
        let page = DocRect::from_origin_size((0.0, 0.0), size);
        if !space.view.quad(page).iter().all(|point| space.view.rect.contains(*point)) {
            return;
        }
        let notch = f64::from(super::navigation().wheel_line);
        let turn = wheel_turn(&wheel, Some(true), notch, TurnAxis::Stronger).or_else(|| wheel_turn(&wheel, Some(false), notch, TurnAxis::Stronger));
        if let Some(forward) = turn {
            self.run(if forward { "slide.next" } else { "slide.previous" }, json!({}));
        }
    }

    fn press(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) -> ToolAction {
        if self.blocked() {
            return ToolAction::Ignored;
        }
        if self.app.anim_preview_active() {
            self.app.stop_anim_preview();
        }
        self.end_twist();
        if pointer.button == PointerButton::Secondary {
            if !self.app.session.tool.dragging() {
                self.pointer(pointer, cx, PointerKind::ContextClick);
            }
            return ToolAction::Ignored;
        }
        if self.app.session.active().is_some_and(|st| st.selection.target == Target::Slides && st.doc.slides.is_empty()) {
            self.run("slide.new", json!({"layout": "title"}));
            return ToolAction::Done;
        }
        self.pointer(pointer, cx, PointerKind::Down);
        ToolAction::Claimed
    }

    fn drag(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        self.pointer(pointer, cx, PointerKind::Drag);
    }

    fn release(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        self.pointer(pointer, cx, PointerKind::Up);
        match pointer.clicks {
            2 => self.pointer(pointer, cx, PointerKind::DoubleClick),
            3 => self.pointer(pointer, cx, PointerKind::TripleClick),
            _ => {}
        }
    }

    fn hover(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        if self.blocked() || self.app.anim_preview_active() || !cx.pointer_moved() {
            return;
        }
        self.pointer(pointer, cx, PointerKind::Move);
    }

    /// A cancelled press abandons its drag: a half-drawn shape or line is not inserted and a move or resize is put
    /// back. A freeform path spans several presses, so its press ends as a release and the path goes on.
    fn cancel(&mut self, _reason: CancelReason, cx: &mut ToolContext<'_>) {
        if !self.app.session.tool.drawing_freeform() {
            self.app.session.cancel_drag();
        } else if let Some(pointer) = cx.pointer {
            self.pointer(&pointer, cx, PointerKind::Up);
        }
    }

    fn claims(&self) -> ToolClaims {
        let keys = self.contextual_keys();
        if keys.is_empty() {
            return ToolClaims::NONE;
        }
        let claims = ToolClaims::NONE.keys(keys).nudges();
        if self.deletes_shapes() { claims.deletes() } else { claims }
    }

    fn key(&mut self, key: &ToolKey, cx: &mut ToolContext<'_>) -> bool {
        let claims = self.claims();
        if claims.keys.is_empty() {
            return false;
        }
        if let ToolKey::Kept(chord) = key
            && claims.keys.contains(chord)
            && let Some(slot) = crate::app::QAT_CLAIMS.iter().position(|claimed| claimed == chord)
        {
            self.end_twist();
            return crate::qat::run_index(self.app, slot);
        }
        let (name, mods) = match key {
            ToolKey::Submit => ("Enter", cx.mods),
            ToolKey::Cancel if claims.keys.contains(&Chord::new(KeyMods::NONE, Key::Escape)) => ("Escape", cx.mods),
            ToolKey::Delete { forward, .. } if claims.deletes => (if *forward { "Delete" } else { "Backspace" }, cx.mods),
            ToolKey::Nudge { direction, mods, .. } if !mods.cmd && !mods.ctrl => {
                let name = if direction.x < 0.0 {
                    "Left"
                } else if direction.x > 0.0 {
                    "Right"
                } else if direction.y < 0.0 {
                    "Up"
                } else {
                    "Down"
                };
                (name, *mods)
            }
            // The ruler's fine rotation: with the ruler in manipulation mode Alt+Ctrl/Cmd+Left and
            // Alt+Ctrl/Cmd+Right turn it by a degree, so the chord reaches the engine instead of
            // the shape nudge it would otherwise be.
            ToolKey::Nudge { direction, mods, .. } if mods.alt && (mods.cmd || mods.ctrl) && self.ruler_manipulating() => {
                let name = if direction.x < 0.0 {
                    "Left"
                } else if direction.x > 0.0 {
                    "Right"
                } else {
                    return false;
                };
                (name, *mods)
            }
            ToolKey::Kept(chord) if claims.keys.contains(chord) => {
                let name = match chord.key {
                    Key::Enter => "Enter",
                    Key::Escape => "Escape",
                    Key::F2 => "F2",
                    Key::F6 => "F6",
                    Key::Tab => "Tab",
                    Key::Home => "Home",
                    Key::End => "End",
                    Key::PageUp => "PageUp",
                    Key::PageDown => "PageDown",
                    _ => return false,
                };
                (name, chord.mods)
            }
            _ => return false,
        };
        self.end_twist();
        match self.app.session.key(name, engine_mods(mods)) {
            Ok(result) => result.get("handled").and_then(Value::as_bool).unwrap_or(false),
            Err(error) => {
                self.app.set_status(error.to_string());
                true
            }
        }
    }

    fn paint(&self, draw: &Draw<'_>, cx: &ToolContext<'_>) {
        if !self.app.anim_preview_active() {
            super::previews::paint(draw, cx, self.app);
        }
    }

    fn cursor(&self, _cx: &ToolContext<'_>) -> Cursor {
        let session = &self.app.session;
        let icon = if self.blocked() || self.app.anim_preview_active() {
            CursorIcon::Default
        } else if session.painter.is_some() || session.anim_painter.is_some() {
            CursorIcon::Copy
        } else {
            match (&session.tool.kind, &session.tool.hover) {
                (ToolKind::Shape { .. } | ToolKind::Ink { .. }, _) => CursorIcon::Crosshair,
                (ToolKind::TextBox, _) => CursorIcon::Text,
                (_, Some(Hit::Resize { id, handle })) => resize_cursor(session, *id, *handle),
                (_, Some(Hit::Rotate { .. })) => CursorIcon::Alias,
                (_, Some(Hit::TableColumn { .. })) => CursorIcon::ResizeColumn,
                (_, Some(Hit::TableRow { .. })) => CursorIcon::ResizeRow,
                (_, Some(Hit::Adjust { .. } | Hit::Warp { .. } | Hit::LineEnd { .. })) => CursorIcon::PointingHand,
                (_, Some(Hit::Shape { text: true, .. })) if session.active().is_some_and(|st| st.selection.text.is_some()) => CursorIcon::Text,
                (_, Some(Hit::Shape { .. } | Hit::Frame { .. })) => CursorIcon::Move,
                _ => CursorIcon::Default,
            }
        };
        Cursor::System(icon)
    }

    fn takes(&self, button: PointerButton, _mods: KeyMods) -> bool {
        matches!(button, PointerButton::Primary | PointerButton::Secondary)
    }

    fn command_form(&self) -> ToolPath {
        if matches!(self.app.session.tool.kind, ToolKind::Ink { .. }) {
            ToolPath::Freehand("Freehand strokes require pointer samples; shape.move and shape.sizePos position the resulting ink")
        } else {
            ToolPath::Command("shape.move, shape.sizePos, shape.rotate, text.edit and slide.new")
        }
    }
}

fn engine_mods(mods: KeyMods) -> Mods {
    Mods { shift: mods.shift, alt: mods.alt, cmd: mods.cmd || mods.ctrl }
}

/// Returns the resize cursor along a handle's axis after the shape's rotation and flips.
pub(crate) fn resize_cursor(session: &Session, id: ShapeId, handle: u8) -> CursorIcon {
    let Some(st) = session.active() else { return CursorIcon::Default };
    let Some(shape) = st.shape(id) else { return CursorIcon::Default };
    // Placeholder handles use their inherited frame, so the cursor must use that same transform.
    let x = deckcraft_engine::cmd::xfrm_of(&st.doc, &st.selection, shape);
    let (dx, dy): (f64, f64) = match handle {
        0 => (-1.0, -1.0),
        1 => (0.0, -1.0),
        2 => (1.0, -1.0),
        3 => (1.0, 0.0),
        4 => (1.0, 1.0),
        5 => (0.0, 1.0),
        6 => (-1.0, 1.0),
        _ => (-1.0, 0.0),
    };
    let centre = Point::new(x.x + x.w / 2.0, x.y + x.h / 2.0);
    let affine = x.affine();
    let direction = affine * Point::new(centre.x + dx, centre.y + dy) - affine * centre;
    if !direction.x.is_finite() || !direction.y.is_finite() || (direction.x.abs() < 1e-12 && direction.y.abs() < 1e-12) {
        return CursorIcon::Default;
    }
    let mut degrees = direction.y.atan2(direction.x).to_degrees();
    if degrees < 0.0 {
        degrees += 180.0;
    }
    if (22.5..67.5).contains(&degrees) {
        CursorIcon::ResizeNwSe
    } else if (67.5..112.5).contains(&degrees) {
        CursorIcon::ResizeVertical
    } else if (112.5..157.5).contains(&degrees) {
        CursorIcon::ResizeNeSw
    } else {
        CursorIcon::ResizeHorizontal
    }
}
