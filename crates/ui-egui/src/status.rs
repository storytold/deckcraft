//! Slide position, proofing language, view commands and zoom in the shared status bar.

use craft::behavior::{ZoomScheme, kurbo::Size};
use craft::ui::bars::{Bar, BarKind, StatusMessage};
use craft::ui::buttons::{IconButton, Link, LinkLook, ToggleButton};
use craft::ui::choice::Segmented;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::runtime::commands::CommandRef;
use craft::ui::runtime::env::{Env, with_env};
use craft::ui::text::ZoomField;
use craft::ui::value_drag::{Slider, SliderScale};
use egui::Ui;
use serde_json::json;

use crate::icons::Icon;
use crate::{SlideApp, ViewMode};

craft::ui::words! {
    /// Status readouts and the names of the view and zoom controls.
    struct StatusWords {
        status_bar: plain = "Status Bar";
        slide_count: template "status.slideCount" = "Slide {slide} of {count}";
        slide_master: plain = "Slide Master";
        language_unchecked: template "status.languageUnchecked" = "{language} (not checked)";
        language: plain = "Language";
        notes: plain = "Notes";
        comments: plain = "Comments";
        views: plain = "Presentation Views";
        normal: plain = "Normal";
        sorter: plain = "Slide Sorter";
        reading: plain = "Reading View";
        slide_show: plain = "Slide Show";
        zoom_out: plain = "Zoom Out";
        zoom: plain = "Zoom";
        zoom_in: plain = "Zoom In";
        zoom_level: plain = "Zoom level";
        fit: plain = "Fit slide to current window";
    }
}

/// Shows slide position, language and transient status beside the view and zoom controls.
pub fn status_bar(app: &mut SlideApp, ui: &mut Ui) {
    let env = Env::of(ui);
    let words = env.words::<StatusWords>();
    let Some(st) = app.session.active() else { return };
    let count = st.doc.slides.len();
    let counter = if st.selection.target == deckcraft_engine::Target::Slides {
        words
            .slide_count
            .fill(&[
                ("slide", &env.format().integer((st.selection.slide + 1).min(count.max(1)) as u64)),
                ("count", &env.format().integer(count as u64)),
            ])
            .into()
    } else {
        words.slide_master.clone()
    };
<<<<<<< HEAD
    let document = Size::new(st.doc.slide_size.width, st.doc.slide_size.height);
    let (lang, no_proof) = crate::dialogs::selected_language(app);
    let language = crate::squiggles::display_lang_name(ui.ctx(), &lang);
    let language = if no_proof { words.language_unchecked.fill(&[("language", &language)]) } else { language };
    let message = app.fresh_status().map(str::to_owned);
    let mut open_language = false;
    Bar::new(words.status_bar.clone(), BarKind::Status)
        .trailing(|ui, _| {
            let env = Env::of(ui);
            controls(app, ui, &env, &words, document);
        })
        .show(ui, |ui, _| {
            Text::new(counter.clone()).shade(Shade::Muted).show(ui);
            let link = with_env(
                ui,
                |scope| {
                    scope.values.set(LinkLook::Plain);
                },
                |ui| Link::new(language.clone()).shade(Shade::Muted).tooltip(words.language.clone()).show(ui),
            );
            open_language |= link.clicked();
            if let Some(message) = &message {
                StatusMessage::new(message.clone()).show(ui);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
            }
        });
    if open_language {
        app.open_dialog("language", json!({}));
=======
    use serde_json::json;

    use crate::{Services, SlideApp, ViewMode};

    /// A long proofing language in a narrow window must not take clicks meant for the controls on
    /// the right: Notes toggles the notes pane and the Language dialog stays closed.
    #[test]
    fn a_long_language_name_leaves_the_notes_button_clickable() {
        let mut app = SlideApp::new(Session::with_new(), Services::default());
        app.session.execute("shape.insert", &json!({"preset": "rect", "rect": [80, 120, 400, 100], "text": "hello"})).unwrap();
        app.session.execute("format.language", &json!({"lang": "en-US-x-a-very-long-private-use-tag"})).unwrap();
        app.ui.notes = false;
        let size = egui::vec2(700.0, 800.0);
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(size).build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        assert!(!h.state().ui.notes);
        {
            let mut notes = h.query_all_by_role_and_label(Role::Button, "Notes");
            let button = notes.next().expect("the Notes button is there");
            assert!(notes.next().is_none(), "exactly one Notes button, not a duplicated label target");
            assert_eq!(button.accesskit_node().toggled(), Some(Toggled::False), "the Notes button reports its off state to screen readers");
        }
        // The controls on the right start 560 points from the bar's right edge, which is 8 points
        // inside the window (x 132); the Notes button is the leftmost of them. Its position depends
        // on the interface font's widths, so the clicks use the position it was laid out at.
        let right_x = size.x - 8.0 - 560.0;
        let notes = h.get_by_label("Notes").rect();
        assert!(notes.left() > right_x + 2.0, "the Notes button ({notes:?}) starts after x {right_x}");
        let click = |h: &mut Harness<'_, SlideApp>, at: egui::Pos2| {
            h.hover_at(at);
            h.run_steps(1);
            for pressed in [true, false] {
                h.event(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            }
            h.run_steps(3);
        };
        // The gap before the controls is outside the language name's clickable area.
        click(&mut h, egui::pos2((right_x + notes.left()) / 2.0, notes.center().y));
        assert!(h.state().dialog.is_none(), "the Language dialog stayed closed");
        assert!(!h.state().ui.notes, "the click in the gap did not reach the Notes button");
        click(&mut h, notes.center());
        assert!(h.state().ui.notes, "the click reached the Notes button");
        assert_eq!(
            h.get_by_role_and_label(egui::Role::Button, "Notes").accesskit_node().toggled(),
            Some(Toggled::True),
            "the open notes pane is exposed as a pressed Notes button"
        );
        assert!(h.state().dialog.is_none(), "the Language dialog stayed closed");
    }

    /// Screen readers find each status-bar control by name, hear the language and zoom it shows,
    /// hear which view button is on, and read the slide counter and the status message.
    #[test]
    fn status_bar_controls_have_names() {
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            SlideApp::new(Session::with_new(), Services::default()),
        );
        h.run_steps(3);
        let status_y = h.get_by_role_and_label(Role::Button, "Fit slide to current window").rect().center().y;
        for name in ["Fit slide to current window", "Zoom In", "Zoom Out", "Slide Show", "Reading View"] {
            // The ribbon also has a "Slide Show" control. Require exactly one named button
            // in the Fit button's laid-out status row, allowing the app's UI zoom.
            let buttons = h.get_all_by_role_and_label(Role::Button, name).filter(|n| n.rect().y_range().contains(status_y)).count();
            assert_eq!(buttons, 1, "one {name} button in the status bar");
        }
        let pct = format!("{}%", (h.state().canvas_scale * 100.0).round());
        assert_eq!(h.get_by_role_and_label(Role::Button, "Zoom level").value().as_deref(), Some(pct.as_str()));
        let zoom = h.get_by_role_and_label(Role::Slider, "Zoom");
        assert_eq!(zoom.value().as_deref(), Some(pct.as_str()));
        // Its number and range are in percent, as the value text is.
        let node = zoom.accesskit_node();
        assert_eq!(node.numeric_value().map(f64::round), Some((h.state().canvas_scale * 100.0).round().into()));
        assert_eq!((node.min_numeric_value(), node.max_numeric_value()), (Some(10.0), Some(400.0)));
        assert_eq!(h.get_by_role_and_label(Role::Button, "Language").value().as_deref(), Some("English (United States)"));
        let toggled = |h: &Harness<'_, SlideApp>, name: &str| h.get_by_role_and_label(Role::Button, name).accesskit_node().toggled();
        assert_eq!(toggled(&h, "Normal"), Some(Toggled::True));
        assert_eq!(toggled(&h, "Slide Sorter"), Some(Toggled::False));
        h.get_by_role_and_label(Role::Button, "Slide Sorter").click();
        h.run_steps(3);
        assert_eq!(h.state().ui.view, ViewMode::Sorter, "the click by name reached the Slide Sorter button");
        assert_eq!(toggled(&h, "Slide Sorter"), Some(Toggled::True));
        assert_eq!(toggled(&h, "Normal"), Some(Toggled::False));
        assert_eq!(toggled(&h, "Reading View"), Some(Toggled::False));
        h.state_mut().ui.view = ViewMode::Reading;
        h.run_steps(3);
        assert_eq!(toggled(&h, "Reading View"), Some(Toggled::True));
        assert_eq!(toggled(&h, "Slide Sorter"), Some(Toggled::False));
        assert_eq!(h.get_by_value("Slide 1 of 1").accesskit_node().role(), Role::Label);
        h.state_mut().set_status("Saved a copy");
        h.run_steps(3);
        assert_eq!(h.get_by_value("Saved a copy").accesskit_node().role(), Role::Label);
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    }
}

fn controls(app: &mut SlideApp, ui: &mut Ui, env: &Env, words: &StatusWords, document: Size) {
    // PLAN: plan error: ribbon-w3 must publish checked view.notes and view.pane {pane: comments, toggle: true} states
    ToggleButton::command("view.notes").label(words.notes.clone()).icon(Icon::NotesSmall.id()).show(ui);
    ToggleButton::command(CommandRef::with_params("view.pane", json!({"pane": "comments", "toggle": true})))
        .label(words.comments.clone())
        .icon(Icon::CommentsSmall.id())
        .show(ui);
    Divider::vertical().show(ui);
    let entries = [
        Entry::new(ViewMode::Normal, words.normal.clone()).icon(Icon::ViewNormalSmall.id()),
        Entry::new(ViewMode::Sorter, words.sorter.clone()).icon(Icon::ViewSorterSmall.id()),
        Entry::new(ViewMode::Reading, words.reading.clone()).icon(Icon::ViewReadingSmall.id()),
    ];
    let views = Segmented::new(words.views.clone(), Bind::given(app.ui.view), &entries).show(ui);
    if let Some(view) = views.value() {
        let command = match view {
            ViewMode::Normal => Some("view.normal"),
            ViewMode::Sorter => Some("view.sorter"),
            ViewMode::Reading => Some("view.reading"),
            _ => None,
        };
        if let Some(command) = command {
            let _ = app.run(command, json!({}));
        }
    }
    IconButton::command(Icon::ViewShowSmall.id(), "show.fromCurrent").label(words.slide_show.clone()).show(ui);
    Divider::vertical().show(ui);
    IconButton::command(Icon::ZoomOut.id(), "view.zoomOut").label(words.zoom_out.clone()).show(ui);
    let scheme = env.view().get::<ZoomScheme>();
    let pixels = f64::from(env.scale.0);
    // PLAN: assumed SlideApp::canvas_scale(&self) -> f32 (canvas-w6)
    let device = f64::from(app.canvas_scale()) * pixels;
    let percent = scheme.percent(device);
    let range = scheme.percent(scheme.min(document).min(device))..=scheme.percent(scheme.max_device().max(device));
    let slider = Slider::new(Bind::given(percent), range)
        .scale(SliderScale::Log)
        .label(words.zoom.clone())
        .value_text(env.units().zoom_percent(percent))
        .show(ui);
    if let Some(percent) = slider.events.landed() {
        let device = scheme.clamp(scheme.device(*percent), document);
        app.ui.zoom = Some((device / pixels) as f32);
    }
    IconButton::command(Icon::ZoomIn.id(), "view.zoomIn").label(words.zoom_in.clone()).show(ui);
    let field = ZoomField::new(words.zoom_level.clone(), Some(app.canvas_view), document).show(ui);
    if let Some(view) = field.view.landed() {
        app.canvas_view = *view;
        app.ui.zoom = Some(view.zoom as f32);
    }
    if let Some(invalid) = field.invalid_zoom {
        app.set_status(invalid.message(env));
    }
    IconButton::command(Icon::FitSmall.id(), "view.fit").label(words.fit.clone()).show(ui);
}
