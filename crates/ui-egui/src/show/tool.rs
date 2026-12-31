use super::commands::{ShowCommands, ShowWindow, run_command};
use super::media::{Pick, Under, media_hit, shapes_under_pointer};
use super::{Blank, Click, InkMode, LinkJump, MicSlot, Show, ShowZoomInputs};
use craft::behavior::kurbo::{Point, Size};
use craft::behavior::{CancelReason, Cursor, CursorIcon, PointerButton};
use craft::keymap::Mods;
use craft::ui::canvas::{CanvasTool, NavigationOptions, ToolAction, ToolContext, ToolKey, ToolPath, ToolPointer, TurnAxis, wheel_turn};
use craft::ui::primitives::{DataStrokeWidth, DataWidth, Draw, HAlign, PaintShape, TextRun, Wrap};
use craft::ui::style::{DataColor, Ink, StateSet, TypeRole};
use deckcraft_anim::ShowAction;
use deckcraft_model::Presentation;
use egui::{Color32, CornerRadius, Rect, pos2, vec2};
use std::sync::Arc;

craft::ui::words! {
    /// Translated hints painted over the audience canvas.
    struct ShowWords {
        /// The pending magnifier's instruction.
        zoom: plain = "Click the slide to zoom in. Esc cancels.";
        /// The prefix of the pending slide-number hint.
        goto: plain = "Go to slide";
        /// The rehearsal readout: the time on this slide and since the show began.
        rehearse: plain = "Slide {slide}   Total {total}";
        /// The pointer tool's accessible name.
        tool: plain = "Slide show";
    }
}

/// The audience pointer tool, rebuilt from the current pass's show and document.
pub(crate) struct ShowTool<'a> {
    /// Playback state shared with show commands.
    pub show: &'a mut Show,
    /// Document whose slide the canvas displays.
    pub doc: &'a Arc<Presentation>,
    /// This pass's animated hit targets, also used by the pointer cursor.
    pub under: Option<Under>,
    /// Actions the page applies after pointer dispatch.
    pub out: &'a mut Out,
    /// Microphone buffer a direct navigation drains into the departing slide.
    pub mic: &'a mut MicSlot,
}

/// Whether a stroke passes within `radius` slide points of `at`.
fn stroke_near(points: &[Point], at: Point, radius: f64) -> bool {
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len2 = dx * dx + dy * dy;
        let t = if len2 <= f64::EPSILON { 0.0 } else { (((at.x - a.x) * dx + (at.y - a.y) * dy) / len2).clamp(0.0, 1.0) };
        let (px, py) = (a.x + t * dx, a.y + t * dy);
        if (at.x - px).hypot(at.y - py) <= radius {
            return true;
        }
    }
    points.len() == 1 && (at.x - points[0].x).hypot(at.y - points[0].y) <= radius
}

/// Actions and the keep-show decision produced by one audience pass.
pub(crate) struct Out {
    /// Whether the show should remain open.
    pub keep: bool,
    /// Navigation actions awaiting the page's clock and media handling.
    pub actions: Vec<ShowAction>,
}

impl ShowTool<'_> {
    fn time(&self, cx: &ToolContext<'_>) -> f64 {
        self.show.clock(cx.time)
    }

    fn on_slide(&self) -> bool {
        !self.show.grid
            && !self.show.pen
            && !self.show.laser
            && !self.show.ended
            && self.show.blank.is_none()
            && !self.show.zoomed
            && !self.show.zoom_arm
    }

    fn slide_point(&self, at: Point) -> bool {
        at.x >= 0.0 && at.y >= 0.0 && at.x <= self.doc.slide_size.width && at.y <= self.doc.slide_size.height
    }

    fn hit(&mut self, pointer: &ToolPointer, cx: &ToolContext<'_>) {
        let at = self.show.view.to_doc(pointer.pos);
        let now = self.time(cx);
        self.under = if self.on_slide() { shapes_under_pointer(self.show, self.doc, at, now) } else { None };
    }

    fn next(&mut self, now: f64) {
        if self.show.ended {
            self.out.keep = false;
        } else if self.show.finish_transition(now) {
            // The wheel only finishes the slide's transition while it plays (#2084).
        } else {
            self.out.actions.push(self.show.state.next(self.doc));
        }
    }

    fn previous(&mut self) {
        self.show.ended = false;
        self.out.actions.push(self.show.state.prev(self.doc));
    }
}

impl CanvasTool for ShowTool<'_> {
    fn each_pass(&mut self, cx: &mut ToolContext<'_>) {
        let now = self.time(cx);
        // Only a move or entry event is movement: hover, a press-only rehover and key or modifier stir are not.
        if cx.pointer_moved() {
            self.show.last_move = now;
        }
        let Some(space) = cx.space() else { return };
        let scheme = space.zoom_scheme();
        self.show.view = space.view;
        self.show.view.rect = cx.rect;
        self.show.update_zoomed(space.pixels_per_point, &scheme);
        if !self.show.zoomed {
            let inputs = ShowZoomInputs {
                size: Size::new(self.doc.slide_size.width, self.doc.slide_size.height),
                pixels_per_point: space.pixels_per_point,
                scheme: &scheme,
            };
            // Restoring fit must not cancel a pending placement click.
            let armed = self.show.zoom_arm;
            self.show.dismiss_zoom(&inputs);
            self.show.zoom_arm = armed;
            cx.set_view(self.show.view);
        }
        if !self.show.zoomed
            && !self.show.pen
            && !self.show.grid
            && !self.show.wheel_taken
            && let Some(wheel) = space.wheel()
            && !wheel.zooms
        {
            let along = if wheel.gathered.x.abs() > wheel.gathered.y.abs() { wheel.scroll.x } else { wheel.scroll.y };
            let forward = along < 0.0;
            let notch = f64::from(NavigationOptions::default().wheel_line);
            if let Some(next) = wheel_turn(&wheel, Some(forward), notch, TurnAxis::Stronger) {
                if next {
                    let now = self.time(cx);
                    self.next(now);
                } else {
                    self.previous();
                }
            }
        }
        if let Some(pointer) = cx.pointer {
            self.hit(&pointer, cx);
        } else {
            self.under = None;
        }
        if self.show.hold.is_none() && (self.show.state.playing || self.show.state.trigger_playing() || self.show.trans.is_some()) {
            cx.request_repaint();
        }
    }

    fn takes(&self, button: PointerButton, _mods: Mods) -> bool {
        matches!(button, PointerButton::Primary | PointerButton::Secondary)
    }

    fn press(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) -> ToolAction {
        if self.show.grid {
            return ToolAction::Ignored;
        }
        if self.show.pen && pointer.button == PointerButton::Primary {
            let at = self.show.view.to_doc(pointer.pos);
            if !self.slide_point(at) {
                return ToolAction::Ignored;
            }
            self.show.strokes.push(vec![at]);
            self.show.gesture_down = true;
            // The recording's ink buffer is separate from the visible stroke list; a pen press
            // during a take must feed both, or the saved take has no stroke.
            if self.show.record && !self.show.recording_preview {
                let (w, h) = (self.doc.slide_size.width.max(1.0), self.doc.slide_size.height.max(1.0));
                let now = self.time(cx);
                let mode = self.show.ink_mode();
                let stroke = crate::show::InkStroke {
                    slide: self.show.state.slide,
                    points: vec![egui::pos2((at.x / w) as f32, (at.y / h) as f32)],
                    mode,
                    color: self.show.ink_color(),
                    width: ink_width(mode),
                    at_ms: Some(((now - self.show.slide_start).max(0.0) * 1000.0) as u32),
                    in_take: self.show.capturing && self.show.record_paused_at.is_none(),
                };
                self.show.ink_strokes.push(stroke.clone());
                self.show.ink_display.push(stroke);
            }
            cx.request_repaint();
        }
        ToolAction::Claimed
    }

    fn drag(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        if !self.show.pen || pointer.button != PointerButton::Primary {
            return;
        }
        let at = self.show.view.to_doc(pointer.pos);
        if self.slide_point(at)
            && let Some(stroke) = self.show.strokes.last_mut()
            && stroke.last() != Some(&at)
        {
            stroke.push(at);
            if self.show.record && !self.show.recording_preview {
                let (w, h) = (self.doc.slide_size.width.max(1.0), self.doc.slide_size.height.max(1.0));
                let p = egui::pos2((at.x / w) as f32, (at.y / h) as f32);
                if self.show.ink_strokes.last().is_none() {
                    // Pause stashed the gesture that was under the pointer; a resumed drag starts
                    // a fresh saved-take stroke while the visible path keeps the previous endpoint
                    // so the continuation joins without adding paused-only ink to the recording.
                    let now = self.time(cx);
                    let mode = self.show.ink_mode();
                    let previous_end = self.show.ink_display.last().and_then(|s| s.points.last().copied());
                    let stroke = crate::show::InkStroke {
                        slide: self.show.state.slide,
                        points: Vec::new(),
                        mode,
                        color: self.show.ink_color(),
                        width: ink_width(mode),
                        at_ms: Some(((now - self.show.slide_start).max(0.0) * 1000.0) as u32),
                        in_take: self.show.capturing && self.show.record_paused_at.is_none(),
                    };
                    self.show.ink_strokes.push(stroke.clone());
                    let mut display = stroke;
                    self.show.display_continuation = previous_end.is_some();
                    if let Some(prev) = previous_end {
                        display.points.push(prev);
                    }
                    self.show.ink_display.push(display);
                }
                for stroke in [self.show.ink_strokes.last_mut(), self.show.ink_display.last_mut()].into_iter().flatten() {
                    if stroke.points.last() != Some(&p) {
                        stroke.points.push(p);
                    }
                }
            }
            cx.request_repaint();
        }
    }

    fn release(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        if pointer.button == PointerButton::Primary {
            self.show.paused_gesture_prefix = false;
            self.show.display_continuation = false;
            self.show.gesture_down = false;
        }
        if self.show.grid {
            return;
        }
        if pointer.button == PointerButton::Secondary {
            if !self.show.ended && !self.show.zoomed && !self.show.zoom_arm {
                self.previous();
            }
            return;
        }
        if pointer.button != PointerButton::Primary {
            return;
        }
        if self.show.pen {
            // A press without movement leaves no ink geometry behind.
            if self.show.strokes.last().is_some_and(|stroke| stroke.len() < 2) {
                self.show.strokes.pop();
            }
            return;
        }
        // The eraser removes whole strokes near the click and consumes that gesture instead of
        // letting it fall through to slide navigation.
        if self.show.ink_mode() == InkMode::Eraser && self.on_slide() {
            let at = self.show.view.to_doc(pointer.pos);
            self.show.strokes.retain(|stroke| !stroke_near(stroke, at, 8.0));
            ctx_erase_ink(self.show, at, self.doc);
            cx.request_repaint();
            // The eraser owns the gesture even with no stroke near the click: falling through
            // would advance the slide instead of doing nothing.
            return;
        }
        // PLAN: plan error: ToolContext needs the release-click verdict from ToolHost::phase's PressPhase::Release to suppress actions after a drag (canvas-w4).
        let now = self.time(cx);
        let at = self.show.view.to_doc(pointer.pos);
        self.hit(pointer, cx);
        // Canvas controls own their initiating presses before the background tool. Media shape
        // clicks are independent of the visibility of their playback controls.
        if self.on_slide()
            && let Some((id, _)) = media_hit(self.doc, self.show.state.slide, at)
        {
            self.show.media_cues.push((id, super::media::MANUAL_TOGGLE.into(), now));
        } else if let Some(Pick::Text(link)) = self.under.as_ref().and_then(|under| under.pick.clone()) {
            match self.show.state.follow_link(self.doc, &link, self.show.last_viewed) {
                LinkJump::Show(action) => self.out.actions.push(action),
                LinkJump::Open(url) => cx.open_url(url),
                LinkJump::Exit => self.out.keep = false,
                LinkJump::None => {}
            }
        } else if self.show.zoom_arm {
            if self.slide_point(at)
                && let Some(space) = cx.space()
            {
                let scheme = space.zoom_scheme();
                self.show.zoom_at(
                    at,
                    &ShowZoomInputs {
                        size: Size::new(self.doc.slide_size.width, self.doc.slide_size.height),
                        pixels_per_point: space.pixels_per_point,
                        scheme: &scheme,
                    },
                );
                cx.set_view(self.show.view);
            }
        } else if self.show.zoomed {
            if let Some(space) = cx.space() {
                let scheme = space.zoom_scheme();
                self.show.dismiss_zoom(&ShowZoomInputs {
                    size: Size::new(self.doc.slide_size.width, self.doc.slide_size.height),
                    pixels_per_point: space.pixels_per_point,
                    scheme: &scheme,
                });
                cx.set_view(self.show.view);
            }
        } else if self.show.ended {
            self.out.keep = false;
        } else if self.show.blank.is_some() {
            self.show.blank = None;
        } else if self.show.finish_transition(now) {
            // The click only finishes the slide's transition (#2084).
        } else {
            let none = Under::default();
            match self.show.click_slide(self.doc, self.under.as_ref().unwrap_or(&none), now) {
                Click::Show(action) => self.out.actions.push(action),
                Click::Open(url) => cx.open_url(url),
                Click::Exit => self.out.keep = false,
                Click::Animated | Click::None => {}
            }
        }
        cx.request_repaint();
    }

    fn cancel(&mut self, _reason: CancelReason, cx: &mut ToolContext<'_>) {
        if self.show.pen && cx.pointer.is_some_and(|pointer| pointer.button == PointerButton::Primary) {
            self.show.strokes.pop();
            self.show.ink_strokes.pop();
            self.show.ink_display.pop();
            if self.show.paused_gesture_prefix && self.show.gesture_down && self.show.recorded.len() > self.show.paused_recorded_len {
                self.show.recorded.pop();
                // Pause kept the stashed gesture on the display layer; remove that prefix too only
                // when a continuation entry was created beyond it.
                if self.show.display_continuation {
                    self.show.ink_display.pop();
                }
            }
            self.show.paused_gesture_prefix = false;
            self.show.paused_recorded_len = 0;
            self.show.display_continuation = false;
            self.show.gesture_down = false;
            cx.request_repaint();
        }
    }

    /// The canvas routes the arrows to its tool, not to the scope's shortcuts: they run the show commands
    /// that bind them. Enter, Escape and the deletes stay with the show scope.
    fn key(&mut self, key: &ToolKey, cx: &mut ToolContext<'_>) -> bool {
        let command = match key {
            ToolKey::Nudge { direction, mods, .. } if mods.is_none() => {
                if direction.x > 0.0 || direction.y > 0.0 {
                    ShowCommands::Next
                } else {
                    ShowCommands::Previous
                }
            }
            _ => return false,
        };
        let Some(space) = cx.space() else { return false };
        let scheme = space.zoom_scheme();
        let zoom = ShowZoomInputs {
            size: Size::new(self.doc.slide_size.width, self.doc.slide_size.height),
            pixels_per_point: space.pixels_per_point,
            scheme: &scheme,
        };
        let now = self.time(cx);
        self.out.keep &= run_command(self.show, self.doc, now, command, ShowWindow::Audience, &zoom, self.mic);
        cx.request_repaint();
        true
    }

    fn takes_every_move(&self) -> bool {
        self.show.pen
    }

    fn autoscrolls(&self) -> bool {
        false
    }

    fn cursor(&self, _: &ToolContext<'_>) -> Cursor {
        let icon = if self.show.pen || self.show.zoom_arm || self.show.grid {
            CursorIcon::Crosshair
        } else if self.show.laser {
            CursorIcon::None
        } else if self.under.as_ref().is_some_and(|under| under.pick.is_some()) {
            CursorIcon::PointingHand
        } else {
            CursorIcon::Default
        };
        icon.into()
    }

    fn paint(&self, draw: &Draw<'_>, cx: &ToolContext<'_>) {
        let words = cx.words::<ShowWords>();
        if let Some(blank) = self.show.blank {
            let color = match blank {
                Blank::Black => Color32::BLACK,
                Blank::White => Color32::WHITE,
            };
            draw.data_fill(&PaintShape::Rect(cx.rect, CornerRadius::ZERO), DataColor::new(color));
        }
        if self.show.record && !self.show.recording_preview && !self.show.ink_display.is_empty() {
            let (w, h) = (self.doc.slide_size.width.max(1.0), self.doc.slide_size.height.max(1.0));
            for stroke in &self.show.ink_display {
                if stroke.slide != self.show.state.slide {
                    continue;
                }
                if stroke.points.len() > 1 {
                    let points = stroke.points.iter().map(|p| self.show.view.to_screen(Point::new(f64::from(p.x) * w, f64::from(p.y) * h))).collect();
                    let ink = if stroke.mode == crate::show::InkMode::Highlighter {
                        DataColor::new(Color32::from_rgba_unmultiplied(stroke.color.r, stroke.color.g, stroke.color.b, 102))
                    } else {
                        DataColor::new(data_color(stroke.color))
                    };
                    draw.stroke(&PaintShape::Path(points), DataStrokeWidth::Data(DataWidth::points(stroke.width as f32)), ink);
                }
            }
        } else {
            let ink = DataColor::new(data_color(self.doc.show.pen_color));
            for stroke in &self.show.strokes {
                if stroke.len() > 1 {
                    let points = stroke.iter().map(|at| self.show.view.to_screen(*at)).collect();
                    draw.stroke(&PaintShape::Path(points), DataStrokeWidth::Data(DataWidth::points(INK_WIDTH)), ink);
                }
            }
        }
        if self.show.laser
            && !self.show.ended
            && let Some(pointer) = cx.pointer
        {
            let color = data_color(self.doc.show.laser_color);
            draw.data_fill(
                &PaintShape::Circle(pointer.pos, LASER_HALO_RADIUS),
                DataColor::new(Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), LASER_HALO_ALPHA)),
            );
            draw.data_fill(&PaintShape::Circle(pointer.pos, LASER_DOT_RADIUS), DataColor::new(color));
        }
        if self.show.zoom_arm && !self.show.grid {
            hint(draw, cx, words.zoom.as_str(), HintPlace::Top);
        }
        if !self.show.goto.is_empty() {
            hint(draw, cx, &format!("{} {}", words.goto.as_str(), self.show.goto), HintPlace::LowerStart(self.picture_rect(cx)));
        }
        if self.show.rehearse && !self.show.ended {
            let now = self.time(cx);
            let text = words
                .rehearse
                .as_str()
                .replace("{slide}", &tenths(now - self.show.slide_start))
                .replace("{total}", &seconds(now - self.show.show_start));
            hint(draw, cx, &text, HintPlace::TopStart);
        }
    }

    fn command_form(&self) -> ToolPath {
        if self.show.pen {
            ToolPath::Freehand("slide show ink has no keyboard equivalent; Erase ink clears it")
        } else {
            ToolPath::Command("show commands")
        }
    }

    fn access(&self, cx: &ToolContext<'_>) -> Option<craft::ui::canvas::ToolAccess> {
        Some(craft::ui::canvas::ToolAccess::new(cx.words::<ShowWords>().tool.as_str()))
    }
}

/// The pen's stroke width in points, as the production show draws it.
const INK_WIDTH: f32 = 3.0;

/// Recorded ink keeps the highlighter's wider, translucent style next to the pen's.
fn ink_width(mode: crate::show::InkMode) -> f64 {
    match mode {
        crate::show::InkMode::Highlighter => f64::from(INK_WIDTH) * 4.0,
        _ => f64::from(INK_WIDTH),
    }
}

/// Remove recorded strokes near `at` (slide points) because the eraser's visible strokes are not
/// the recording's buffer.
fn ctx_erase_ink(show: &mut crate::show::Show, at: Point, doc: &deckcraft_model::Presentation) {
    let (w, h) = (doc.slide_size.width.max(1.0), doc.slide_size.height.max(1.0));
    show.ink_strokes.retain(|stroke| {
        let points: Vec<Point> = stroke.points.iter().map(|p| Point::new(f64::from(p.x) * w, f64::from(p.y) * h)).collect();
        !stroke_near(&points, at, 8.0)
    });
    let slide = show.state.slide;
    show.recorded.retain(|(recorded_slide, pts, ..)| {
        if *recorded_slide != slide {
            return true;
        }
        let points: Vec<Point> = pts.iter().map(|(x, y)| Point::new(*x, *y)).collect();
        !stroke_near(&points, at, 8.0)
    });
    show.ink_display.retain(|stroke| {
        if stroke.slide != slide {
            return true;
        }
        let points: Vec<Point> = stroke.points.iter().map(|p| Point::new(f64::from(p.x) * w, f64::from(p.y) * h)).collect();
        !stroke_near(&points, at, 8.0)
    });
}

/// The laser's translucent halo radius in points, as the production show draws it.
const LASER_HALO_RADIUS: f32 = 16.0;

/// The laser's opaque core radius in points, as the production show draws it.
const LASER_DOT_RADIUS: f32 = 5.5;

/// The laser halo's alpha, as the production show draws it.
const LASER_HALO_ALPHA: u8 = 70;

/// The document's pen or laser colour as an egui colour.
fn data_color(c: deckcraft_color::Rgba) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

impl ShowTool<'_> {
    /// The slide picture on screen, within the canvas.
    fn picture_rect(&self, cx: &ToolContext<'_>) -> Rect {
        let size = self.doc.slide_size;
        Rect::from_two_pos(self.show.view.to_screen(Point::ZERO), self.show.view.to_screen(Point::new(size.width, size.height))).intersect(cx.rect)
    }
}

/// Where a hint pill stands.
#[derive(Clone, Copy)]
enum HintPlace {
    /// Centred along the top of the canvas.
    Top,
    /// At the top start corner of the canvas.
    TopStart,
    /// At the lower start corner of the picture.
    LowerStart(Rect),
}

/// Paints `text` on the over-picture pill at `place`.
fn hint(draw: &Draw<'_>, cx: &ToolContext<'_>, text: &str, place: HintPlace) {
    let Some(style) = cx.style() else { return };
    let pad = style.tokens.space.pad.control;
    let gap = style.tokens.space.gap.section;
    let align = if matches!(place, HintPlace::Top) { HAlign::Center } else { HAlign::Start };
    let run = TextRun::new(text).role(TypeRole::BodyLarge).align(align).wrap(Wrap::Wrap).color(style.ink(Ink::OnDark));
    let room = match place {
        HintPlace::LowerStart(picture) => picture,
        HintPlace::Top | HintPlace::TopStart => cx.rect,
    }
    .shrink(gap);
    let layout = draw.layout(&run, (room.width() - 2.0 * pad).max(0.0));
    let size = (layout.size() + vec2(2.0 * pad, 2.0 * pad)).min(room.size().max(egui::Vec2::ZERO));
    let min = match place {
        HintPlace::Top => pos2(room.center().x - size.x / 2.0, room.top()),
        HintPlace::TopStart => room.min,
        HintPlace::LowerStart(_) => pos2(room.left(), room.bottom() - size.y),
    };
    let rect = Rect::from_min_size(min, size);
    draw.surface_look(rect, &style.over_picture_surface(), &StateSet::default());
    draw.clipped(rect, |draw| {
        draw.text(rect.shrink(pad), &run);
    });
}

/// `01:05.0`: minutes and seconds to the tenth.
fn tenths(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).floor() as u64;
    format!("{:02}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// `01:05`: minutes and whole seconds.
fn seconds(seconds: f64) -> String {
    let whole = seconds.max(0.0).floor() as u64;
    format!("{:02}:{:02}", whole / 60, whole % 60)
}
