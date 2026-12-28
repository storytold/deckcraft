//! Brief notices over the window's bottom edge: shown once, gone a few seconds after the pointer and keyboard focus leave it, or when
//! closed. Used to say a presentation's fonts aren't installed when it is first opened.

use craft::ui::buttons::IconButton;
use craft::ui::contract::{Props as _, Show as _};
use craft::ui::runtime::commands::{ClipItem, ClipboardHandle};
use egui::{Align2, CornerRadius, Margin, Stroke, vec2};

use crate::SlideApp;
use crate::icons::Icon;
use crate::theme::{self, Tokens};

/// How long a toast stays once the pointer and keyboard focus are off it, in milliseconds.
const SHOW_MS: f64 = 8000.0;

pub struct Toast {
    pub doc_uid: u64,
    pub text: crate::i18n::Message,
    pub at: f64,
    pub(crate) focus_copy: bool,
}

/// The notice for fonts a presentation uses that aren't installed, or `None` when all are.
pub fn missing_fonts_message(fonts: &[String]) -> Option<crate::i18n::Message> {
    use crate::i18n::Message;
    match fonts {
        [] => None,
        [font] => {
            Some(Message::Fmt("{font} isn't installed on this computer. Text that uses it is shown in a similar font.", vec![("font", font.clone())]))
        }
        list => {
            let (last, rest) = list.split_last()?;
            Some(Message::Fmt(
                "{fonts} and {last} aren't installed on this computer. Text that uses them is shown in a similar font.",
                vec![("fonts", rest.join(", ")), ("last", last.clone())],
            ))
        }
    }
}

/// Notify about the active presentation's missing fonts, once per opened document.
pub fn note_missing_fonts(app: &mut SlideApp) {
    let Some(d) = app.session.active() else { return };
    if !app.fonts_noted.insert(d.uid) {
        return;
    }
    if let Some(text) = missing_fonts_message(&d.missing_fonts) {
        app.font_warning = Some(Toast { doc_uid: d.uid, text, at: craft::platform::clock::monotonic_ms(), focus_copy: false });
    }
}

/// Reopen the active presentation's complete warning, independently of its automatic toast.
pub fn reopen_missing_fonts(app: &mut SlideApp) -> Result<(), String> {
    let doc = app.session.active().ok_or("No presentation is open.")?;
    let text = missing_fonts_message(&deckcraft_engine::fonts::missing_fonts(&doc.doc));
    if let Some(text) = text {
        app.font_warning = Some(Toast { doc_uid: doc.uid, text, at: craft::platform::clock::monotonic_ms(), focus_copy: true });
    } else {
        app.font_warning = None;
        app.set_status("No missing fonts in this presentation.");
    }
    Ok(())
}

/// Render and dismiss the active transient toast without disturbing the document.
pub fn show(app: &mut SlideApp, ctx: &egui::Context) {
    // This viewport overlay contributes no size to the shell. Measuring the shell must not
    // create its independent Area or claim its controls before the actual display pass.
    if craft::ui::runtime::measure::active(ctx) {
        return;
    }
    let Some(toast) = app.font_warning.as_mut() else { return };
    if app.session.active().map(|doc| doc.uid) != Some(toast.doc_uid) || craft::platform::clock::monotonic_ms() - toast.at > SHOW_MS {
        app.font_warning = None;
        return;
    }
    let t = Tokens::get(ctx);
    let focus_copy = std::mem::take(&mut toast.focus_copy);
    let text = toast.text.shown();
    let mut copy_error = None;
    let mut close = false;
    let mut keep = false;
    let viewport = ctx.content_rect();
    // Include the frame margins/stroke and leave room above the bottom-edge anchor.
    let width = (viewport.width() - 46.0).clamp(0.0, 520.0);
    let message_height = (viewport.height() - 110.0).clamp(0.0, 280.0);
    let area =
        egui::Area::new(egui::Id::unique("toast")).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -44.0)).order(egui::Order::Foreground).show(ctx, |ui| {
            egui::Frame::NONE
                .fill(t.card)
                .stroke(Stroke::new(1.0, t.card_border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(14, 10))
                .shadow(egui::epaint::Shadow { offset: [0, 2], blur: 8, spread: 0, color: t.shadow })
                .show(ui, |ui| {
                    ui.set_width(width);
                    egui::ScrollArea::vertical().max_height(message_height).min_scrolled_height(0.0).auto_shrink([false, true]).show(ui, |ui| {
                        let message = ui.add(egui::Label::new(egui::RichText::new(&text).font(theme::font(13.0)).color(t.text)).wrap());
                        ui.ctx().accesskit_node_builder(message.id, |node| {
                            node.set_role(egui::accesskit::Role::Status);
                            node.set_live(egui::accesskit::Live::Polite);
                            node.set_live_atomic();
                            node.set_label(&text);
                        });
                    });
                    // Controls get their own row, outside the scroll area: the label cannot
                    // consume their width or scroll them out of view on a small viewport.
                    ui.horizontal(|ui| {
                        // Copy button
                        let copy = IconButton::new(Icon::Copy.id())
                            .label(crate::i18n::t_flat("Copy"))
                            .tooltip(crate::i18n::t_flat("Copy warning to clipboard"))
                            .show(ui);
                        let copy_resp = &copy.response;
                        let copy_r = copy_resp.rect;
                        if focus_copy {
                            copy_resp.request_focus();
                        }
                        if copy_resp.has_focus() {
                            keep = true;
                            ui.painter().rect_stroke(copy_r, CornerRadius::same(4), Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
                        }
                        if copy.clicked()
                            && let Err(error) = ClipboardHandle::of(ui.ctx()).offer(&[ClipItem::Text(text.as_str().into())])
                        {
                            copy_error = Some(error.to_string());
                        }
                        ui.add_space(4.0);
                        // Close button
                        let close_button = IconButton::new(Icon::Close.id()).label(crate::i18n::t_flat("Close")).show(ui);
                        let resp = &close_button.response;
                        let r = resp.rect;
                        if resp.has_focus() {
                            keep = true;
                            ui.painter().rect_stroke(r, CornerRadius::same(4), Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
                        }
                        if close_button.clicked() {
                            close = true;
                        }
                    });
                });
        });
    keep |= area.response.contains_pointer();
    if close {
        app.font_warning = None;
    } else {
        if keep && let Some(t) = app.font_warning.as_mut() {
            t.at = craft::platform::clock::monotonic_ms();
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
    if let Some(error) = copy_error {
        app.set_status(error);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcraft_engine::Session;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT as _, Queryable};

    fn harness(size: egui::Vec2, text: crate::i18n::Message) -> Harness<'static, crate::test_harness::Framed> {
        let mut h =
            crate::test_harness::harness_framed(Session::with_new(), crate::Services::default(), Harness::builder().with_size(size), |app, ui| {
                show(app, ui.ctx())
            });
        let doc_uid = h.state().session.active().unwrap().uid;
        h.state_mut().font_warning = Some(Toast { doc_uid, text, at: craft::platform::clock::monotonic_ms(), focus_copy: false });
        h.run_steps(3);
        h
    }

    #[test]
    fn long_warnings_keep_the_message_and_controls_in_the_viewport() {
        let fonts: Vec<String> = (0..1000).map(|i| format!("MissingFont{i}")).collect();
        let message = missing_fonts_message(&fonts).unwrap();
        let text = message.shown();
        for size in [vec2(240.0, 200.0), vec2(800.0, 600.0)] {
            let mut h = harness(size, message.clone());
            let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            for name in ["Copy", "Close"] {
                assert!(viewport.contains_rect(h.get_by_role_and_label(egui::Role::Button, name).rect()), "{name} must remain visible");
            }
            let accessible = h.get_by_role_and_label(egui::Role::Status, &text);
            assert_eq!(accessible.accesskit_node().live(), egui::accesskit::Live::Polite);
            for font in &fonts {
                assert!(accessible.accesskit_node().label().unwrap().contains(font), "the accessible warning must retain {font}");
            }
            let warning = h
                .output()
                .shapes
                .iter()
                .find(|shape| matches!(&shape.shape, egui::epaint::Shape::Text(t) if t.galley.text().contains("MissingFont0")))
                .expect("the warning must be painted");
            assert!(warning.clip_rect.height() <= 280.0);
            assert!(viewport.contains_rect(warning.clip_rect));
            h.get_by_role_and_label(egui::Role::Button, "Copy").click();
            h.run_steps(1);
            assert_eq!(ClipboardHandle::of(&h.ctx).read_text().unwrap().as_deref(), Some(text.as_str()));
        }
    }

    #[test]
    fn copy_shows_keyboard_focus_and_copies_the_complete_warning() {
        let message = missing_fonts_message(&["Alpha".into(), "Beta".into(), "Gamma".into()]).unwrap();
        let text = message.shown();
        let mut h = harness(vec2(320.0, 240.0), message);
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        let copy = h.get_by_role_and_label(egui::Role::Button, "Copy").rect();
        let accent = Tokens::get(&h.ctx).accent;
        assert!(h.get_by_role_and_label(egui::Role::Button, "Copy").is_focused(), "Tab must focus Copy");
        assert!(
            h.output().shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::epaint::Shape::Rect(r) if r.rect == copy && r.stroke.color == accent && r.stroke.width >= 1.0)
            }),
            "Copy must paint its keyboard focus"
        );
        h.key_down(egui::Key::Enter);
        h.run_steps(1);
        assert_eq!(ClipboardHandle::of(&h.ctx).read_text().unwrap().as_deref(), Some(text.as_str()));
        h.key_up(egui::Key::Enter);
        h.get_by_role_and_label(egui::Role::Button, "Close").click();
        h.run_steps(1);
        assert!(h.state().font_warning.is_none());
    }

    #[test]
    fn document_changes_clear_warnings_even_while_copy_has_focus() {
        #[derive(Clone, Copy, Debug)]
        enum Destination {
            New,
            AlreadyNoted,
            Closed,
        }
        for reopen in [false, true] {
            for destination in [Destination::New, Destination::AlreadyNoted, Destination::Closed] {
                let mut h = harness(vec2(400.0, 300.0), crate::i18n::Message::Fmt("", vec![]));
                h.state_mut().font_warning = None;
                note_missing_fonts(h.state_mut());
                h.state_mut().session.execute("file.new", &serde_json::json!({})).unwrap();
                let fonts = vec!["PreviousDocumentFont".into()];
                set_document_fonts(&mut h.state_mut().session, &fonts);
                h.state_mut().session.active_mut().unwrap().missing_fonts = fonts;
                note_missing_fonts(h.state_mut());
                if reopen {
                    reopen_missing_fonts(h.state_mut()).unwrap();
                } else {
                    h.key_press(egui::Key::Tab);
                }
                h.run_steps(2);
                assert!(h.get_by_role_and_label(egui::Role::Button, "Copy").is_focused());
                match destination {
                    Destination::New => {
                        h.state_mut().session.execute("file.new", &serde_json::json!({})).unwrap();
                    }
                    Destination::AlreadyNoted => h.state_mut().session.set_active(0),
                    Destination::Closed => {
                        h.state_mut().session.close_document(1);
                        h.state_mut().session.close_document(0);
                    }
                }
                note_missing_fonts(h.state_mut());
                h.run_steps(2);
                assert!(h.state().font_warning.is_none(), "{destination:?}: a different document must clear the previous warning");
                assert!(h.query_by_role_and_label(egui::Role::Button, "Copy").is_none());
                if !matches!(destination, Destination::Closed) {
                    h.state_mut().session.set_active(1);
                    note_missing_fonts(h.state_mut());
                    h.run_steps(2);
                    assert!(h.state().font_warning.is_none(), "returning to a document must not repeat its automatic warning");
                }
            }
        }
    }

    #[test]
    fn expired_warning_can_be_reopened_and_copied_for_the_active_document() {
        let fonts: Vec<String> = (0..40).map(|i| format!("UnavailableFont{i}")).collect();
        let mut h = harness(vec2(400.0, 300.0), crate::i18n::Message::Fmt("", vec![]));
        set_document_fonts(&mut h.state_mut().session, &fonts);
        h.state_mut().session.active_mut().unwrap().missing_fonts = fonts.clone();
        h.state_mut().font_warning = None;
        note_missing_fonts(h.state_mut());
        h.state_mut().font_warning.as_mut().unwrap().at = craft::platform::clock::monotonic_ms() - SHOW_MS - 1.0;
        h.run_steps(2);
        assert!(h.state().font_warning.is_none(), "the automatic warning must have expired");
        note_missing_fonts(h.state_mut());
        assert!(h.state().font_warning.is_none(), "automatic warnings remain once per document");
        h.state_mut().run("app.missingFonts", serde_json::json!({})).unwrap();
        h.run_steps(2);
        assert!(h.get_by_role_and_label(egui::Role::Button, "Copy").is_focused());
        h.key_down(egui::Key::Enter);
        h.run_steps(1);
        let copied = ClipboardHandle::of(&h.ctx).read_text().unwrap().expect("the reopened warning must be copyable from the keyboard");
        for font in &fonts {
            assert!(copied.contains(font), "the copied warning must retain {font}");
        }
        h.key_up(egui::Key::Enter);
        h.get_by_role_and_label(egui::Role::Button, "Close").click();
        h.run_steps(1);
        set_document_fonts(&mut h.state_mut().session, &["OtherDocumentFont".into()]);
        h.state_mut().run("app.missingFonts", serde_json::json!({})).unwrap();
        assert!(!h.state().font_warning.as_ref().unwrap().text.english().contains("UnavailableFont"));
        assert!(h.state().font_warning.as_ref().unwrap().text.english().contains("OtherDocumentFont"));
        set_document_fonts(&mut h.state_mut().session, &[]);
        h.state_mut().run("app.missingFonts", serde_json::json!({})).unwrap();
        assert!(h.state().font_warning.is_none(), "a document without missing fonts must not retain another warning");
    }

    #[test]
    fn file_menu_reopens_the_warning_with_keyboard_copy_focus() {
        let fonts: Vec<String> = (0..20).map(|i| format!("MenuMissingFont{i}")).collect();
        let mut session = Session::with_new();
        set_document_fonts(&mut session, &fonts);
        let mut h = crate::test_harness::harness_with(session, crate::Services::default(), Harness::builder().with_size(vec2(1000.0, 720.0)), |_| {});
        h.run_steps(3);
        h.state_mut().font_warning = None;
        h.key_press_modifiers(egui::Modifiers::ALT, egui::Key::F);
        h.run_steps(2);
        for _ in 0..64 {
            if h.get_by_role_and_label(egui::Role::Button, "Missing Fonts").is_focused() {
                break;
            }
            h.key_press(egui::Key::ArrowDown);
            h.run_steps(1);
        }
        assert!(h.get_by_role_and_label(egui::Role::Button, "Missing Fonts").is_focused());
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert!(h.state().font_warning.is_some());
        assert!(h.get_by_role_and_label(egui::Role::Button, "Copy").is_focused());
        h.key_down(egui::Key::Enter);
        h.run_steps(1);
        let copied = ClipboardHandle::of(&h.ctx).read_text().unwrap().expect("the File-menu warning must copy using Enter");
        for font in &fonts {
            assert!(copied.contains(font));
        }
        h.key_up(egui::Key::Enter);
        h.key_press(egui::Key::Tab);
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(1);
        assert!(h.state().font_warning.is_none());
        assert_eq!(h.state().session.documents().len(), 1, "closing the warning must not close the document");
    }

    #[test]
    fn copy_uses_the_browser_fallback_without_a_host_clipboard() {
        let fonts: Vec<String> = (0..40).map(|i| format!("BrowserMissingFont{i}")).collect();
        let mut session = Session::with_new();
        set_document_fonts(&mut session, &fonts);
        let mut h = crate::test_harness::harness_with(session, crate::Services::default(), Harness::builder(), |platform| {
            platform.install = craft::ui::runtime::InstallSpec::new(Default::default(), std::sync::Arc::new(craft::window::system::SystemWindows))
                .app_id("deckcraft");
        });
        h.run_steps(2);
        h.state_mut().run("app.missingFonts", serde_json::json!({})).unwrap();
        h.run_steps(2);
        h.query_all_by_role(egui::Role::Button)
            .find(|node| node.is_focused() && node.accesskit_node().label().as_deref() == Some("Copy"))
            .expect("the warning's Copy action must own keyboard focus");
        h.key_down(egui::Key::Enter);
        h.run_steps(1);
        let copied = h
            .output()
            .platform_output
            .commands
            .iter()
            .find_map(|command| if let egui::OutputCommand::CopyText(text) = command { Some(text) } else { None })
            .expect("the browser fallback must publish the warning to egui's clipboard output");
        for font in &fonts {
            assert!(copied.contains(font));
        }
    }

    #[test]
    fn warning_and_copy_follow_language_changes_without_losing_font_names() {
        crate::i18n::use_fixture(
            "de",
            "@id\tlanguage.name\tDeutsch\n\t{font} isn't installed on this computer. Text that uses it is shown in a similar font.\tSchrift fehlt: {font}\n\t{fonts} and {last} aren't installed on this computer. Text that uses them is shown in a similar font.\tSchriften fehlen: {fonts}; {last}\n\tCopy\tKopieren\n\tClose\tSchließen\n",
        );
        let mut h = crate::test_harness::harness(Session::with_new(), crate::Services::default());
        // Missing family names can contain glyphs outside this build's bundled faces. This
        // checks their complete accessible/copied text, not the system font provider's coverage.
        h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
        h.run_steps(2);
        for fonts in [vec!["Écriture {font}".into()], vec!["Écriture {font}".into(), "日本語".into(), "Last Font".into()]] {
            set_document_fonts(&mut h.state_mut().session, &fonts);
            h.state_mut().run("app.missingFonts", serde_json::json!({})).unwrap();
            for language in ["de", "en"] {
                h.state_mut().run("app.language", serde_json::json!({"language": language})).unwrap();
                h.run_steps(2);
                let text = h.state().font_warning.as_ref().unwrap().text.shown();
                assert_eq!(text.contains("Schrift"), language == "de");
                h.get_by_role_and_label(egui::Role::Status, &text);
                for font in &fonts {
                    assert!(text.contains(font));
                }
                let copy_label = if language == "de" { "Kopieren" } else { "Copy" };
                h.query_all_by_role(egui::Role::Button)
                    .find(|node| node.is_focused() && node.accesskit_node().label().as_deref() == Some(copy_label))
                    .expect("the warning's Copy action must retain focus after a language switch")
                    .click();
                h.run_steps(1);
                assert_eq!(ClipboardHandle::of(&h.ctx).read_text().unwrap().as_deref(), Some(text.as_str()));
            }
        }
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }

    #[test]
    fn reopening_rechecks_the_live_font_database() {
        let mut h = harness(vec2(400.0, 300.0), crate::i18n::Message::Fmt("", vec![]));
        set_document_fonts(&mut h.state_mut().session, &["DeckCraft Legacy".into()]);
        h.state_mut().run("app.missingFonts", serde_json::json!({})).unwrap();
        assert!(h.state().font_warning.as_ref().unwrap().text.english().contains("DeckCraft Legacy"));
        deckcraft_fonts::FontDb::global().add_font(include_bytes!("../../fonts/tests/fixtures/legacy-regular.ttf").to_vec());
        h.state_mut().run("app.missingFonts", serde_json::json!({})).unwrap();
        assert!(h.state().font_warning.is_none(), "a newly installed family must disappear from the reopened warning");
    }

    fn set_document_fonts(session: &mut Session, fonts: &[String]) {
        let state = session.active_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut state.doc);
        let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
        slide.shapes.clear();
        for (i, font) in fonts.iter().enumerate() {
            let mut shape = deckcraft_model::Shape {
                id: deckcraft_model::ShapeId(100 + i as u32),
                text: Some(deckcraft_model::text::TextBody::from_text("text")),
                ..Default::default()
            };
            shape.text.as_mut().unwrap().paragraphs[0].runs[0].props.font = Some(font.clone());
            slide.shapes.push(shape);
        }
    }
}
