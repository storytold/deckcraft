use std::ops::Range;

use craft::behavior::{MotionMode, kurbo::Point};
use craft::text::ui::editor::{
    CaretAffinity, CaretLine, CaretStop, ClickRuns, EditKind, EditorComposition, EditorEnd, HostLine, HostRun, TabKeys, TextEditor, TextEditorHost,
    TextEditorOutput, TextReplacement, TextSelection,
};
use craft::ui::canvas::CanvasSpace;
use craft::ui::contract::{Bind, Props as _, Show as _};
use craft::ui::runtime::{
    env::with_env,
    focus::{self, FocusRequest},
};
use deckcraft_engine::{Session, TextReplaceKind, TextSel, cmd::text};
use deckcraft_geom::Affine;
use deckcraft_model::{edit, text::TextBody};
use deckcraft_text::{Affinity, Pos, TextLayout};
use egui::{Rect, Ui};

/// Paragraph boundaries in the editor's character coordinates, including one separator per paragraph pair.
struct TextOffsets {
    text: String,
    paragraphs: Vec<Range<usize>>,
    bytes: Vec<usize>,
}

impl TextOffsets {
    fn new(body: Option<&TextBody>) -> Self {
        let mut text = String::new();
        let mut paragraphs = Vec::new();
        let mut offset = 0;
        for paragraph in body.into_iter().flat_map(|body| &body.paragraphs) {
            if !paragraphs.is_empty() {
                text.push('\n');
                offset += 1;
            }
            let value = paragraph.text();
            let end = offset + value.chars().count();
            text.push_str(&value);
            paragraphs.push(offset..end);
            offset = end;
        }
        let bytes = text.char_indices().map(|(byte, _)| byte).chain(std::iter::once(text.len())).collect();
        Self { text, paragraphs, bytes }
    }

    fn offset(&self, pos: (usize, usize)) -> usize {
        self.paragraphs.get(pos.0).map_or_else(|| self.paragraphs.last().map_or(0, |p| p.end), |p| p.start + pos.1.min(p.len()))
    }

    fn pos(&self, offset: usize) -> Pos {
        for (para, range) in self.paragraphs.iter().enumerate() {
            if offset <= range.end {
                return Pos { para, ch: offset.saturating_sub(range.start).min(range.len()) };
            }
        }
        Pos { para: self.paragraphs.len().saturating_sub(1), ch: self.paragraphs.last().map_or(0, Range::len) }
    }

    fn slice(&self, range: Range<usize>) -> &str {
        let start = self.bytes.get(range.start).copied().unwrap_or(self.text.len());
        let end = self.bytes.get(range.end).copied().unwrap_or(self.text.len());
        self.text.get(start..end).unwrap_or_default()
    }

    fn selection(&self, selection: &TextSel) -> TextSelection {
        TextSelection::new(self.offset(selection.anchor), self.offset(selection.caret)).with_affinity(if selection.at_line_end() {
            CaretAffinity::Upstream
        } else {
            CaretAffinity::Downstream
        })
    }

    fn apply(&self, selection: TextSelection, target: &mut TextSel) {
        let anchor = self.pos(selection.anchor);
        let caret = self.pos(selection.caret);
        target.anchor = (anchor.para, anchor.ch);
        target.caret = (caret.para, caret.ch);
        target.line_end = (selection.affinity == CaretAffinity::Upstream).then_some(target.caret);
    }
}

/// Adapts one edited engine body without retaining text or layout across passes.
struct EngineTextHost<'a> {
    session: &'a mut Session,
    target: TextSel,
    offsets: TextOffsets,
    frame: Option<(TextLayout, Affine)>,
    error: Option<String>,
}

impl<'a> EngineTextHost<'a> {
    fn new(session: &'a mut Session, target: TextSel) -> Self {
        let mut host = Self { session, target, offsets: TextOffsets::new(None), frame: None, error: None };
        host.refresh();
        host
    }

    fn refresh(&mut self) {
        let state = self.session.active();
        self.offsets = TextOffsets::new(state.and_then(|state| text::body_of(state, &self.target)));
        self.frame = state.and_then(|state| text::text_frame(state, &self.target));
    }

    fn select(&mut self, selection: TextSelection) {
        self.offsets.apply(selection, &mut self.target);
        let target = self.target.clone();
        if let Err(error) = self.session.select(|_, selection| selection.text = Some(target)) {
            self.error = Some(error.to_string());
        }
    }

    /// Reads back the text and the selection a command left in the session.
    fn adopt_selection(&mut self) -> Option<TextSelection> {
        self.target = self.session.active()?.selection.text.clone()?;
        self.refresh();
        Some(self.offsets.selection(&self.target))
    }

    fn bounds(&self, space: &CanvasSpace) -> Option<Rect> {
        let (layout, transform) = self.frame.as_ref()?;
        // The inner box also gives empty paragraphs a hit surface, without inventing padding around glyphs.
        let bounds = layout.bounds().union(layout.inner);
        Some(screen_bounds(quad(bounds).map(|p| space.view.to_screen(*transform * p))))
    }
}

impl TextEditorHost for EngineTextHost<'_> {
    fn text(&self) -> &str {
        &self.offsets.text
    }

    fn composition(&self) -> Option<EditorComposition> {
        let composition = self.session.active()?.composition.as_ref()?;
        let start = self.offsets.offset(composition.start);
        Some(EditorComposition::new(start..start + composition.len, composition.active.map(|(start, end)| start..end)))
    }

    fn settle_composition(&mut self) {
        self.session.settle_composition();
    }

    fn replace(&mut self, range: Range<usize>, text: &str, kind: EditKind) -> Option<TextReplacement> {
        let kind = match kind {
            EditKind::Typed => TextReplaceKind::Typed,
            EditKind::Pasted => TextReplaceKind::Pasted,
            EditKind::Deleted => TextReplaceKind::Deleted,
            EditKind::Composing => TextReplaceKind::Composing,
            EditKind::Committed => TextReplaceKind::Committed,
            _ => return None,
        };
        match self.session.replace_text_range(range, text, kind) {
            Ok(result) => {
                self.target = result.selection;
                self.refresh();
                Some(TextReplacement::new(result.range, self.offsets.selection(&self.target)))
            }
            Err(error) => {
                self.error = Some(error.to_string());
                None
            }
        }
    }

    fn hit(&mut self, at: Point) -> (usize, usize) {
        let Some(state) = self.session.active() else { return (0, 0) };
        let at = deckcraft_geom::Point::new(at.x, at.y);
        let pos = text::text_pos_at(state, &self.target, at);
        let line = self.frame.as_ref().and_then(|(layout, transform)| {
            let (_, affinity) = layout.hit_affinity(transform.inverse() * at);
            layout.line_index(Pos { para: pos.0, ch: pos.1 }, affinity)
        });
        (self.offsets.offset(pos), line.unwrap_or(0))
    }

    fn caret(&mut self, offset: usize, affinity: CaretAffinity) -> Option<CaretLine> {
        let state = self.session.active()?;
        if state.selection.math.is_some() {
            let (top, bottom) = deckcraft_engine::cmd::equation::math_caret_line(state)?;
            return Some(CaretLine::new(Point::new(top.x, top.y), Point::new(bottom.x, bottom.y)));
        }
        let mut target = self.target.clone();
        self.offsets.apply(TextSelection::caret_at(offset).with_affinity(affinity), &mut target);
        let (top, bottom) = text::caret_line(state, &target)?;
        Some(CaretLine::new(Point::new(top.x, top.y), Point::new(bottom.x, bottom.y)))
    }

    fn selection_quads(&mut self, range: Range<usize>) -> Vec<[Point; 4]> {
        let Some((layout, transform)) = &self.frame else { return Vec::new() };
        layout
            .selection_rects(self.offsets.pos(range.start), self.offsets.pos(range.end))
            .into_iter()
            .map(|rect| quad(rect).map(|p| document_point(*transform * p)))
            .collect()
    }

    fn underline_segments(&mut self, range: Range<usize>) -> Vec<[Point; 2]> {
        let Some((layout, transform)) = &self.frame else { return Vec::new() };
        layout
            .composition_underlines(self.offsets.pos(range.start), self.offsets.pos(range.end))
            .into_iter()
            .map(|(x0, x1, y)| [deckcraft_geom::Point::new(x0, y), deckcraft_geom::Point::new(x1, y)].map(|p| document_point(*transform * p)))
            .collect()
    }

    fn lines(&mut self) -> Vec<HostLine> {
        let Some((layout, transform)) = &self.frame else { return Vec::new() };
        layout
            .lines
            .iter()
            .map(|line| {
                let range = self.offsets.offset((line.para, line.start))..self.offsets.offset((line.para, line.end));
                let value = self.offsets.slice(range.clone()).to_owned();
                let rect = document_bounds(quad(deckcraft_geom::Rect::new(line.extent.0, line.top, line.extent.1, line.bottom)), *transform);
                let mut runs = Vec::new();
                let mut chars = value.char_indices().peekable();
                let mut index = 0;
                while let Some((start, _)) = chars.peek().copied() {
                    let rtl = line.levels.get(index).is_some_and(|level| level % 2 == 1);
                    let mut positions = Vec::new();
                    let mut widths = Vec::new();
                    let mut end = start;
                    while let Some((byte, character)) = chars.peek().copied() {
                        if line.levels.get(index).is_some_and(|level| level % 2 == 1) != rtl {
                            break;
                        }
                        chars.next();
                        let (left, right) = line.edges.get(index).copied().unwrap_or((line.extent.0, line.extent.0));
                        let a = *transform * deckcraft_geom::Point::new(left, line.baseline);
                        let b = *transform * deckcraft_geom::Point::new(right, line.baseline);
                        positions.push((a.x - f64::from(rect.left())) as f32);
                        widths.push((b - a).hypot() as f32);
                        end = byte + character.len_utf8();
                        index += 1;
                    }
                    runs.push(HostRun::new(start..end, rtl, positions, widths));
                }
                let baseline = (*transform * deckcraft_geom::Point::new(line.extent.0, line.baseline)).y as f32;
                HostLine::new(value, range, rect, baseline, runs)
            })
            .collect()
    }

    fn line_range(&mut self, line: usize) -> Range<usize> {
        self.frame
            .as_ref()
            .and_then(|(layout, _)| layout.lines.get(line))
            .map_or(0..0, |line| self.offsets.offset((line.para, line.start))..self.offsets.offset((line.para, line.end)))
    }

    fn line_step(&mut self, offset: usize, affinity: CaretAffinity, lines: i32) -> (usize, CaretAffinity) {
        let Some((layout, _)) = &self.frame else { return (offset, affinity) };
        let mut pos = self.offsets.pos(offset);
        let mut affinity = layout_affinity(affinity);
        let Some((x, _, _)) = layout.caret_drawn(pos, affinity) else { return (offset, editor_affinity(affinity)) };
        for _ in 0..lines.unsigned_abs().min(layout.lines.len() as u32) {
            let next = layout.vertical_affine(pos, affinity, lines > 0, x);
            if next == (pos, affinity) {
                break;
            }
            (pos, affinity) = next;
        }
        (self.offsets.offset((pos.para, pos.ch)), editor_affinity(affinity))
    }

    fn line_edge(&mut self, offset: usize, affinity: CaretAffinity, end: bool) -> (usize, CaretAffinity) {
        let Some((layout, _)) = &self.frame else { return (offset, affinity) };
        let pos = self.offsets.pos(offset);
        let affinity = layout_affinity(affinity);
        let (pos, affinity) =
            if end { layout.line_end_caret(pos, affinity) } else { (layout.line_bounds_affine(pos, affinity).0, Affinity::Downstream) };
        (self.offsets.offset((pos.para, pos.ch)), editor_affinity(affinity))
    }

    fn vertical(&self) -> bool {
        use deckcraft_engine::Target;
        use deckcraft_model::resolve::{self, Ctx};
        use deckcraft_model::text::TextDir;

        let Some(state) = self.session.active() else { return false };
        let doc = &state.doc;
        let context = match state.selection.target {
            Target::Slides => doc.slides.get(state.selection.slide).and_then(|slide| Ctx::for_slide(doc, slide)),
            Target::Master { master } => doc.masters.get(master).map(|master| Ctx::for_master(doc, master)),
            Target::Layout { master, layout } => {
                doc.masters.get(master).and_then(|master| master.layouts.get(layout).map(|layout| Ctx::for_layout(doc, master, layout)))
            }
            target @ (Target::Handout | Target::NotesMaster) => deckcraft_engine::page_master(doc, target).map(|master| Ctx::for_master(doc, master)),
        };
        let Some(context) = context else { return false };
        let Some(shape) = state.shape(self.target.shape) else { return false };
        let props = if let (Some((row, col)), deckcraft_model::ShapeKind::Table(table)) = (self.target.cell, &shape.kind) {
            let Some(cell) = table.cell(row, col) else { return false };
            deckcraft_render::table_cell_body(&context, table, row, col, cell).body
        } else {
            resolve::body(&context, shape)
        };
        props.vert.unwrap_or(TextDir::Horizontal) != TextDir::Horizontal
    }

    fn tab_keys(&mut self) -> Option<&mut dyn TabKeys> {
        Some(self)
    }

    fn caret_stop(&mut self, offset: usize, stop: CaretStop, forward: bool) -> Option<usize> {
        let body = text::body_of(self.session.active()?, &self.target)?;
        let pos = self.offsets.pos(offset);
        let pos = (pos.para, pos.ch);
        let to = match (stop, forward) {
            (CaretStop::Word, _) => edit::word_move(body, pos, forward),
            (CaretStop::Paragraph, false) => edit::para_up(body, pos),
            (CaretStop::Paragraph, true) => edit::para_down(body, pos),
            _ => return None,
        };
        Some(self.offsets.offset(to))
    }

    /// PowerPoint's word delete: from the selection's start, leaving the rest of it, with its smart spacing.
    fn delete_word(&mut self, selection: TextSelection, forward: bool) -> Option<TextSelection> {
        self.select(selection);
        let dir = if forward { "wordForward" } else { "wordBackward" };
        if let Err(error) = self.session.execute("text.delete", &serde_json::json!({"dir": dir})) {
            self.error = Some(error.to_string());
            return Some(selection);
        }
        self.adopt_selection()
    }

    fn copy_html(&mut self, selection: TextSelection) -> Option<String> {
        self.select(selection);
        match self.session.execute("edit.copy", &serde_json::json!({})) {
            Ok(reply) => reply.get("html").and_then(serde_json::Value::as_str).filter(|html| !html.is_empty()).map(str::to_owned),
            Err(error) => {
                self.error = Some(error.to_string());
                None
            }
        }
    }
}

impl TabKeys for EngineTextHost<'_> {
    /// Tab in a cell goes to the next cell, at a paragraph start or over a range it changes the list level; Shift+Tab
    /// elsewhere types a tab as Tab does.
    fn tab(&mut self, selection: TextSelection, back: bool) -> Option<TextSelection> {
        self.select(selection);
        match self.session.text_tab(back) {
            Ok(true) => self.adopt_selection(),
            Ok(false) if back => {
                let replaced = self.replace(selection.range(), "\t", EditKind::Typed)?;
                Some(replaced.selection)
            }
            Ok(false) => None,
            Err(error) => {
                self.error = Some(error.to_string());
                Some(selection)
            }
        }
    }
}

fn layout_affinity(affinity: CaretAffinity) -> Affinity {
    if affinity == CaretAffinity::Upstream { Affinity::Upstream } else { Affinity::Downstream }
}

fn editor_affinity(affinity: Affinity) -> CaretAffinity {
    if affinity == Affinity::Upstream { CaretAffinity::Upstream } else { CaretAffinity::Downstream }
}

fn document_point(point: deckcraft_geom::Point) -> Point {
    Point::new(point.x, point.y)
}

fn quad(rect: deckcraft_geom::Rect) -> [deckcraft_geom::Point; 4] {
    [(rect.x0, rect.y0), (rect.x1, rect.y0), (rect.x1, rect.y1), (rect.x0, rect.y1)].map(|(x, y)| deckcraft_geom::Point::new(x, y))
}

fn screen_bounds(points: [egui::Pos2; 4]) -> Rect {
    points.into_iter().fold(Rect::NOTHING, |rect, point| rect.union(Rect::from_min_max(point, point)))
}

fn document_bounds(points: [deckcraft_geom::Point; 4], transform: Affine) -> Rect {
    screen_bounds(points.map(|point| {
        let point = transform * point;
        egui::pos2(point.x as f32, point.y as f32)
    }))
}

/// Hosts the edited shape or cell while no dialog, palette, File view, opening overlay or other text field owns input.
/// The editor takes keyboard focus in the first pass it is shown, and again after a pass without it, including
/// frames in which the canvas was not laid out at all (the File view replaces it).
pub(crate) fn show_editor(app: &mut crate::SlideApp, ui: &mut Ui, space: &CanvasSpace) -> Option<TextEditorOutput> {
    let shown = egui::Id::unique("slide-text-editor-shown");
    let frame = ui.ctx().cumulative_frame_nr();
    let hosted = ui.data(|data| data.get_temp::<(egui::Id, u64)>(shown)).filter(|(_, at)| at + 1 >= frame).map(|(id, _)| id);
    let blocked = crate::dialogs::modal_open(ui.ctx()) || app.palette_open || app.backstage_open() || app.opening.is_some();
    let target = app.session.active().and_then(|state| {
        let target = state.selection.text.as_ref().filter(|target| !target.notes)?;
        Some((state.uid, target.clone()))
    });
    let (Some((uid, target)), false) = (target, blocked) else {
        ui.data_mut(|data| data.remove::<(egui::Id, u64)>(shown));
        return None;
    };
    let id = ui.make_persistent_id(("slide-text-editor", uid, target.shape, target.cell));
    if focus::focused_rec(ui.ctx()).is_some_and(|record| record.stop.id != id && record.stop.text && !record.stop.keys.is_document_editor()) {
        return None;
    }
    if let Err(error) = app.session.begin_text_edit_session() {
        app.set_status(error.to_string());
        return None;
    }
    let mut host = EngineTextHost::new(&mut app.session, target);
    let bounds = host.bounds(space)?;
    let mut selection = host.offsets.selection(&host.target);
    let mut editor = TextEditor::new(tl!("Text"), &mut host, Bind::bound(&mut selection)).id(id).click_runs(ClickRuns::Paragraphs);
    if hosted != Some(id) {
        editor = editor.request_focus(FocusRequest::Take);
    }
    ui.data_mut(|data| data.insert_temp(shown, (id, frame)));
    let output = if app.caret_blink == Some(false) {
        with_env(ui, |env| env.motion = Some(MotionMode::Off), |ui| editor.show_at(ui, bounds))
    } else {
        editor.show_at(ui, bounds)
    };
    if output.selection_changed || output.changed {
        host.select(selection);
    }
    let error = host.error.take();
    if let Some(error) = error {
        app.set_status(error);
    }
    if let Some(ended) = output.ended {
        match app.session.finish_text_edit_session(ended == EditorEnd::Cancel) {
            Ok(()) => {
                let _ = app.run("text.exit", serde_json::json!({}));
            }
            Err(error) => app.set_status(error.to_string()),
        }
    }
    Some(output)
}

/// Publishes the input method for the one selected shape while the slide has the keyboard and no editor focus owns it:
/// the canvas is then the app's own IME editor, so the platform composes and the first preedit starts editing the shape
/// (`Session::compose_text`, from the key stage). It also covers the frame that edit starts in, until the framework
/// editor takes the focus and adopts the composition. Keys and typed text stay with the key stage.
pub(crate) fn show_selection_ime(app: &mut crate::SlideApp, ui: &Ui, space: &CanvasSpace) {
    let ctx = ui.ctx();
    let viewport = ctx.viewport_id();
    let blocked = crate::dialogs::modal_open(ctx) || app.palette_open || app.backstage_open() || app.opening.is_some() || focus::has_any(ctx);
    let target = app.session.active().filter(|_| !blocked).and_then(|st| {
        let id = match &st.selection.text {
            Some(edited) if !edited.notes => edited.shape,
            Some(_) => return None,
            None if st.selection.shapes.len() == 1 => st.selection.shapes[0],
            None => return None,
        };
        let shape = st.shape(id)?;
        let x = deckcraft_engine::cmd::xfrm_of(&st.doc, &st.selection, shape);
        let a = x.affine();
        let rect = screen_bounds(quad(deckcraft_geom::Rect::new(0.0, 0.0, x.w, x.h)).map(|p| space.view.to_screen(a * p)));
        Some((egui::Id::unique(("slide-selection-ime", st.uid, id.0)), st.revision, rect))
    });
    let Some((owner, revision, rect)) = target else {
        app.selection_ime.observe(viewport, None);
        return;
    };
    let observation = egui::ime_context::ImeObservation::new(
        ctx.cumulative_frame_nr_for(viewport),
        ctx.cumulative_pass_nr_for(viewport),
        egui::ime_context::ImeTarget::new(owner, 0),
    )
    .purpose(egui::IMEPurpose::Normal)
    .unavailable_revision(revision);
    let Some(update) = app.selection_ime.observe(viewport, Some(observation)) else { return };
    ctx.output_mut(|output| {
        let mut ime = egui::output::IMEOutput::new(update.owner, update.context_generation, update.purpose, rect, rect);
        ime.surrounding_text = update.surrounding_text;
        ime.change_cause = update.change_cause;
        output.ime = Some(ime);
    });
}

/// Paints the active equation's argument highlight, bounding frame, grip, and options menu button.
pub(super) fn show_equation_overlay(app: &mut crate::SlideApp, ui: &mut Ui, space: &CanvasSpace) {
    let painter = ui.painter_at(space.view.rect);
    if let Some(st) = app.session.active()
        && st.selection.math.is_some()
        && let Some((r, to_slide)) = deckcraft_engine::cmd::equation::active_arg_rect(st)
    {
        let pts = [
            deckcraft_geom::Point::new(r.x0, r.y0),
            deckcraft_geom::Point::new(r.x1, r.y0),
            deckcraft_geom::Point::new(r.x1, r.y1),
            deckcraft_geom::Point::new(r.x0, r.y1),
        ];
        painter.add(egui::Shape::convex_polygon(
            pts.iter().map(|q| space.view.to_screen(to_slide * *q)).collect(),
            egui::Color32::from_rgba_unmultiplied(80, 120, 180, 38),
            egui::Stroke::NONE,
        ));
    }
    let eq_box = app.session.active().and_then(deckcraft_engine::cmd::equation::placed_equation);
    if let Some((eq, to_slide)) = eq_box {
        let p0 = space.view.to_screen(to_slide * deckcraft_geom::Point::new(eq.x, eq.top));
        let p1 = space.view.to_screen(to_slide * deckcraft_geom::Point::new(eq.x + f64::from(eq.math.width), eq.bottom));
        let er = egui::Rect::from_two_pos(p0, p1).expand2(egui::vec2(6.0, 2.0));
        let grip_w = 8.0;
        let opt_w = 14.0;
        let outer = egui::Rect::from_min_max(egui::pos2(er.min.x - grip_w, er.min.y), egui::pos2(er.max.x + opt_w, er.max.y));
        let frame = egui::Color32::from_rgb(160, 175, 200);
        let fill = egui::Color32::from_rgba_unmultiplied(180, 195, 220, 45);
        painter.rect_stroke(outer, 2.0, egui::Stroke::new(1.0, frame), egui::StrokeKind::Outside);
        let grip = egui::Rect::from_min_max(outer.min, egui::pos2(er.min.x, outer.max.y));
        painter.rect_filled(grip, 2.0, fill);
        let c = grip.center();
        for dy in [-3.0, 0.0, 3.0] {
            painter.circle_filled(egui::pos2(c.x, c.y + dy), 1.0, frame);
        }
        let _ = ui.interact(grip, ui.make_persistent_id("deckcraft_equation_grip_btn"), egui::Sense::click_and_drag());
        let opt = egui::Rect::from_min_max(egui::pos2(er.max.x, outer.min.y), outer.max);
        painter.rect_filled(opt, 2.0, fill);
        let oc = opt.center();
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(oc.x - 3.0, oc.y - 1.5), egui::pos2(oc.x + 3.0, oc.y - 1.5), egui::pos2(oc.x, oc.y + 2.0)],
            egui::Color32::from_rgb(90, 105, 130),
            egui::Stroke::NONE,
        ));
        let opt_resp = ui
            .interact(opt, ui.make_persistent_id("deckcraft_equation_options_btn"), egui::Sense::click_and_drag())
            .on_hover_text("Equation Options");
        egui::Popup::menu(&opt_resp).show(|ui| {
            super::context_menu::equation_items(app, ui);
        });
    }
}
