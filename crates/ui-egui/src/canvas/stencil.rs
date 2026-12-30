//! Draw ▸ Stencils ▸ Ruler on the canvas: painting the translucent scale, moving and turning it,
//! and typing an exact angle. The geometry and the commands are in the engine
//! (`deckcraft_engine::ruler`, `cmd::draw`); this module only turns pointer and wheel input into
//! `draw.ruler` calls, so the state stays engine-owned and every change is one command.
//!
//! It never touches the text ruler or the page rulers: those sit in the canvas margins and are
//! drawn and handled before this overlay.

use craft::behavior::WheelUnit;
use craft::behavior::canvas::CanvasView;
use craft::ui::canvas::CanvasSpace;
use deckcraft_engine::ToolKind;
use deckcraft_engine::ruler::{self, RulerState};
use deckcraft_geom::Point;
use egui::epaint::TextShape;
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2, vec2};

use crate::SlideApp;
use crate::theme::Tokens;

/// What a press on the ruler started.
#[derive(Clone, Copy, Debug)]
enum Grab {
    /// Dragging the body: each pass moves the ruler as it is then by the pointer's step since the
    /// last pass, so a concurrent `draw.ruler` write is kept instead of overwritten.
    Move { last: Point },
    /// Dragging the dial around: the pointer position of the last applied step, the press point and
    /// whether the pointer moved past the click threshold (a click that did not is a request to
    /// type the angle). Each bearing step is measured about the ruler's current centre and added
    /// to its current angle, so a concurrent placement does not turn it.
    Turn { last: Pos2, at: Pos2, moved: bool },
}

/// How far the pointer must move before the dial turns: a press that stays within this distance
/// of its start is a click, and a click on the dial types the angle.
const TURN_THRESHOLD: f32 = 3.0;

/// The typed-angle field, in egui's temporary store so it needs no application field.
#[derive(Clone, Debug, Default)]
struct AngleEdit {
    text: String,
    /// Whether the field has asked for the keyboard focus: it asks once, when it opens, so that
    /// clicking away from it can close it.
    focused: bool,
}

/// The temp-store key of the typed-angle field.
fn edit_id(ui: &Ui) -> egui::Id {
    ui.scope_id().with("stencil_ruler_angle")
}

/// The temp-store key of the degree dial: a fixed id, so the dial is the same control in every
/// canvas and can be given the keyboard focus from anywhere.
pub(super) const DIAL_ID: &str = "deckcraft_stencil_ruler_dial";

/// The temp-store key of the degree dial.
fn dial_id(_ui: &Ui) -> egui::Id {
    egui::Id::unique(DIAL_ID)
}

/// The temp-store key of the active grab.
fn grab_id(ui: &Ui) -> egui::Id {
    ui.scope_id().with("stencil_ruler_grab")
}

/// Drop a grab kept across a pass that does not show the overlay (an animation preview), so a
/// release there cannot leave a stale grab for the next press. The angle field disappears with
/// the overlay too and egui drops its focus, so clear the flag that says it already asked for
/// focus: it must ask again when the overlay returns, or clicking away cannot close it.
pub(super) fn forget_grab(ui: &Ui) {
    ui.data_mut(|d| {
        d.remove_temp::<Option<Grab>>(grab_id(ui));
        if let Some(mut ed) = d.get_temp::<AngleEdit>(edit_id(ui)) {
            ed.focused = false;
            d.insert_temp(edit_id(ui), ed);
        }
    });
}

/// Wheel notches left over from the last frame: a trackpad sends a few points at a time, so the
/// fraction that did not yet reach a whole notch is carried, as the slide wheel does.
fn wheel_id(ui: &Ui) -> egui::Id {
    ui.scope_id().with("stencil_ruler_wheel")
}

/// A slide point on screen.
fn to_pos(view: CanvasView, p: Point) -> Pos2 {
    view.to_screen(p)
}

/// A unit direction and normal for the ruler's angle.
fn axes(r: &RulerState) -> (Vec2, Vec2) {
    let a = ruler::normalize_angle(r.angle).to_radians() as f32;
    (vec2(a.cos(), a.sin()), vec2(-a.sin(), a.cos()))
}

/// The body's four corners on screen.
fn body(r: &RulerState, view: CanvasView) -> Vec<Pos2> {
    let (dir, nor) = axes(r);
    let c = to_pos(view, r.center());
    let half = (ruler::LENGTH / 2.0) as f32 * view.zoom as f32;
    let wide = ruler::HALF_WIDTH as f32 * view.zoom as f32;
    let (a, b) = (dir * half, nor * wide);
    vec![c - a - b, c + a - b, c + a + b, c - a + b]
}

/// Is the pointer over the ruler body or its dial?
pub(super) fn hit(r: &RulerState, view: CanvasView, at: Pos2) -> bool {
    let p = view.to_doc(at);
    ruler::contains(r, p) || ruler::on_dial(r, p)
}

/// The wheel over the ruler turns it 1° per notch around the pointer. The canvas hands its body
/// the pass's wheel share; the ruler claims it while the pointer is over the body, so the view
/// stays and the wheel turns the ruler instead. Returns `true` when the ruler owns this pass's
/// wheel share — including a fractional trackpad share that has not yet reached a whole notch —
/// so the canvas can keep it out of the tool's wheel handling too.
pub(super) fn wheel(app: &mut SlideApp, ui: &Ui, space: &CanvasSpace) -> bool {
    let r = app.session.view.ruler;
    if !r.visible || app.session.tool.dragging() || app.anim_preview_active() {
        return false;
    }
    // A menu or popup over the canvas owns the wheel, even where its frame only covers the ruler.
    if egui::Popup::is_any_open(ui.ctx()) {
        return false;
    }
    let Some(wheel) = space.wheel() else { return false };
    // Ctrl/Cmd+wheel and a pinch zoom the canvas and must not also turn the ruler.
    if wheel.zoom != 1.0 || wheel.zooms || wheel.touch_zoom != 1.0 || wheel.touch_pan != Vec2::ZERO {
        return false;
    }
    let view = space.view;
    let Some(at) = ui.input(|i| i.pointer.hover_pos()).filter(|p| view.rect.contains(*p)) else { return false };
    if !hit(&r, view, at) {
        return false;
    }
    // Claim the whole share: the wheel belongs to the ruler while the pointer is over it.
    if !space.claim_wheel(ui.ctx(), wheel.scroll) {
        return false;
    }
    // A body drag or a dial turn owns the pointer. Turning about the pointer now would move the
    // centre that the grab restores; claim the share first so the canvas does not scroll under it.
    if ui.data_mut(|d| d.get_temp::<Option<Grab>>(grab_id(ui))).flatten().is_some() {
        return true;
    }
    // Read notches, not points: one notch is one degree, and a trackpad sends a fraction of a
    // notch per frame, so the remainder is kept for the next frame.
    let notches = match wheel.unit {
        WheelUnit::Line => f64::from(wheel.lines.y),
        // A point-unit wheel reports about 50 points for one notch.
        WheelUnit::Point => f64::from(wheel.scroll.y) / 50.0,
        WheelUnit::Page => f64::from(wheel.scroll.y) * 5.0 / f64::from(view.rect.height().max(1.0)),
        _ => 0.0,
    };
    if !notches.is_finite() {
        return true;
    }
    let mut carried: f64 = ui.data_mut(|d| d.get_temp(wheel_id(ui)).unwrap_or(0.0));
    // A change of direction drops what was left, so reversing turns immediately.
    if carried * notches < 0.0 {
        carried = 0.0;
    }
    carried += notches;
    // Whole notches only: a slow trackpad flick should not jitter the angle.
    let steps = carried.trunc().clamp(-90.0, 90.0);
    carried = if steps.abs() >= 90.0 { 0.0 } else { carried - steps };
    ui.data_mut(|d| d.insert_temp(wheel_id(ui), carried));
    if steps != 0.0 {
        let turned = ruler::rotate_about(&r, view.to_doc(at), -steps);
        let _ = app.run("draw.ruler", serde_json::json!({"x": turned.x, "y": turned.y, "angle": turned.angle}));
    }
    true
}

/// Paint the ruler and handle presses and drags on it. Returns `true` when it owns the pointer
/// this frame (the slide must not also receive the press). `canvas_press` is whether the canvas's
/// background part owns this pass's press: a scrollbar, a popup or another canvas control that
/// took the press keeps it, and only a press the canvas itself owns starts a ruler grab.
pub(super) fn overlay(app: &mut SlideApp, ui: &mut Ui, space: &CanvasSpace, canvas_press: bool) -> bool {
    let r = app.session.view.ruler;
    if !r.visible {
        ui.data_mut(|d| d.remove_temp::<Option<Grab>>(grab_id(ui)));
        ui.data_mut(|d| d.remove_temp::<AngleEdit>(edit_id(ui)));
        ui.data_mut(|d| d.remove_temp::<f64>(wheel_id(ui)));
        return false;
    }
    let view = space.view;
    let avail = view.rect;
    let t = Tokens::get(ui.ctx());
    let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(avail));
    paint(&painter, view, &r, &t, app.session.prefs.units);
    let dial_rect = Rect::from_center_size(
        to_pos(view, r.center()),
        vec2(2.0 * ruler::DIAL as f32 * view.zoom as f32, 2.0 * ruler::DIAL as f32 * view.zoom as f32),
    );
    // The degree dial is a control: it takes the keyboard focus, says what it is, and the
    // keyboard opens the angle editor just as a click on it does. With the pen, and while a
    // drawing gesture stays pending between clicks (a freeform or curve body), the ruler is only
    // a guide, so the dial stays hover-only and cannot withhold the press the tool needs.
    let sense = if matches!(app.session.tool.kind, ToolKind::Ink { .. }) || app.session.tool.dragging() { Sense::hover() } else { Sense::click() };
    let dial = ui.interact(dial_rect, dial_id(ui), sense);
    dial.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::Button, true, crate::tl!("Ruler angle"));
        info.value = Some(r.angle);
        info
    });
    if ui.data_mut(|d| d.get_temp::<AngleEdit>(edit_id(ui))).is_some() {
        return angle_editor(app, ui, &dial_rect);
    }
    if app.session.tool.dragging() || app.anim_preview_active() {
        return false;
    }
    let (pressed, down, released, at) =
        ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.primary_released(), i.pointer.interact_pos()));
    let over_canvas = at.is_some_and(|p| avail.contains(p));
    let mut grab: Option<Grab> = ui.data_mut(|d| d.get_temp::<Option<Grab>>(grab_id(ui))).flatten();
    let mut consumed = false;
    // With a pen, the ruler is a drawing guide: the stroke starts on the slide even over the body.
    // A grab that is still open is dropped first, and the release that ends it stays the ruler's,
    // so the slide does not see a click where the ruler was.
    if matches!(app.session.tool.kind, ToolKind::Ink { .. }) {
        consumed = released && grab.is_some();
        grab = None;
        ui.data_mut(|d| d.insert_temp(grab_id(ui), grab));
        return consumed;
    }
    // The dial is a raw egui widget: craft's canvas background press is idle when that widget
    // takes the press, so drive the turn grab from the dial's own response. A click still opens
    // the angle editor on release below; the keyboard path is unchanged.
    if grab.is_none()
        && pressed
        && dial.is_pointer_button_down_on()
        && let Some(at) = at
    {
        let slide = view.to_doc(at);
        if ruler::on_dial(&r, slide) {
            grab = Some(Grab::Turn { last: at, at, moved: false });
        } else if hit(&r, view, at) {
            // The dial widget's square reaches past the round grip onto the body's corners: a
            // press there drags the body, as the canvas withheld its press for the widget.
            grab = Some(Grab::Move { last: slide });
            consumed = true;
        }
    }
    if pressed
        && canvas_press
        && over_canvas
        && let Some(at) = at
        && hit(&r, view, at)
    {
        let slide = view.to_doc(at);
        grab = Some(if ruler::on_dial(&r, slide) { Grab::Turn { last: at, at, moved: false } } else { Grab::Move { last: slide } });
        consumed = true;
        ui.ctx().request_repaint();
    }
    // The release frame carries the gesture's last movement too: egui reports `down` false once
    // the button is released, so a move and a release in one frame must still reach the grab.
    if (down || released)
        && let (Some(g), Some(at)) = (grab, at)
    {
        let slide = view.to_doc(at);
        consumed = true;
        match g {
            Grab::Move { last } => {
                let step = slide - last;
                let _ = app.run("draw.ruler", serde_json::json!({"x": r.x + step.x, "y": r.y + step.y}));
                grab = Some(Grab::Move { last: slide });
            }
            Grab::Turn { last, at: press, moved } => {
                // The dial turns only once the pointer has moved away from the press: a press
                // that stayed put is a click, and a click types the angle.
                let moved = moved || (at - press).length() > TURN_THRESHOLD;
                let mut next = Grab::Turn { last, at: press, moved };
                if moved {
                    // Both bearings use the ruler's current centre, so moving the ruler while the
                    // dial is held does not turn it without pointer movement.
                    let step = atan2_deg(r.center(), slide) - atan2_deg(r.center(), view.to_doc(last));
                    let _ = app.run("draw.ruler", serde_json::json!({"angle": ruler::normalize_angle(r.angle + step)}));
                    next = Grab::Turn { last: at, at: press, moved };
                }
                grab = Some(next);
            }
        }
    }
    if released {
        // A press and release in one input frame leaves no held grab for the dial: egui reports
        // the click on the dial's own response, so that opens the angle editor too.
        let clicked_dial = dial.clicked();
        let dial_click = matches!(grab, Some(Grab::Turn { moved: false, .. })) || (grab.is_none() && clicked_dial);
        if dial_click
            && let Some(at) = at
            && ruler::on_dial(&r, view.to_doc(at))
        {
            // A click on the degree readout types an exact angle; the field starts empty so the
            // typed number replaces the angle the dial already shows.
            ui.data_mut(|d| d.insert_temp(edit_id(ui), AngleEdit::default()));
            ui.ctx().request_repaint();
            consumed = true;
        }
        // The release that ends a ruler grab is the ruler's too: the slide must not see it as a
        // click or a double-click on the text under the body.
        consumed |= grab.is_some() || clicked_dial;
        grab = None;
    }
    // The dial with the keyboard focus opens the angle editor, like a click on it does.
    if ui.memory(|m| m.has_focus(dial_id(ui))) && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space)) {
        ui.data_mut(|d| d.insert_temp(edit_id(ui), AngleEdit::default()));
        ui.ctx().request_repaint();
        consumed = true;
    }
    // An accessibility activation is a click with no pointer press or release, and needs no
    // pointer position. Pointer clicks are handled in the release block above.
    if !pressed && !released && grab.is_none() && dial.clicked() {
        ui.data_mut(|d| d.insert_temp(edit_id(ui), AngleEdit::default()));
        ui.ctx().request_repaint();
        consumed = true;
    }
    if !down && !released {
        grab = None;
    }
    ui.data_mut(|d| d.insert_temp(grab_id(ui), grab));
    // While a ruler grab is active every frame is the ruler's, motion or not: the slide's tool
    // must not start its own drag halfway through the gesture.
    consumed || grab.is_some()
}

fn atan2_deg(from: Point, to: Point) -> f64 {
    (to.y - from.y).atan2(to.x - from.x) * 180.0 / std::f64::consts::PI
}

/// The degree field on the dial: Return commits, Escape cancels, clicking away commits.
fn angle_editor(app: &mut SlideApp, ui: &mut Ui, dial: &Rect) -> bool {
    let Some(mut ed) = ui.data_mut(|d| d.get_temp::<AngleEdit>(edit_id(ui))) else { return true };
    let field = Rect::from_center_size(dial.center(), vec2(78.0, 22.0));
    let resp = ui.put(
        field,
        egui::TextEdit::singleline(&mut ed.text)
            .align(egui::Align2::CENTER_CENTER)
            .font(egui::FontId::proportional(12.0))
            .margin(vec2(3.0, 2.0))
            .hint_text("0-360"),
    );
    // The field is a named control in the accessibility tree: the same translated name as the
    // dial it replaces, with the numeric range as its placeholder hint.
    let label = crate::tl!("Ruler angle");
    ui.ctx().accesskit_node_builder(resp.id, |node| node.set_label(label));
    if !resp.has_focus() && !ed.focused {
        // The field asks for the keyboard focus until it has it, and then stops: asking again on
        // every frame would take the focus back from wherever the user clicked.
        resp.request_focus();
    }
    ed.focused = resp.has_focus() || ed.focused;
    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter)) && (resp.has_focus() || resp.lost_focus());
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        ui.ctx().memory_mut(|m| m.stop_text_input());
        ui.data_mut(|d| d.remove_temp::<AngleEdit>(edit_id(ui)));
        return true;
    }
    if enter || resp.lost_focus() {
        if let Some(v) = ed.text.trim().trim_end_matches(['°', ' ']).trim().parse::<f64>().ok().filter(|v| v.is_finite()) {
            let _ = app.run("draw.ruler", serde_json::json!({"angle": ruler::normalize_angle(v)}));
        }
        ui.data_mut(|d| d.remove_temp::<AngleEdit>(edit_id(ui)));
        return true;
    }
    ui.data_mut(|d| d.insert_temp(edit_id(ui), ed));
    true
}

/// How translucent the ruler body is over the slide, in 0..=255.
const BODY_ALPHA: u8 = 230;

/// The ruler's colours, derived from the theme tokens so every theme draws it legibly: the body
/// is the theme's control surface made translucent, the scale uses the theme's text so it reads
/// on the body over white and black slide content, the outline uses the theme's secondary text,
/// the shadow its shadow, and the dial its card, text and accent colours.
#[derive(Clone, Copy, Debug)]
pub(super) struct RulerColours {
    /// The translucent ruler body.
    pub body: Color32,
    /// The body outline, edge ticks and dial rim.
    pub edge: Color32,
    /// The numbers on the scale.
    pub label: Color32,
    /// The body and dial shadow.
    pub shadow: Color32,
    /// The degree dial's background, readout and marks.
    pub dial_bg: Color32,
    pub dial_fg: Color32,
    pub dial_tick: Color32,
}

impl RulerColours {
    pub(super) fn from_tokens(t: &Tokens) -> Self {
        let control = t.control;
        RulerColours {
            body: Color32::from_rgba_unmultiplied(control.r(), control.g(), control.b(), BODY_ALPHA),
            edge: t.text_dim,
            label: t.text,
            shadow: t.shadow,
            dial_bg: t.card,
            dial_fg: t.text,
            dial_tick: t.accent,
        }
    }
}

/// The ruler body, its scale and the degree dial.
fn paint(p: &egui::Painter, view: CanvasView, r: &RulerState, t: &Tokens, unit: deckcraft_geom::Unit) {
    let colours = RulerColours::from_tokens(t);
    let quad = body(r, view);
    let shadow: Vec<Pos2> = quad.iter().map(|q| *q + vec2(1.5, 2.5)).collect();
    p.add(egui::Shape::convex_polygon(shadow, colours.shadow, Stroke::NONE));
    p.add(egui::Shape::convex_polygon(quad, colours.body, Stroke::new(1.0, colours.edge)));
    let (dir, nor) = axes(r);
    let half = (ruler::LENGTH / 2.0) as f32;
    let edge = ruler::HALF_WIDTH as f32;
    let scale = view.zoom as f32;
    let c = to_pos(view, r.center());
    // The deck's unit sets the scale: quarter inches or half centimetres between minor ticks.
    let (step, sub) = super::rulers::tick_steps(unit);
    let major = step as f32;
    let minor = (step / f64::from(sub.max(1))) as f32;
    // Ticks and numbers are both counted from the left end, as on a ruler, so each long tick sits
    // under its number and neither runs past the ends of the body.
    let left = c - dir * half * scale;
    let n = (ruler::LENGTH as f32 / minor).floor() as i32;
    for i in 0..=n {
        let at = i as f32 * minor;
        let q = left + dir * at * scale;
        let fraction = (at / major).fract().abs();
        let is_major = fraction < 0.01 || 1.0 - fraction < 0.01;
        let len = if is_major { 11.0 } else { 5.5 };
        // Both edges, ticks pointing into the body.
        p.line_segment([q - nor * edge * scale, q - nor * (edge - len) * scale], Stroke::new(1.0, colours.edge));
        p.line_segment([q + nor * edge * scale, q + nor * (edge - len) * scale], Stroke::new(1.0, colours.edge));
    }
    // A number at each major step on both edges, counted from the left end as on a ruler.
    let a = text_angle(r);
    for v in 0..=(ruler::LENGTH as f32 / major).floor() as i32 {
        let q = left + dir * (v as f32 * major) * scale;
        let label = format!("{v}");
        for side in [1.0, -1.0] {
            let at = q + nor * (side * 8.0) * scale;
            let galley = p.layout_no_wrap(label.clone(), FontId::proportional(9.0), colours.label);
            p.add(TextShape::new(at, galley, colours.label).with_angle(a));
        }
    }
    // The degree dial: the rotation grip and the readout.
    let rad = ruler::DIAL as f32 * view.zoom as f32;
    p.circle_filled(c + vec2(1.0, 1.5), rad, colours.shadow);
    p.circle(c, rad, colours.dial_bg, Stroke::new(1.0, colours.edge));
    for k in 0..12 {
        let ang = (k as f32) / 12.0 * std::f32::consts::TAU;
        let d = vec2(ang.cos(), ang.sin());
        if k % 3 == 0 {
            p.line_segment([c + d * (rad - 0.5), c + d * (rad - 4.0)], Stroke::new(1.4, colours.dial_tick));
        }
    }
    p.text(c, Align2::CENTER_CENTER, format!("{:.0}", r.angle), FontId::proportional(12.0), colours.dial_fg);
}

/// Text along the ruler but never upside down, so both edges read.
fn text_angle(r: &RulerState) -> f32 {
    let mut a = ruler::normalize_angle(r.angle) as f32;
    if a > 90.0 && a <= 270.0 {
        a += 180.0;
    }
    a.to_radians()
}
