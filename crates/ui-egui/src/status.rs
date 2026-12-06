//! Slide position, proofing language, view commands and zoom in the shared status bar.

use craft::behavior::{ZoomScheme, kurbo::Size};
use craft::theme::variant::Tone;
use craft::ui::bars::{Bar, BarKind, StatusMessage};
use craft::ui::buttons::{IconButton, Link, LinkLook, ToggleButton};
use craft::ui::choice::Segmented;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::runtime::commands::CommandRef;
use craft::ui::runtime::env::{Env, with_env};
use craft::ui::runtime::windows::{WindowAction, WindowHost};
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
        window_status_bar: plain = "Window status bar";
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
                StatusMessage::new(message.clone()).tone(Tone::Accent).show(ui);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
            }
        });
    if open_language {
        app.open_dialog("language", json!({}));
    }
    // On macOS the empty status bar moves the window, as the title bar does. The surface comes after
    // the bar so it is over the background and takes drags only; a drag that starts on a control is
    // left to it, so the zoom slider still slides and a click still reaches its button.
    if app.integrated_titlebar {
        let drag = ui.interact(ui.max_rect(), ui.scope_id().with("statusdrag"), egui::Sense::DRAG);
        // The drag surface is not a button: a full-width Button would be announced as one.
        drag.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Window, true, words.window_status_bar.as_str()));
        if drag.is_pointer_button_down_on() && ui.input(|i| i.pointer.any_pressed()) {
            // Any control under the press (a button, the zoom slider, which senses drags only) keeps it; the bar's
            // own background spans the whole strip and is not one.
            let at = ui.input(|i| i.pointer.interact_pos());
            let width = drag.rect.width();
            let on_control = at.is_some_and(|at| {
                ui.ctx().viewport(|v| {
                    v.prev_pass.widgets.get_layer(ui.layer_id()).any(|w| {
                        w.id != drag.id
                            && (w.sense.senses_click() || w.sense.senses_drag())
                            && w.interact_rect.width() < width * 0.9
                            && w.interact_rect.contains(at)
                    })
                })
            });
            ui.ctx().data_mut(|d| d.insert_temp(drag.id, on_control));
        }
        if drag.drag_started() && !ui.ctx().data(|d| d.get_temp::<bool>(drag.id)).unwrap_or(false) {
            WindowHost::of(ui.ctx()).act(ui.ctx().viewport_id(), WindowAction::StartMove);
        }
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
