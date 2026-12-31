use std::ops::Range;

use craft::behavior::{MotionMode, PointerButton, kurbo::Point};
use craft::text::ui::editor::{
    CaretAffinity, CaretLine, CaretStop, ClickRuns, EditKind, EditorComposition, EditorEnd, HostLine, HostRun, TabKeys, TextEditor, TextEditorHost,
    TextEditorOutput, TextReplacement, TextSelection,
};
use craft::ui::canvas::CanvasSpace;
use craft::ui::contract::{Bind, Props as _, Show as _};
use craft::ui::runtime::{
    env::with_env,
    focus::{self, FocusRequest},
    pointer,
};
use deckcraft_engine::{Session, TextReplaceKind, TextSel, cmd::text, tools::shape_in_front};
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
    press: Option<(Point, f64)>,
    foreground_press: bool,
    error: Option<String>,
}

impl<'a> EngineTextHost<'a> {
    fn new(session: &'a mut Session, target: TextSel) -> Self {
        let mut host = Self { session, target, offsets: TextOffsets::new(None), frame: None, press: None, foreground_press: false, error: None };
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
        if let Some((origin, tol)) = self.press.take()
            && at == origin
            && shape_in_front(state, self.target.shape, at, tol)
        {
            self.foreground_press = true;
            return (self.offsets.offset(self.target.caret), 0);
        }
        let Some(pos) = text::text_pos_at(state, &self.target, at) else {
            return (self.offsets.offset(self.target.caret), 0);
        };
        let line = self.frame.as_ref().and_then(|(layout, transform)| {
            let (_, affinity) = layout.hit_affinity(transform.inverse() * at);
            layout.line_index(Pos { para: pos.0, ch: pos.1 }, affinity)
        });
        (self.offsets.offset(pos), line.unwrap_or(0))
    }

    fn caret(&mut self, offset: usize, affinity: CaretAffinity) -> Option<CaretLine> {
        let mut target = self.target.clone();
        self.offsets.apply(TextSelection::caret_at(offset).with_affinity(affinity), &mut target);
        let (top, bottom) = text::caret_line(self.session.active()?, &target)?;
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
pub(super) fn show_editor(app: &mut crate::SlideApp, ui: &mut Ui, space: &CanvasSpace, foreground_press: &mut bool) -> Option<TextEditorOutput> {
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
    host.press = pointer::press_state(ui.ctx())
        .press
        .filter(|press| press.button == PointerButton::Primary)
        .map(|press| (space.view.to_doc(press.origin), 4.0 / space.view.zoom));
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
    // The text surface took this press before the canvas tool could see it. Let the engine pick
    // the foreground shape and leave the text editor's provisional selection unapplied.
    if host.foreground_press {
        *foreground_press = true;
        if let Err(error) = app.session.finish_text_edit_session(false) {
            app.set_status(error.to_string());
        }
        return None;
    }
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
        let a = deckcraft_engine::cmd::parent_transform(st, id) * x.affine();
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod grouped_tests {
    use super::*;
    use deckcraft_geom::Xfrm;
    use deckcraft_model::{Shape, ShapeId, ShapeKind};
    use serde_json::json;
    use std::sync::Arc;

    fn grouped_editor(nested: bool) -> (Session, ShapeId) {
        let mut session = Session::with_new();
        let id = ShapeId(
            session.execute("shape.insert", &json!({"preset":"rect", "rect":[0,0,140,80], "text":"Editable text"})).unwrap()["id"].as_u64().unwrap()
                as u32,
        );
        let state = session.doc_mut().unwrap();
        let doc = Arc::make_mut(&mut state.doc);
        let group_id = ShapeId(doc.alloc_id().unwrap());
        let outer_id = ShapeId(doc.alloc_id().unwrap());
        let slide = Arc::make_mut(&mut doc.slides[state.selection.slide]);
        let member = slide.shapes.remove(slide.shapes.iter().position(|s| s.id == id).unwrap());
        let group = Shape {
            id: group_id,
            xfrm: Some(Xfrm { rot: 27.0, flip_h: true, ..Xfrm::new(300.0, 100.0, 280.0, 40.0) }),
            kind: ShapeKind::Group { children: vec![member], child: Xfrm::new(0.0, 0.0, 140.0, 80.0) },
            ..Default::default()
        };
        slide.shapes.push(if nested {
            Shape {
                id: outer_id,
                xfrm: Some(Xfrm { rot: -12.0, ..Xfrm::new(100.0, 60.0, 450.0, 200.0) }),
                kind: ShapeKind::Group { children: vec![group], child: Xfrm::new(250.0, 80.0, 350.0, 170.0) },
                ..Default::default()
            }
        } else {
            group
        });
        session.execute("text.edit", &json!({"id":id.0,"at":[0,3]})).unwrap();
        (session, id)
    }

    #[test]
    fn grouped_host_geometry_follows_rendered_text() {
        for nested in [false, true] {
            let (mut session, id) = grouped_editor(nested);
            let state = session.active().unwrap();
            let placed = deckcraft_render::place_slide(&state.doc, state.selection.slide);
            let drawn = placed.texts.iter().find(|t| t.body.text() == "Editable text").unwrap();
            let target = state.selection.text.clone().unwrap();
            let mut host = EngineTextHost::new(&mut session, target);
            let (x, top, bottom) = drawn.layout.caret_drawn(Pos { para: 0, ch: 3 }, Affinity::Downstream).unwrap();
            let point = drawn.transform * deckcraft_geom::Point::new(x + 0.001, (top + bottom) / 2.0);
            assert_eq!(host.hit(document_point(point)).0, 3);
            let actual = host.selection_quads(1..5);
            let expected: Vec<_> = drawn
                .layout
                .selection_rects(Pos { para: 0, ch: 1 }, Pos { para: 0, ch: 5 })
                .into_iter()
                .map(|r| quad(r).map(|p| document_point(drawn.transform * p)))
                .collect();
            assert!(!actual.is_empty());
            assert_eq!(actual, expected);
            let actual = host.underline_segments(1..5);
            let expected: Vec<_> = drawn
                .layout
                .composition_underlines(Pos { para: 0, ch: 1 }, Pos { para: 0, ch: 5 })
                .into_iter()
                .map(|(a, b, y)| {
                    [
                        document_point(drawn.transform * deckcraft_geom::Point::new(a, y)),
                        document_point(drawn.transform * deckcraft_geom::Point::new(b, y)),
                    ]
                })
                .collect();
            assert_eq!(actual, expected);
            assert_eq!(host.target.shape, id);
        }
    }

    #[test]
    fn grouped_host_invalid_hit_keeps_caret() {
        let (mut session, _) = grouped_editor(true);
        let target = session.active().unwrap().selection.text.clone().unwrap();
        let mut host = EngineTextHost::new(&mut session, target);
        assert_eq!(host.hit(Point::new(f64::INFINITY, 0.0)).0, 3);
        let state = host.session.doc_mut().unwrap();
        let doc = Arc::make_mut(&mut state.doc);
        let slide = Arc::make_mut(&mut doc.slides[state.selection.slide]);
        slide.shapes.last_mut().unwrap().xfrm.as_mut().unwrap().w = 0.0;
        host.refresh();
        assert_eq!(host.hit(Point::new(300.0, 100.0)).0, 3);
    }

    #[test]
    fn grouped_canvas_caret_click_respects_foreground_ink() {
        use deckcraft_geom::Vec2;
        for (covered, drag, cancel, release_before_escape) in [
            (false, false, false, false),
            (true, false, false, false),
            (true, true, false, false),
            (true, true, true, false),
            (true, true, false, true),
        ] {
            let (mut session, id) = grouped_editor(true);
            let state = session.active().unwrap();
            let group = state.shapes().last().unwrap();
            let group_id = group.id;
            let placed = deckcraft_render::place_slide(&state.doc, state.selection.slide);
            let drawn = placed.texts.iter().find(|text| text.body.text() == "Editable text").unwrap();
            let (x, top, bottom) = drawn.layout.caret_drawn(Pos { para: 0, ch: 8 }, Affinity::Downstream).unwrap();
            let point = drawn.transform * Point::new(x, (top + bottom) / 2.0);
            let parent = deckcraft_engine::cmd::parent_transform(state, id);
            let offsets: &[(f64, f64)] = if covered { &[(-40.0, 0.0), (40.0, 0.0)] } else { &[(-40.0, -20.0), (-40.0, 20.0), (40.0, 20.0)] };
            let points = offsets.iter().map(|&(x, y)| parent.inverse() * (point + Vec2::new(x, y))).map(|p| (p.x, p.y, 0.5)).collect();
            session
                .edit(|doc, sel| {
                    let ink = Shape {
                        id: ShapeId(doc.alloc_id().unwrap()),
                        kind: ShapeKind::Ink {
                            strokes: vec![deckcraft_model::InkStroke {
                                points,
                                width: 2.0,
                                color: deckcraft_color::Rgba::rgb(0, 0, 0),
                                highlighter: false,
                            }],
                        },
                        ..Default::default()
                    };
                    deckcraft_model::sibling_list_mut(deckcraft_engine::shapes_mut(doc, sel).unwrap(), id).unwrap().push(ink);
                    Ok(())
                })
                .unwrap();
            let original_group = session.active().unwrap().shape(group_id).unwrap().xfrm.unwrap();
            let builder = egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0);
            let mut h = crate::test_harness::harness_with(session, crate::Services::default(), builder, |platform| {
                // These presses come from the harness. The system mouse must not release them mid-gesture.
                platform.install.window_system = Arc::new(craft::window::system::NoWindows);
            });
            h.run_steps(3);
            let pos = h.state().canvas_view.to_screen(point);
            h.event(egui::Event::PointerMoved(pos));
            h.step();
            h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
            h.step();
            let end = if drag { pos + egui::vec2(30.0, 25.0) } else { pos };
            if drag {
                h.event(egui::Event::PointerMoved(end));
                h.step();
                assert_ne!(h.state().session.active().unwrap().shape(group_id).unwrap().xfrm.unwrap(), original_group);
            }
            let escape =
                egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
            let release =
                egui::Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE };
            if release_before_escape {
                h.input_mut().events.extend([release, escape]);
            } else {
                if cancel {
                    h.event(escape);
                    h.step();
                }
                h.event(release);
            }
            h.run_steps(2);
            let state = h.state().session.active().unwrap();
            let selection = &state.selection;
            if covered {
                assert!(selection.text.is_none(), "the foreground stroke should take the click");
                if !cancel && !release_before_escape {
                    assert_eq!(selection.shapes, [group_id], "foreground group after drag={drag}");
                }
                let actual = state.shape(group_id).unwrap().xfrm.unwrap();
                assert_eq!(actual != original_group, drag && !cancel, "drag={drag}, cancel={cancel}: {original_group:?} -> {actual:?}");
                assert!(!h.state().session.tool.dragging());
            } else {
                assert_eq!(selection.text.as_ref().map(|t| (t.shape, t.caret)), Some((id, (0, 8))));
            }
        }
    }

    #[test]
    fn grouped_selection_box_uses_parent_transform() {
        for nested in [false, true] {
            let (session, id) = grouped_editor(nested);
            let state = session.active().unwrap();
            let shape = state.shape(id).unwrap();
            let x = shape.xfrm.unwrap();
            let transform = deckcraft_engine::cmd::shape_to_slide(state, shape);
            let (selected, _) = super::super::handles::selection_box(state, shape).unwrap();
            let expected = quad(deckcraft_geom::Rect::new(0.0, 0.0, x.w, x.h)).map(|p| document_point(transform * p));
            assert_eq!(selected.quad, expected);
        }
    }

    #[test]
    fn grouped_selection_ime_rectangle_follows_selected_shape() {
        for nested in [false, true] {
            let (mut session, id) = grouped_editor(nested);
            session.execute("text.exit", &json!({})).unwrap();
            session.execute("edit.select", &json!({"ids":[id.0]})).unwrap();
            let mut harness = crate::test_harness::harness(session, crate::Services::default());
            harness.run_steps(3);
            let app = harness.state();
            let state = app.session.active().unwrap();
            let shape = state.shape(id).unwrap();
            let x = shape.xfrm.unwrap();
            let transform = deckcraft_engine::cmd::shape_to_slide(state, shape);
            let slide = app.slide_rect().unwrap();
            let expected = screen_bounds(quad(deckcraft_geom::Rect::new(0.0, 0.0, x.w, x.h)).map(|p| {
                let p = transform * p;
                slide.min + egui::vec2(p.x as f32, p.y as f32) * app.canvas_scale()
            }));
            let actual = harness.output().platform_output.ime.as_ref().unwrap().cursor_rect;
            assert!((actual.min - expected.min).length() < 0.01 && (actual.max - expected.max).length() < 0.01);
        }
    }
}
