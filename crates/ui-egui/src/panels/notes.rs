//! Speaker notes use the shared rich-text editor. Each pass's text changes reach the document
//! immediately; the engine groups consecutive editor changes into a single undo step.

use craft::text::lists::ListMarker;
use craft::text::ui::notes::{NotesEditor, NotesEditorForm, NotesFlag, NotesFlagPolicy, NotesParagraph, NotesRun, NotesText};
use craft::theme::variant::Tone;
use craft::ui::contract::overlay::Anchor;
use craft::ui::contract::{Bind, BodyCx, Pad, Props as _, Scroll, Show as _, ShowContainer as _, Sizing, WordSetCx as _};
use craft::ui::display::Divider;
use craft::ui::layout_components::Stack;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::primitives::{ContentPainterCx, PaintShape, StrokeWidth};
use craft::ui::runtime::commands::CommandRef;
use craft::ui::runtime::env::Env;
use craft::ui::style::{Ink, SurfaceKind, UiTokens};
use deckcraft_model::text::{Bullet, Strike, TextBody};
use egui::{Color32, Ui};
use serde_json::json;

use crate::SlideApp;

craft::ui::words! {
    /// Speaker notes and their proofing menu.
    struct NotesWords {
        notes: plain = "Notes";
        spelling: plain = "Spelling";
        delete_repeated: plain = "Delete Repeated Word";
        no_suggestions: plain = "(no spelling suggestions)";
        ignore_all: plain = "Ignore All";
        add_to_dictionary: plain = "Add to Dictionary";
        suggestion: template "notes.suggestion" = "{word}";
    }
}

/// Converts document notes into the shared editor's rich text.
pub fn to_notes(body: &TextBody) -> NotesText {
    NotesText::new(
        body.paragraphs
            .iter()
            .map(|paragraph| {
                let marker = match paragraph.props.bullet.as_ref() {
                    Some(Bullet::Char { char }) => {
                        Some(ListMarker::Bullet(deckcraft_text::map_symbol_bullet(char, paragraph.props.bullet_font.as_deref())))
                    }
                    Some(Bullet::AutoNum { scheme, start_at }) => Some(ListMarker::from_autonum(scheme, *start_at)),
                    Some(Bullet::Picture { .. }) => Some(ListMarker::Bullet("•".into())),
                    Some(Bullet::None) | None => None,
                };
                let runs = paragraph
                    .runs
                    .iter()
                    .map(|run| {
                        #[expect(clippy::disallowed_methods, reason = "a document colour, not chrome: no theme token names it")]
                        let color = match &run.props.fill {
                            Some(deckcraft_model::Fill::Solid { color }) => {
                                // PLAN: plan error: to_notes has no document colour scheme for theme-relative run fills
                                let base = match &color.base {
                                    deckcraft_model::ColorBase::Rgb { rgb } => Some(*rgb),
                                    deckcraft_model::ColorBase::System { last, .. } => Some(*last),
                                    deckcraft_model::ColorBase::Preset { name } => deckcraft_color::preset(name),
                                    deckcraft_model::ColorBase::Scheme { .. } => None,
                                };
                                base.map(|c| {
                                    let c = deckcraft_color::apply(c, &color.mods);
                                    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
                                })
                            }
                            _ => None,
                        };
                        NotesRun::new(run.content())
                            .bold(run.props.bold == Some(true))
                            .italic(run.props.italic == Some(true))
                            .underline(run.props.underline.as_deref().is_some_and(|value| value != "none"))
                            .strikethrough(matches!(run.props.strike, Some(Strike::Single | Strike::Double)))
                            .color(color)
                    })
                    .collect();
                NotesParagraph::new(runs).list(paragraph.level, marker).margins(paragraph.props.margin_left, paragraph.props.indent)
            })
            .collect(),
    )
}

/// Applies text edits while preserving untouched document runs and paragraph properties.
pub fn apply(body: &TextBody, notes: &NotesText) -> TextBody {
    let mut body = body.clone();
    deckcraft_model::edit::replace_text(&mut body, &notes.plain());
    body
}

fn notes_lang(s: &deckcraft_model::Slide) -> Option<String> {
    s.notes.paragraphs.iter().flat_map(|p| &p.runs).find_map(|r| r.props.lang.clone())
}

/// Shows the editable notes in the pane host's body context.
pub(crate) fn pane_body(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>) {
    let words = cx.words::<NotesWords>();
    let Some(st) = app.session.active() else { return };
    if st.selection.target != deckcraft_engine::Target::Slides {
        return;
    }
    let index = st.selection.slide;
    let Some(slide) = st.current_slide() else { return };
    let body = slide.notes.clone();
    let lang = notes_lang(slide).unwrap_or_else(|| "en-US".into());
    let mut notes = to_notes(&body);
    let plain = notes.plain();
    // PLAN: plan error: BodyCx exposes no enclosing container Inner::settle hook for pane mutations and request drains
    // All candidates keep their original indices; the editor hides the live caret's flag in paint.
    // PLAN: assumed Squiggles::notes(&str, &str, Option<usize>) -> Vec<(usize, usize)> (canvas-w12)
    let flags: Vec<_> = app.squiggles.notes(&plain, &lang, None).into_iter().map(|(a, b)| NotesFlag::new(a..b, Tone::Bad)).collect();
    // The pane does not scroll its body (`collection_body` in `panels.rs`): the field fills the pane and its text scrolls
    // inside the field's own box, under an overlay bar, so the scroll bar stays in the field instead of the field
    // growing past the pane. The editor fills the box and lines up with its edge; the box's edge is drawn again over
    // the text, since the editor's own edge scrolls away with it when the notes run past the box.
    let mut shown = None;
    Stack::new().id_salt("notes-pane").pad(Pad::Regular).fill().show(ui, |ui, _| {
        let field = ui.available_rect_before_wrap();
        Stack::new().id_salt("notes-scroll").surface(SurfaceKind::Well).scroll(Scroll::vertical().overlay().at_rest()).fill().show(ui, |ui, _| {
            shown = Some(
                NotesEditor::new(words.notes.clone(), &mut notes)
                    .form(NotesEditorForm::Pane)
                    .flags(&flags)
                    .flag_policy(NotesFlagPolicy::OutsideCaret)
                    .sizing(Sizing::Fill)
                    .show(ui),
            );
        });
        let focused = shown.as_ref().is_some_and(|out| out.response.has_focus());
        let env = Env::of(ui);
        let corner = UiTokens::corner(env.tokens.shape.radius.control);
        ContentPainterCx::new(ui.painter_at(field), &env, Ink::OnPanel).with_draw(|draw| {
            let edge = draw.role(|color| if focused { color.line.focus } else { color.line.control_edge });
            draw.stroke(&PaintShape::Rect(field, corner), StrokeWidth::Thin, edge);
        });
    });
    let Some(out) = shown else { return };
    if out.changed {
        let _ = app.run("slide.notes", json!({"body": apply(&body, &notes), "index": index, "coalesce": true}));
    }

    let requested = if app.pane_menu.as_ref().is_some_and(|(part, _)| part == "notes-word") {
        app.pane_menu.take().and_then(|(_, at)| usize::try_from(at).ok())
    } else {
        None
    };
    let hit = out.context.and_then(|context| context.flag).or(requested);
    if out.context.is_some() || requested.is_some() {
        app.squiggles.notes_menu = hit.and_then(|i| flags.get(i)).and_then(|flag| word_at(&plain, &lang, flag.range.start));
    }
    let Some(word) = app.squiggles.notes_menu.clone() else { return };
    let crate::squiggles::Tag::Notes { start } = word.tag else { return };
    let mut menu = Menu::context(words.spelling.clone(), &out.response).open(Bind::given(true));
    if let Some(context) = out.context {
        menu = menu.anchor(Anchor::Point(context.at));
    } else if requested.is_some() {
        menu = menu.anchor(Anchor::Point(out.response.rect.left_bottom()));
    }
    let mut correction = None;
    let shown = menu.show(ui, |ui, _| {
        if let Some(from) = word.delete_from {
            if MenuItem::new(tl!("Delete Repeated Word")).show(ui).ran {
                correction = Some((start + from, "".to_owned()));
            }
        } else if word.suggestions.is_empty() {
            MenuItem::heading(tl!("(no spelling suggestions)")).show(ui);
        } else {
            for suggestion in &word.suggestions {
                if MenuItem::new(words.suggestion.fill(&[("word", suggestion)])).show(ui).ran {
                    correction = Some((start + word.start, suggestion.clone()));
                }
            }
        }
        Divider::horizontal().show(ui);
        if MenuItem::new(tl!("Ignore All")).show(ui).ran {
            app.squiggles.ignore(&word.word);
        }
        if word.delete_from.is_none() {
            MenuItem::command(CommandRef::with_params("review.addToDictionary", json!({"word": word.word}))).label(tl!("Add to Dictionary")).show(ui);
        }
    });
    if let Some((from, replacement)) = correction {
        let mut plain = notes.plain();
        let end = start + word.start + word.word.chars().count();
        let byte = |at| plain.char_indices().nth(at).map_or(plain.len(), |(b, _)| b);
        let span = byte(from)..byte(end);
        plain.replace_range(span, &replacement);
        let mut changed = apply(&body, &notes);
        deckcraft_model::edit::replace_text(&mut changed, &plain);
        let _ = app.run("slide.notes", json!({"body": changed, "index": index}));
        app.squiggles.notes_menu = None;
    }
    if shown.output.closed.is_some() {
        app.squiggles.notes_menu = None;
    }
}

fn word_at(plain: &str, lang: &str, at: usize) -> Option<crate::squiggles::MenuWord> {
    let mut start = 0;
    for line in plain.split('\n') {
        let end = start + line.chars().count();
        if at < end {
            return crate::squiggles::menu_word(&deckcraft_model::Paragraph::new(line), lang, crate::squiggles::Tag::Notes { start }, at - start);
        }
        start = end + 1;
    }
    None
}
