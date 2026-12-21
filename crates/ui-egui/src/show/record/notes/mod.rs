//! The notes/script pane of the Record view.
//!
//! The pane shows the current slide's speaker notes over a dark surface. The notes are editable
//! while the recording runs, so a script can be corrected between takes without leaving the
//! Record view; each slide keeps its own draft and an edit is saved with `slide.notes` when the
//! field loses focus, the slide changes or the pane closes. A-/A+ (and Ctrl+-/Ctrl++) change the
//! script's text size within [`NOTES_MIN`]..[`NOTES_MAX`], long scripts scroll inside the pane,
//! and the Teleprompter view adds an auto-scrolling read-only script over the slide while the
//! take is running.
//!
//! The section files own one feature each:
//! - [`display`] draws a read-only formatted script and its empty state;
//! - [`sizing`] owns the A-/A+ controls, the limits and the sample size;
//! - [`scroll`] wraps the script in the pane's scroll area and keeps its offset;
//! - [`edit`] owns the editable draft, focus and saving;
//! - [`teleprompter`] owns the auto-scrolling overlay and its speed.

mod display;
mod edit;
mod scroll;
mod sizing;
mod teleprompter;

use std::sync::Arc;

use deckcraft_model::Presentation;
use egui::{Color32, CornerRadius, Stroke, Ui, UiBuilder, vec2};

use super::views::ViewKind;
use super::{Layout as RecordLayout, RecordView, Show};
use crate::SlideApp;

pub(crate) use edit::State as EditState;
pub(crate) use sizing::{NOTES_DEFAULT, NOTES_MAX, NOTES_MIN, clamp_size};
pub(crate) use teleprompter::State as TeleprompterState;

/// How the Record pane draws notes. Kept here because upstream's editor pane no longer exposes
/// these view helpers; the Record shell draws its own dark-surface notes.
#[derive(Clone, Copy)]
pub(super) struct Look {
    pub size: f32,
    pub color: Option<Color32>,
}

/// The Record pane's notes draft: plain text and the formatted body it came from.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Draft {
    pub text: String,
    pub body: deckcraft_model::text::TextBody,
    pub edited: bool,
}

impl Draft {
    pub(super) fn new(body: &deckcraft_model::text::TextBody) -> Self {
        Draft { text: body.text(), body: body.clone(), edited: false }
    }
}

/// Build the read-only script layout from the notes' paragraphs and runs, keeping bold/italic,
/// underline/strike, bullets and paragraph indentation at the pane's chosen size and colour.
pub(super) fn script_job(body: &deckcraft_model::text::TextBody, look: &Look) -> egui::text::LayoutJob {
    use deckcraft_model::text::{Align as DocAlign, Bullet};
    let color = look.color.unwrap_or(egui::Color32::from_gray(224));
    let size = look.size;
    let mut job = egui::text::LayoutJob::default();
    // Next auto-number per outline level: (scheme, startAt, last number). A non-numbered
    // paragraph, a changed startAt or a new item at a higher level resets the counters.
    let mut auto: Vec<Option<(String, u32, u32)>> = vec![None; 9];
    for (i, para) in body.paragraphs.iter().enumerate() {
        if i > 0 {
            job.append("\n", 0.0, egui::TextFormat { font_id: crate::theme::font(size), color, ..Default::default() });
        }
        let indent = para.props.margin_left.unwrap_or(0.0) as f32 + f32::from(para.level) * 18.0 + para.props.indent.unwrap_or(0.0) as f32;
        let level = (para.level as usize).min(8);
        let empty = para.runs.iter().all(|run| run.content().is_empty());
        let mut prefix = String::new();
        match &para.props.bullet {
            Some(Bullet::AutoNum { scheme, start_at }) => {
                if !empty {
                    let n = match &auto[level] {
                        Some((s, start, last)) if s == scheme && *start == *start_at => last.saturating_add(1),
                        _ => *start_at,
                    };
                    auto[level] = Some((scheme.clone(), *start_at, n));
                    for slot in &mut auto[level + 1..] {
                        *slot = None;
                    }
                    prefix.push_str(&number_marker(scheme, n));
                }
            }
            Some(Bullet::Char { char }) => {
                if !empty {
                    for slot in &mut auto[level..] {
                        *slot = None;
                    }
                    prefix.push_str(char);
                }
            }
            _ => {
                if !empty {
                    for slot in &mut auto[level..] {
                        *slot = None;
                    }
                }
            }
        }
        if !prefix.is_empty() {
            prefix.push(' ');
        }
        job.halign = match para.props.align {
            Some(DocAlign::Center) => egui::Align::Center,
            Some(DocAlign::Right) => egui::Align::Max,
            _ => egui::Align::Min,
        };
        let mut first = true;
        if para.runs.is_empty() {
            let format = egui::TextFormat { font_id: crate::theme::font(size), color, ..Default::default() };
            job.append(&prefix, indent.max(0.0), format);
            first = false;
        }
        for run in &para.runs {
            let text = run.content();
            let bold = run.props.bold.unwrap_or(false);
            let italic = run.props.italic.unwrap_or(false);
            let underlined = run.props.underline.as_deref().is_some_and(|u| u != "none");
            let strike = run.props.strike.is_some_and(|s| s != deckcraft_model::text::Strike::None);
            let format = egui::TextFormat {
                font_id: if bold { crate::theme::bold(size) } else { crate::theme::font(size) },
                color,
                italics: italic,
                underline: if underlined { egui::Stroke::new(1.0, color) } else { egui::Stroke::NONE },
                strikethrough: if strike { egui::Stroke::new(1.0, color) } else { egui::Stroke::NONE },
                ..Default::default()
            };
            let lead = if first { indent.max(0.0) } else { 0.0 };
            let body_text = if first && !prefix.is_empty() { format!("{prefix}{text}") } else { text.to_string() };
            job.append(&body_text, lead, format);
            first = false;
        }
    }
    job
}

/// Auto-number marker for an OOXML numbering scheme: base style (arabic/roman/alpha), case
/// (`Uc`/`Lc`) and punctuation (`Period`, `ParenR`, `ParenBoth`, or plain).
fn number_marker(scheme: &str, n: u32) -> String {
    let core = if scheme.contains("roman") {
        roman(n)
    } else if scheme.contains("alpha") {
        alpha(n)
    } else {
        n.to_string()
    };
    let core = if scheme.contains("Uc") { core.to_uppercase() } else { core };
    if scheme.contains("ParenBoth") {
        format!("({core})")
    } else if scheme.contains("ParenR") {
        format!("{core})")
    } else if scheme.contains("Period") {
        format!("{core}.")
    } else {
        core
    }
}

/// Spreadsheet-style alphabetical numbering: 1=A, 26=Z, 27=AA, 52=AZ, 53=BA.
fn alpha(n: u32) -> String {
    let mut out = Vec::new();
    let mut n = n.max(1);
    while n > 0 {
        let rem = (n - 1) % 26;
        out.push(b'a' + rem as u8);
        n = (n - 1) / 26;
    }
    out.iter().rev().map(|b| char::from(*b)).collect()
}

fn roman(mut n: u32) -> String {
    if n > 3999 {
        return n.to_string();
    }
    let mut out = String::new();
    for (v, s) in [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ] {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    out
}

/// Draw read-only notes text at the pane's chosen size, keeping its runs and paragraphs.
pub(super) fn view(ui: &mut Ui, body: &deckcraft_model::text::TextBody, look: &Look) -> egui::Response {
    let mut job = script_job(body, look);
    job.wrap.max_width = ui.available_width();
    ui.add(egui::Label::new(job).wrap())
}

/// Draw the editable note field and record whether its text changed.
pub(super) fn editor(
    ui: &mut Ui,
    draft: &mut Draft,
    look: &Look,
    configure: impl for<'a> FnOnce(egui::TextEdit<'a>) -> egui::TextEdit<'a>,
) -> egui::text_edit::TextEditOutput {
    let before = draft.text.clone();
    let mut edit = configure(egui::TextEdit::multiline(&mut draft.text));
    // The editor shows the script at the pane's chosen size, like the read-only view does.
    edit = edit.font(egui::FontSelection::from(egui::FontId::proportional(look.size)));
    if let Some(color) = look.color {
        edit = edit.text_color(color);
    }
    let out = edit.show(ui);
    if draft.text != before {
        draft.edited = true;
    }
    out
}

/// Draw the notes pane. `show` supplies the current slide index; `doc` its notes.
pub(super) fn ui(app: &mut SlideApp, ui: &mut Ui, show: &mut Show, rec: &mut RecordView, doc: &Arc<Presentation>, layout: &RecordLayout) {
    let rect = layout.notes;
    let slide = show.state.slide;
    // The draft is bound to the show's presentation (the document the displayed slides belong
    // to), not whichever tab is active.
    let uid = show.doc_uid.or_else(|| app.session.active().map(|d| d.uid)).unwrap_or(0);
    // Follow the slide and the view: a draft belongs to the slide it was written on, and a
    // teleprompter take restarts at the top when the script changes. A new presentation can
    // reuse the old slide id, so the document counts too. Processed before the hidden-pane
    // return: the overlay still draws while the pane is hidden.
    let slide_id = doc.slides.get(slide).map(|s| s.id);
    let changed = rec.notes_edit.slide != slide_id || rec.notes_edit.doc != Some(uid);
    if rect.height() < 1.0 || rec.view == ViewKind::Slide {
        // Leaving the pane must not lose an edit, and a script written on this slide is kept
        // for the next time the pane opens.
        edit::flush(app, rec, doc, slide);
        if changed {
            rec.notes_edit.reset_in(uid, slide_id);
            rec.notes_scroll = 0.0;
            rec.teleprompter.rewind();
        }
        return;
    }
    if changed {
        edit::flush(app, rec, doc, slide);
        rec.notes_edit.reset_in(uid, slide_id);
        rec.notes_scroll = 0.0;
        rec.teleprompter.rewind();
    }

    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), Color32::from_rgb(26, 26, 30));
    painter.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, Color32::from_gray(58)), egui::StrokeKind::Inside);

    sizing::shortcuts(ui.ctx(), rec);
    let body_rect = sizing::header(ui, rec, rect);
    if body_rect.height() < 1.0 {
        return;
    }
    let mut body = ui.new_child(UiBuilder::new().max_rect(body_rect));
    body.visuals_mut().override_text_color = Some(Color32::from_gray(224));
    // With the teleprompter overlay off, the pane's script is the visible one: it follows the
    // take's offset instead of its own scroll position.
    let following = rec.view == ViewKind::Teleprompter && !rec.teleprompter.overlay;
    let start = if following { rec.teleprompter.offset } else { rec.notes_scroll };
    rec.notes_scroll = scroll::pane(&mut body, start, body_rect, |ui| {
        edit::ui(app, ui, rec, doc, slide);
    });
    if following {
        // The pane hands back the offset it could actually show; the take's offset follows it, so
        // neither runs past the rendered script.
        rec.teleprompter.offset = rec.notes_scroll;
    }
}

/// A read-only script over the slide while a Teleprompter take is running. Drawn after the pane
/// so it cannot be hidden by the pane's background.
pub(super) fn overlay(ui: &mut Ui, rec: &mut RecordView, doc: &Presentation, show: &Show, layout: &RecordLayout) {
    if rec.view != ViewKind::Teleprompter || !rec.teleprompter.overlay || rec.status != super::RecordStatus::Recording {
        // Nothing is drawn, so no part of the slide is chrome: a stale rectangle would keep
        // swallowing clicks there.
        rec.overlay = None;
        return;
    }
    let rect = teleprompter::overlay_rect(layout);
    if rect.height() < 1.0 {
        rec.overlay = None;
        return;
    }
    rec.overlay = Some(rect);
    let slide = doc.slides.get(show.state.slide);
    let body = slide.map_or_else(deckcraft_model::text::TextBody::default, |s| s.notes.clone());
    display::overlay(ui, rect, &body, &mut rec.teleprompter, rec.notes_px);
}

/// Advance the script's scroll for this frame. The shell calls it after the top bar, so a
/// Record or Pause click takes effect on the same frame.
pub(super) fn tick(ctx: &egui::Context, rec: &mut RecordView) {
    teleprompter::tick(ctx, rec);
}

/// Whether a notes editor owns the keyboard this frame. The shell skips show navigation while it
/// does, so Space and the arrows type into the script instead of advancing the show.
/// The editor's focus id, for the tests that check who owns the keyboard.
#[cfg(test)]
pub(super) fn editor_id_for_tests() -> egui::Id {
    edit::editor_id()
}

pub(super) fn has_focus(ctx: &egui::Context) -> bool {
    edit::has_focus(ctx)
}

/// Save an in-progress script edit before the Record view goes away.
pub(crate) fn flush(app: &mut SlideApp, rec: &mut RecordView, doc: &Arc<Presentation>, slide: usize) {
    edit::flush(app, rec, doc, slide);
}

/// The notes pane's inner margin, shared by the header and the body.
const INSET: f32 = 12.0;

/// The body rect under the header, inside the pane's padding.
fn body_rect(rect: egui::Rect, header_height: f32) -> egui::Rect {
    egui::Rect::from_min_max(egui::pos2(rect.min.x + INSET, rect.min.y + header_height + 2.0), egui::pos2(rect.max.x - INSET, rect.max.y - 8.0))
}

/// Size of the little resize handle widgets, used by the header layout.
const CONTROL: egui::Vec2 = vec2(22.0, 20.0);

#[cfg(test)]
mod tests;
