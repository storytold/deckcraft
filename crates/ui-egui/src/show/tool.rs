use super::commands::{ShowCommands, ShowWindow, run_command};
use super::media::{Pick, Under, media_hit, shapes_under_pointer};
use super::{Blank, Click, LinkJump, Show, ShowZoomInputs};
use craft::behavior::kurbo::{Point, Size};
use craft::behavior::{CancelReason, Cursor, CursorIcon, PointerButton};
use craft::keymap::Mods;
use craft::ui::canvas::{CanvasTool, NavigationOptions, ToolAction, ToolContext, ToolKey, ToolPath, ToolPointer, TurnAxis, wheel_turn};
use craft::ui::primitives::{DataStrokeWidth, DataWidth, Draw, HAlign, PaintShape, TextRun, Wrap};
use craft::ui::style::{DataColor, Ink, StateSet, TypeRole};
use deckcraft_anim::ShowAction;
use deckcraft_model::Presentation;
use egui::{Color32, CornerRadius, Pos2, Rect, pos2, vec2};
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
            // A recorded take keeps the laser pointer's path, not only its last painted dot.
            if self.show.laser
                && self.show.capturing
                && let Some(pointer) = cx.pointer
                && !(self.show.record && !self.show.recording_preview && self.show.record_view.chrome_contains(cx.rect, pointer.pos))
            {
                let at = self.show.view.to_doc(pointer.pos);
                let t_ms = ((now - self.show.slide_start).max(0.0) * 1000.0) as u32;
                self.show.note_laser(at.x, at.y, t_ms);
            }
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
        // Record shell chrome owns its pointer: a click on a control or the notes pane must not
        // also turn the page or leave ink on the slide beneath it.
        if self.show.record && !self.show.recording_preview && self.show.record_view.chrome_contains(cx.rect, pointer.pos) {
            return ToolAction::Ignored;
        }
        if !self.show.pen && self.show.ink_mode() == super::InkMode::Eraser && pointer.button == PointerButton::Primary {
            let at = self.show.view.to_doc(pointer.pos);
            if self.slide_point(at) {
                self.show.erase_ink_at(at, self.doc.slide_size.width, self.doc.slide_size.height);
                cx.request_repaint();
            }
            return ToolAction::Claimed;
        }
        if self.show.pen && pointer.button == PointerButton::Primary {
            let at = self.show.view.to_doc(pointer.pos);
            if !self.slide_point(at) {
                return ToolAction::Ignored;
            }
            let mode = self.show.ink_mode();
            self.show.strokes.push(vec![at]);
            self.show.stroke_styles.push((mode, self.show.ink_color(), INK_WIDTH as f64 * mode.width_scale()));
            // Each point remembers whether the take was capturing while it was drawn.
            self.show.stroke_captured.push(vec![self.show.capturing]);
            cx.request_repaint();
        }
        ToolAction::Claimed
    }

    fn drag(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        if !self.show.pen && self.show.ink_mode() == super::InkMode::Eraser && pointer.button == PointerButton::Primary {
            let at = self.show.view.to_doc(pointer.pos);
            if self.slide_point(at) {
                self.show.erase_ink_at(at, self.doc.slide_size.width, self.doc.slide_size.height);
                cx.request_repaint();
            }
            return;
        }
        if !self.show.pen || pointer.button != PointerButton::Primary {
            return;
        }
        let at = self.show.view.to_doc(pointer.pos);
        if self.slide_point(at)
            && let Some(stroke) = self.show.strokes.last_mut()
            && stroke.last() != Some(&at)
        {
            let captured = self.show.capturing;
            stroke.push(at);
            if let Some(flags) = self.show.stroke_captured.last_mut() {
                flags.push(captured);
            }
            cx.request_repaint();
        }
    }

    fn release(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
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
        // Selecting Eraser clears `show.pen`; the release that ends that press must not run
        // the slide click either.
        if !self.show.pen && self.show.ink_mode() == super::InkMode::Eraser {
            return;
        }
        let now = self.time(cx);
        if self.show.pen {
            // A press without movement leaves no ink geometry behind.
            if self.show.strokes.last().is_some_and(|stroke| stroke.len() < 2) {
                self.show.strokes.pop();
                self.show.stroke_styles.pop();
                self.show.stroke_captured.pop();
                return;
            }
            // Keep the stroke for live drawing and, during a take, also hand it to the recording
            // in normalized slide coordinates with its entry-relative time. Capture is decided per
            // point (stroke_captured), so a stroke released after Pause still keeps its captured
            // prefix.
            if let Some(stroke) = self.show.strokes.last()
            {
                let (w, h) = (self.doc.slide_size.width, self.doc.slide_size.height);
                if w > 0.0 && h > 0.0 {
                    // Only the points drawn while the take was capturing belong to it: a point
                    // drawn while the take was paused is the presenter's, not the recording's.
                    let points: Vec<Pos2> = stroke
                        .iter()
                        .zip(self.show.stroke_captured.last().map(|c| c.as_slice()).unwrap_or(&[]))
                        .filter(|(_, captured)| **captured)
                        .map(|(p, _)| pos2((p.x / w) as f32, (p.y / h) as f32))
                        .collect();
                    if points.len() >= 2 {
                        let at_ms = ((now - self.show.slide_start).max(0.0) * 1000.0) as u32;
                        let mode = self.show.ink_mode();
                        self.show.ink_strokes.push(super::InkStroke {
                            points,
                            mode,
                            color: self.show.ink_color(),
                            width: INK_WIDTH as f64 * mode.width_scale(),
                            at_ms: Some(at_ms),
                            in_take: true,
                        });
                    }
                }
            }
            return;
        }
        let at = self.show.view.to_doc(pointer.pos);
        self.hit(pointer, cx);
        // Canvas controls own their initiating presses before the background tool. Media shape
        // clicks are independent of the visibility of their playback controls.
        if self.on_slide()
            && let Some((id, _)) = media_hit(self.doc, self.show.state.slide, at)
        {
            self.show.media_cues.push((id, "pause".into()));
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
            self.show.stroke_styles.pop();
            self.show.stroke_captured.pop();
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
        self.out.keep &= run_command(self.show, self.doc, now, command, ShowWindow::Audience, &zoom);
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
        for (i, stroke) in self.show.strokes.iter().enumerate() {
            if stroke.len() > 1 {
                let (_, color, width) =
                    self.show.stroke_styles.get(i).copied().unwrap_or((super::InkMode::Pen, self.doc.show.pen_color, INK_WIDTH as f64));
                let points = stroke.iter().map(|at| self.show.view.to_screen(*at)).collect();
                draw.stroke(&PaintShape::Path(points), DataStrokeWidth::Data(DataWidth::points(width as f32)), DataColor::new(data_color(color)));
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::show::InkMode;
    use craft::behavior::CanvasView;
    use serde_json::json;

    #[test]
    fn an_eraser_release_does_not_advance_the_slide() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({})).unwrap();
        let doc: Arc<Presentation> = session.active().unwrap().doc.clone();
        let mut show = Show::new(&doc, 0, false, false);
        let (w, h) = (doc.slide_size.width, doc.slide_size.height);
        show.view = CanvasView::new(Rect::from_min_size(pos2(0.0, 0.0), vec2(w as f32, h as f32)), Point::new(w / 2.0, h / 2.0), 1.0);
        show.set_ink_mode(InkMode::Eraser);
        show.strokes.push(vec![Point::new(100.0, 100.0), Point::new(200.0, 100.0)]);
        show.stroke_styles.push((InkMode::Pen, deckcraft_color::Rgba::rgb(0, 0, 0), 3.0));
        let at = show.view.to_screen(Point::new(150.0, 100.0));
        let pointer = ToolPointer::new(at, PointerButton::Primary, 1.0);
        let rect = show.view.rect;
        let mut cx = ToolContext::new(rect, None).pointer(Some(pointer)).time(1.0);
        let mut out = Out { keep: true, actions: vec![] };
        let mut tool = ShowTool { show: &mut show, doc: &doc, under: None, out: &mut out };
        assert!(matches!(tool.press(&pointer, &mut cx), ToolAction::Claimed));
        tool.release(&pointer, &mut cx);
        assert!(show.strokes.is_empty(), "the eraser removed the stroke");
        assert_eq!(show.state.slide, 0, "an eraser release does not advance the slide");
    }
}
