#![allow(clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;

use craft::automation::control::{ControlRequest, Reply};
use craft::host::{Picked, ScriptedFiles};
use craft::quit::CloseAnswer;
use craft::ui::dialog::UnsavedChangesDialog;
use craft::ui::runtime::commands::CommandSet;
use craft::ui::runtime::env::WindowKey;
use craft::ui::shell::{WindowDialogs, embed::CloseDecision};
use craft::web_host::link::{LinkError, LinkState, WindowLink};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::SaveAllOutcome;
use crate::app::files::SaveOutcome;
use crate::file_providers::{Command, Host, Resource};
use crate::{Services, SlideApp, json};

#[derive(Default)]
struct PresenterState {
    opens: usize,
    closes: usize,
    ready: bool,
    commands: Vec<crate::presenter::Command>,
}

struct Presenter(std::rc::Rc<std::cell::RefCell<PresenterState>>);

impl WindowLink for Presenter {
    fn open(&mut self) -> Result<(), LinkError> {
        let mut state = self.0.borrow_mut();
        state.opens += 1;
        state.ready = true;
        Ok(())
    }
    fn state(&self) -> LinkState {
        let state = self.0.borrow();
        if state.opens > state.closes { LinkState::Open } else { LinkState::Closed }
    }
    fn take(&mut self) -> Vec<String> {
        std::mem::take(&mut self.0.borrow_mut().commands).into_iter().map(|command| command.to_payload()).collect()
    }
    fn take_ready(&mut self) -> bool {
        std::mem::take(&mut self.0.borrow_mut().ready)
    }
    fn post(&mut self, _: &str) -> Result<(), LinkError> {
        Ok(())
    }
    fn close(&mut self) {
        self.0.borrow_mut().closes += 1;
    }
}

fn app() -> (SlideApp, Host, egui::Context) {
    app_with_files(Arc::new(ScriptedFiles::new().in_browser()))
}

fn app_with_files(files: Arc<ScriptedFiles>) -> (SlideApp, Host, egui::Context) {
    let host = Host::default();
    host.set_session("0123456789abcdef0123456789abcdef".into()).unwrap();
    host.connect("test".into(), "Test storage".into(), "account".into()).unwrap();
    let services = Services { file_providers: Some(host.clone()), ..Default::default() };
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
    let harness = crate::test_harness::harness_with(session, services, Harness::builder().with_size(egui::vec2(1440.0, 900.0)), |platform| {
        platform.host = platform.host.with_files(files);
    });
    let ctx = harness.ctx.clone();
    (harness.into_state(), host, ctx)
}

fn installed_harness(app: SlideApp, ctx: &egui::Context) -> Harness<'static, SlideApp> {
    Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_context(ctx.clone()).build_eframe(move |_| app)
}

fn click_save_answer(harness: &Harness<'_, SlideApp>) {
    harness.get_by_role(Role::AlertDialog).get_by_role_and_label(Role::Button, "Save").click();
}

fn choose_save(app: &mut SlideApp, save_as: bool, format: &str) {
    let doc = app.session.active().unwrap().uid;
    assert!(matches!(app.save_to_provider(doc, save_as, format, None), Some(SaveOutcome::Pending)));
}

fn save(app: &mut SlideApp, host: &Host) -> (String, Vec<u8>) {
    let doc = app.session.active().unwrap().uid;
    assert!(matches!(app.save_document(doc), SaveOutcome::Pending));
    let dialog = host.take_events().into_iter().find(|event| event.metadata["type"] == "saveDialog").unwrap();
    let request = dialog.metadata["requestId"].as_str().unwrap().to_string();
    host.resolve_dialog(&request, "provider", "Presentation.deckcraft").unwrap();
    app.provider_tick();
    let event = host.take_events().into_iter().find(|e| e.metadata["type"] == "save").unwrap();
    (request, event.bytes.unwrap())
}

fn close_choice(app: &mut SlideApp, ctx: &egui::Context, host: &Host) -> String {
    app.close_presentation();
    crate::dialogs::pump(app, ctx);
    WindowDialogs::of(ctx, &WindowKey::main()).with(|dialogs| {
        dialogs.get_mut::<UnsavedChangesDialog>().unwrap().set_answer(CloseAnswer::Save);
        assert!(dialogs.confirm::<UnsavedChangesDialog>(ctx));
    });
    settle_close(app, ctx);
    let event = host.take_events().into_iter().find(|event| event.metadata["type"] == "saveDialog").unwrap();
    event.metadata["requestId"].as_str().unwrap().to_string()
}

fn settle_close(app: &mut SlideApp, ctx: &egui::Context) -> bool {
    let mut close_requested = false;
    for _ in 0..3 {
        let mut raw = egui::RawInput::default();
        app.raw_input_hook(ctx, &mut raw);
        let _ = ctx.run_logic(&raw, |ctx| app.logic(ctx));
        let output = ctx.run_ui(raw, |ui| app.ui(ui));
        close_requested |=
            output.viewport_output.get(&egui::ViewportId::ROOT).is_some_and(|viewport| viewport.commands.contains(&egui::ViewportCommand::Close));
        output.drop_without_applying_deltas();
    }
    close_requested
}

fn edit_notes(app: &mut SlideApp, slide: usize, text: &str) {
    app.run("slide.notes", json!({"index": slide, "text": text, "coalesce": true})).unwrap();
}

fn dirty_decks(app: &mut SlideApp) -> (u64, u64) {
    let first = app.session.active().unwrap().uid;
    app.session.execute("file.new", &json!({})).unwrap();
    app.session.execute("slide.new", &json!({})).unwrap();
    (first, app.session.active().unwrap().uid)
}

fn pending_quit_request(host: &Host, doc: u64) -> String {
    let dialogs: Vec<_> = host.take_events().into_iter().filter(|event| event.metadata["type"] == "saveDialog").collect();
    assert_eq!(dialogs.len(), 1, "Save All must open only one destination chooser at a time");
    assert_eq!(dialogs[0].metadata["documentId"], doc.to_string());
    dialogs[0].metadata["requestId"].as_str().unwrap().to_string()
}

fn acknowledge_quit_save(app: &mut SlideApp, ctx: &egui::Context, host: &Host, request: String, resource: &str) -> bool {
    host.resolve_dialog(&request, "provider", "Quit.deckcraft").unwrap();
    app.provider_tick();
    assert!(!app.quit_allowed());
    assert!(host.take_events().iter().any(|event| event.metadata["type"] == "save" && event.bytes.is_some()));
    host.result(request, "saved".into(), resource.into()).unwrap();
    app.provider_tick();
    assert!(matches!(app.close_decision(), CloseDecision::Hold), "the UI pass must settle before quitting");
    settle_close(app, ctx)
}

#[test]
fn save_all_waits_for_each_presentation_before_quitting() {
    let (mut app, host, ctx) = app();
    let (first, second) = dirty_decks(&mut app);
    let (request, _) = ControlRequest::new("app.quit", json!({"save": true}));
    let Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &request) else {
        panic!("app.quit must return its pending result immediately");
    };
    assert_eq!(reply, json!({"ok": true, "result": {"pending": true}}));
    assert!(matches!(app.save_providers_before_quit(), Some(SaveAllOutcome::Pending)));
    let request = pending_quit_request(&host, first);
    assert!(!acknowledge_quit_save(&mut app, &ctx, &host, request, "first"));
    assert!(!app.quit_allowed());
    assert!(!app.session.documents()[0].is_dirty());
    assert!(app.session.documents()[1].is_dirty());
    let request = pending_quit_request(&host, second);
    assert!(acknowledge_quit_save(&mut app, &ctx, &host, request, "second"));
    assert!(app.quit_allowed());
    assert!(app.session.documents().iter().all(|doc| !doc.is_dirty()));
}

#[test]
fn save_all_cannot_switch_the_running_audience_presentation() {
    let (mut app, host, ctx) = app();
    let (_, second) = dirty_decks(&mut app);
    app.start_show(0, false);
    let show = app.show.as_ref().unwrap().instance;
    let (request, _) = ControlRequest::new("app.quit", json!({"save": true}));
    let Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &request) else {
        panic!("app.quit must return without changing the running show");
    };
    assert_eq!(reply["ok"], false);
    assert_eq!(app.session.active().unwrap().uid, second);
    assert_eq!(app.show.as_ref().unwrap().instance, show);
    assert!(!app.quit_allowed() && app.provider_close.is_none() && !host.busy());
    assert!(host.take_events().is_empty());
}

#[test]
fn refusing_another_provider_close_preserves_the_first_acknowledgement() {
    for second_pending in [false, true] {
        let (mut app, host, ctx) = app();
        let first = app.session.active().unwrap().uid;
        let request = close_choice(&mut app, &ctx, &host);
        host.resolve_dialog(&request, "provider", "First.deckcraft").unwrap();
        app.provider_tick();
        host.take_events();
        let (_, second) = dirty_decks(&mut app);
        if second_pending {
            let _ = save(&mut app, &host);
        }
        app.close_presentation();
        crate::dialogs::pump(&mut app, &ctx);
        assert_eq!(app.provider_close.as_ref().unwrap().request, request);
        assert_eq!(app.provider_close.as_ref().unwrap().document, first);
        assert!(host.take_events().is_empty(), "refusing the second close must not start a replacement save");
        host.result(request, "saved".into(), "first".into()).unwrap();
        app.provider_tick();
        settle_close(&mut app, &ctx);
        assert_eq!(app.session.documents().len(), 1);
        assert_eq!(app.session.active().unwrap().uid, second);
        assert!(app.session.active().unwrap().is_dirty());
        assert_eq!(host.pending_for(second), second_pending);
    }
}

#[test]
fn provider_device_choices_require_a_reopenable_presentation_extension() {
    for name in ["pptx", "deckcraft", ".pptx", "Talk.", "Talk.PPTX", "Talk.DECKCRAFT"] {
        let (mut app, host, _ctx) = app();
        let copies = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let received = copies.clone();
        app.services.provider_download = Some(Box::new(move |name, bytes| {
            received.borrow_mut().push((name.to_string(), bytes.to_vec()));
            Ok(())
        }));
        let checkpoint = app.session.active().unwrap().saved_doc.clone();
        choose_save(&mut app, false, "deckcraft");
        let dialog = host.take_events().into_iter().find(|event| event.metadata["type"] == "saveDialog").unwrap();
        host.resolve_dialog(dialog.metadata["requestId"].as_str().unwrap(), "device", name).unwrap();
        app.provider_tick();
        let events = host.take_events();
        if matches!(name, "Talk.PPTX" | "Talk.DECKCRAFT") {
            let copies = copies.borrow();
            assert_eq!(copies.len(), 1);
            let reopened = deckcraft_engine::cmd::file::open_presentation(&copies[0].0, &copies[0].1).unwrap();
            assert_eq!(reopened.slides.len(), app.session.active().unwrap().doc.slides.len());
        } else {
            assert!(copies.borrow().is_empty());
            assert!(events.iter().any(|event| event.metadata["type"] == "saveFailed"));
        }
        assert!(app.session.active().unwrap().is_dirty() && !host.busy());
        assert!(std::sync::Arc::ptr_eq(&app.session.active().unwrap().saved_doc, &checkpoint));
    }
}

#[test]
fn window_close_holds_dirty_notes_with_enabled_paused_or_absent_provider() {
    for provider in ["enabled", "paused", "absent"] {
        let (mut app, host, ctx) = app();
        let (request, _) = save(&mut app, &host);
        host.result(request, "saved".into(), "notes".into()).unwrap();
        app.provider_tick();
        match provider {
            "paused" => host.set_enabled(false).unwrap(),
            "absent" => app.services.file_providers = None,
            _ => {}
        }
        let doc = app.session.active().unwrap();
        let (uid, slide) = (doc.uid, doc.selection.slide);
        assert!(!doc.is_dirty());
        // The notes pane commits this command in its own input pass.
        edit_notes(&mut app, slide, "Notes from the focused editor");
        assert!(matches!(app.close_decision(), CloseDecision::Hold));
        crate::dialogs::pump(&mut app, &ctx);
        assert!(WindowDialogs::of(&ctx, &WindowKey::main()).with(|dialogs| dialogs.get::<UnsavedChangesDialog>().is_some()));
        let doc = app.session.active().unwrap();
        assert_eq!(doc.uid, uid);
        assert_eq!(doc.doc.slides[slide].notes.text(), "Notes from the focused editor");
        assert!(doc.is_dirty());
        assert!(!app.quit_allowed());
    }
}

#[test]
fn save_all_preserves_active_notes_while_saving_an_earlier_presentation() {
    let (mut app, host, ctx) = app();
    let (first, second) = dirty_decks(&mut app);
    let slide = app.session.active().unwrap().selection.slide;
    edit_notes(&mut app, slide, "Notes just edited in the second presentation");

    assert!(matches!(app.save_providers_before_quit(), Some(SaveAllOutcome::Pending)));
    let first_request = pending_quit_request(&host, first);
    assert_eq!(app.session.active().unwrap().uid, second);
    assert_eq!(app.session.active().unwrap().doc.slides[slide].notes.text(), "Notes just edited in the second presentation");

    acknowledge_quit_save(&mut app, &ctx, &host, first_request, "first");
    let second_request = pending_quit_request(&host, second);
    host.resolve_dialog(&second_request, "provider", "Second.deckcraft").unwrap();
    app.provider_tick();
    let capture = host.take_events().into_iter().find(|event| event.metadata["type"] == "save").unwrap();
    assert_eq!(capture.metadata["documentId"], second.to_string());
    let restored = deckcraft_engine::cmd::file::open_presentation("Second.deckcraft", &capture.bytes.unwrap()).unwrap();
    assert_eq!(restored.slides[slide].notes.text(), "Notes just edited in the second presentation");
    assert!(!app.quit_allowed() && app.session.active().unwrap().is_dirty());

    host.result(second_request, "saved".into(), "second".into()).unwrap();
    app.provider_tick();
    assert!(matches!(app.close_decision(), CloseDecision::Hold));
    settle_close(&mut app, &ctx);
    assert!(app.quit_allowed());
    assert!(app.session.documents().iter().all(|doc| !doc.is_dirty()));
}

#[test]
fn save_all_does_not_retarget_when_the_requested_presentation_closes() {
    let (mut app, host, ctx) = app();
    let (first, second) = dirty_decks(&mut app);
    edit_notes(&mut app, 0, "Keep the active presentation notes");
    let before = app.session.active().unwrap().doc.clone();
    assert!(matches!(app.save_providers_before_quit(), Some(SaveAllOutcome::Pending)));
    let request = pending_quit_request(&host, first);
    app.session.close_document(0);

    host.resolve_dialog(&request, "provider", "Closed.deckcraft").unwrap();
    app.provider_tick();
    settle_close(&mut app, &ctx);
    let events = host.take_events();
    assert!(events.iter().any(|event| event.metadata["type"] == "saveFailed" && event.metadata["requestId"] == request));
    assert!(!events.iter().any(|event| matches!(event.metadata["type"].as_str(), Some("save" | "saveDialog"))));
    assert_eq!(app.session.active().unwrap().uid, second);
    assert!(Arc::ptr_eq(&before, &app.session.active().unwrap().doc));
    assert!(app.session.active().unwrap().is_dirty());
    assert!(!app.quit_allowed() && app.provider_close.is_none());
}

#[test]
fn resumed_save_all_preserves_another_active_presentations_new_notes() {
    let (mut app, host, ctx) = app();
    let (first, second) = dirty_decks(&mut app);
    app.session.execute("file.new", &json!({})).unwrap();
    let third = app.session.active().unwrap().uid;
    assert!(!app.session.active().unwrap().is_dirty());
    assert!(matches!(app.save_providers_before_quit(), Some(SaveAllOutcome::Pending)));
    let request = pending_quit_request(&host, first);

    let slide = app.session.active().unwrap().selection.slide;
    edit_notes(&mut app, slide, "Notes typed while the first save was pending");
    let latest = app.session.active().unwrap().doc.clone();
    acknowledge_quit_save(&mut app, &ctx, &host, request, "first");
    assert_eq!(app.session.active().unwrap().uid, third, "Save All must leave the editor on its original presentation");
    let second_request = pending_quit_request(&host, second);
    acknowledge_quit_save(&mut app, &ctx, &host, second_request, "second");
    let active = app.session.active().unwrap();
    assert_eq!(active.uid, third);
    assert!(Arc::ptr_eq(&active.doc, &latest));
    assert_eq!(active.doc.slides[slide].notes.text(), "Notes typed while the first save was pending");
    assert!(active.is_dirty(), "the new notes were outside the original Save All request");
    assert!(!app.quit_allowed() && app.provider_close.is_none());
}

#[test]
fn cancelling_provider_save_all_does_not_start_the_next_presentation() {
    let (mut app, host, ctx) = app();
    let (first, _) = dirty_decks(&mut app);
    assert!(matches!(app.save_providers_before_quit(), Some(SaveAllOutcome::Pending)));
    let request = pending_quit_request(&host, first);
    host.resolve_dialog(&request, "cancel", "").unwrap();
    app.provider_tick();
    settle_close(&mut app, &ctx);
    assert!(!app.quit_allowed() && app.provider_close.is_none());
    assert!(app.session.documents().iter().all(|doc| doc.is_dirty()));
    assert!(!host.take_events().iter().any(|event| event.metadata["type"] == "saveDialog"));
}

#[test]
fn a_device_copy_does_not_complete_save_all() {
    let (mut app, host, ctx) = app();
    let (first, _) = dirty_decks(&mut app);
    app.services.provider_download = Some(Box::new(|_, _| Ok(())));
    assert!(matches!(app.save_providers_before_quit(), Some(SaveAllOutcome::Pending)));
    let request = pending_quit_request(&host, first);
    host.resolve_dialog(&request, "device", "Device.deckcraft").unwrap();
    app.provider_tick();
    settle_close(&mut app, &ctx);
    assert!(!app.quit_allowed() && app.provider_close.is_none());
    assert!(app.session.documents().iter().all(|doc| doc.is_dirty()));
    assert!(!host.take_events().iter().any(|event| event.metadata["type"] == "saveDialog"));
}

#[test]
fn save_all_leaves_new_edits_open_when_the_other_presentation_finishes_saving() {
    let (mut app, host, ctx) = app();
    let (first, second) = dirty_decks(&mut app);
    assert!(matches!(app.save_providers_before_quit(), Some(SaveAllOutcome::Pending)));
    let request = pending_quit_request(&host, first);
    acknowledge_quit_save(&mut app, &ctx, &host, request, "first");
    let request = pending_quit_request(&host, second);
    app.session.set_active(0);
    app.session.execute("slide.new", &json!({})).unwrap();
    acknowledge_quit_save(&mut app, &ctx, &host, request, "second");
    assert!(!app.quit_allowed() && app.provider_close.is_none());
    assert!(app.session.documents()[0].is_dirty());
    assert!(!app.session.documents()[1].is_dirty());
}

#[test]
fn real_close_prompt_retains_the_presentation_until_its_durable_provider_result() {
    let (mut app, host, ctx) = app();
    // The installed file service advertises browser saves; its shortcut must not bypass the provider.
    app.close_presentation();
    let mut harness = installed_harness(app, &ctx);
    harness.run_steps(3);
    click_save_answer(&harness);
    harness.run_steps(3);
    assert_eq!(harness.state().session.documents().len(), 1, "the host has not even received bytes yet");
    let events = host.take_events();
    let event = events.iter().find(|event| event.metadata["type"] == "saveDialog").unwrap();
    let request = event.metadata["requestId"].as_str().unwrap().to_string();
    host.resolve_dialog(&request, "provider", "Closing.deckcraft").unwrap();
    harness.run_steps(3);
    assert!(host.take_events().iter().any(|event| event.metadata["type"] == "save" && event.bytes.is_some()));
    assert_eq!(harness.state().session.documents().len(), 1, "encoding is not persistence");
    host.result(request, "saved".into(), "closing-resource".into()).unwrap();
    harness.run_steps(4);
    assert!(harness.state().session.documents().is_empty());
}

#[test]
fn acknowledged_close_waits_for_the_running_presenter_show() {
    let (mut app, host, ctx) = app();
    let document = app.session.active().unwrap().uid;
    let presenter = std::rc::Rc::new(std::cell::RefCell::new(PresenterState::default()));
    app.services.presenter = Some(Box::new(Presenter(presenter.clone())));
    app.ui.presenter_view = true;
    let request = close_choice(&mut app, &ctx, &host);
    host.resolve_dialog(&request, "provider", "Closing.deckcraft").unwrap();
    app.provider_tick();
    assert!(host.take_events().iter().any(|event| event.metadata["type"] == "save"));
    app.start_show(0, false);
    let mut harness = installed_harness(app, &ctx);
    harness.run_steps(3);
    assert_eq!(presenter.borrow().opens, 1);
    host.result(request, "saved".into(), "closing-resource".into()).unwrap();
    harness.run_steps(4);
    assert_eq!(harness.state().session.active().unwrap().uid, document);
    assert!(harness.state().show.is_some(), "a durable ACK must not close the audience's document mid-show");
    assert!(harness.state().provider_close.as_ref().is_some_and(|close| close.checkpoint.is_some()));
    assert!(!harness.state().session.active().unwrap().is_dirty());
    assert_eq!(presenter.borrow().closes, 0);

    presenter.borrow_mut().commands.push(crate::presenter::Command::Run { command: crate::show::commands::ShowCommands::End.id().into() });
    harness.run_steps(4);
    assert!(harness.state().show.is_none());
    assert!(harness.state().session.documents().is_empty(), "the acknowledged close can settle after the show ends");
    assert_eq!(presenter.borrow().closes, 1);
}

#[test]
fn provider_import_ends_the_old_show_only_after_a_successful_open() {
    for valid in [false, true] {
        let (mut app, host, ctx) = app();
        let document = app.session.active().unwrap().uid;
        let (request, bytes) = save(&mut app, &host);
        host.result(request, "saved".into(), "resource-one".into()).unwrap();
        app.provider_tick();
        host.take_events();
        let presenter = std::rc::Rc::new(std::cell::RefCell::new(PresenterState::default()));
        app.services.presenter = Some(Box::new(Presenter(presenter.clone())));
        app.ui.presenter_view = true;
        app.start_show(1, false);
        let mut harness = installed_harness(app, &ctx);
        harness.run_steps(3);
        assert_eq!(presenter.borrow().opens, 1);
        let request = host.request_open("resource-one").unwrap();
        let bytes = if valid { bytes } else { b"invalid package".to_vec() };
        host.open(request.clone(), "Presentation.deckcraft".into(), bytes).unwrap();
        harness.run_steps(4);
        let events = host.take_events();
        let result = events
            .iter()
            .find(|event| event.metadata["requestId"] == request && matches!(event.metadata["type"].as_str(), Some("opened" | "openFailed")))
            .unwrap();
        if valid {
            assert!(harness.state().show.is_none(), "old slide state must not follow the newly active provider document");
            assert_eq!(presenter.borrow().closes, 1);
            assert_eq!(harness.state().session.documents().len(), 2);
            let imported = harness.state().session.active().unwrap().uid;
            assert_ne!(imported, document);
            assert!(host.bound(imported));
            assert_eq!(result.metadata["type"], "opened");
        } else {
            assert_eq!(harness.state().session.active().unwrap().uid, document);
            assert_eq!(harness.state().show.as_ref().unwrap().state.slide, 1);
            assert_eq!(presenter.borrow().closes, 0);
            assert_eq!(harness.state().session.documents().len(), 1);
            assert_eq!(result.metadata["type"], "openFailed");
        }
        assert!(!host.busy());
    }
}

#[test]
fn paused_provider_saves_and_the_real_close_save_callback_never_download_or_arm_a_close() {
    for initially_bound in [false, true] {
        let files = Arc::new(ScriptedFiles::new().in_browser());
        let (mut app, host, ctx) = app_with_files(files.clone());
        let document = app.session.active().unwrap().uid;
        let (old_request, _) = save(&mut app, &host);
        if initially_bound {
            host.result(old_request.clone(), "saved".into(), "resource-one".into()).unwrap();
            app.provider_tick();
        }
        host.set_enabled(false).unwrap();
        app.session.execute("slide.new", &json!({})).unwrap();
        let downloads = std::rc::Rc::new(std::cell::Cell::new(0));
        let received = downloads.clone();
        app.services.provider_download = Some(Box::new(move |_, bytes| {
            assert!(!bytes.is_empty());
            received.set(received.get() + 1);
            Ok(())
        }));

        app.save();
        app.save_as_dialog("deckcraft");
        assert!(files.requests().is_empty());
        assert!(app.session.active().unwrap().is_dirty());
        assert!(app.provider_close.is_none());
        assert_eq!(host.bound(document), initially_bound);
        assert_eq!(host.pending_for(document), !initially_bound);
        assert!(host.take_events().is_empty());

        app.close_presentation();
        let mut harness = installed_harness(app, &ctx);
        harness.run_steps(3);
        click_save_answer(&harness);
        harness.run_steps(3);
        assert_eq!(harness.state().session.active().unwrap().uid, document);
        assert!(harness.state().session.active().unwrap().is_dirty());
        assert!(harness.state().provider_close.is_none());
        assert!(files.requests().is_empty());
        assert_eq!(downloads.get(), 0);
        assert!(host.take_events().is_empty());

        host.set_enabled(true).unwrap();
        if !initially_bound {
            host.result(old_request, "saved".into(), "resource-one".into()).unwrap();
            harness.run_steps(3);
            assert_eq!(harness.state().session.active().unwrap().uid, document);
            assert!(harness.state().session.active().unwrap().is_dirty(), "the old capture excludes the later slide");
            assert!(harness.state().provider_close.is_none(), "resuming cannot revive the refused close");
        }
        harness.state_mut().close_presentation();
        harness.run_steps(3);
        click_save_answer(&harness);
        harness.run_steps(3);
        let event = host.take_events().into_iter().find(|event| event.metadata["type"] == "saveDialog").unwrap();
        let request = event.metadata["requestId"].as_str().unwrap().to_string();
        host.resolve_dialog(&request, "provider", "Resumed.deckcraft").unwrap();
        harness.run_steps(3);
        assert!(host.take_events().iter().any(|event| event.metadata["type"] == "save" && event.bytes.is_some()));
        assert_eq!(harness.state().session.documents().len(), 1, "resumed serialization still needs a durable ACK");
        host.result(request, "saved".into(), "resource-one".into()).unwrap();
        harness.run_steps(4);
        assert!(harness.state().session.documents().is_empty());
        assert!(files.requests().is_empty());
        assert_eq!(downloads.get(), 0);
    }
}

#[test]
fn cancelled_failed_or_downloaded_close_never_discards_the_document() {
    for destination in ["device", "cancel", "failed", "download"] {
        let (mut app, host, ctx) = app();
        let copies = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let received = copies.clone();
        app.services.provider_download = Some(Box::new(move |name, bytes| {
            received.borrow_mut().push((name.to_string(), bytes.to_vec()));
            Ok(())
        }));
        let request = close_choice(&mut app, &ctx, &host);
        let choice = if matches!(destination, "failed" | "download") { "provider" } else { destination };
        host.resolve_dialog(&request, choice, "Keep.deckcraft").unwrap();
        app.provider_tick();
        if choice == "provider" {
            assert!(host.take_events().iter().any(|event| event.metadata["type"] == "save"));
            host.result(request, destination.into(), String::new()).unwrap();
            app.provider_tick();
        }
        settle_close(&mut app, &ctx);
        app.provider_tick();
        assert_eq!(app.session.documents().len(), 1);
        assert_eq!(host.snapshot()["documents"][0]["dirty"], true);
        assert!(app.session.active().unwrap().is_dirty());
        assert!(!host.busy());
        assert!(!host.bound(app.session.active().unwrap().uid));
        assert_eq!(copies.borrow().len(), usize::from(destination == "device"));
        let count = app.session.active().unwrap().doc.slides.len();
        app.session.execute("slide.new", &json!({})).unwrap();
        app.provider_tick();
        assert_eq!(app.session.active().unwrap().doc.slides.len(), count + 1);
        assert_eq!(host.snapshot()["documents"][0]["dirty"], true);
    }
}

#[test]
fn acknowledged_close_rechecks_late_input_and_the_saved_snapshot() {
    for notes in [false, true] {
        let (mut app, host, ctx) = app();
        let request = close_choice(&mut app, &ctx, &host);
        host.resolve_dialog(&request, "provider", "Keep.deckcraft").unwrap();
        app.provider_tick();
        host.take_events();
        host.result(request, "saved".into(), "resource".into()).unwrap();
        app.provider_tick();
        assert_eq!(app.session.documents().len(), 1, "ACK alone cannot close before the UI pass");
        let raw = egui::RawInput { events: vec![egui::Event::Text("late input".into())], ..Default::default() };
        ctx.run_ui(raw, |ui| {
            app.finish_provider_close(ui.ctx());
            assert_eq!(app.session.documents().len(), 1, "pending input must retain its target");
            if notes {
                edit_notes(&mut app, 0, "Notes committed by the late input pass");
            } else {
                app.session.execute("slide.new", &json!({})).unwrap();
            }
        })
        .drop_without_applying_deltas();
        settle_close(&mut app, &ctx);
        app.provider_tick();
        assert_eq!(app.session.documents().len(), 1);
        assert_eq!(host.snapshot()["documents"][0]["dirty"], true);
        let doc = app.session.active().unwrap();
        assert!(doc.is_dirty());
        if notes {
            assert_eq!(doc.doc.slides[0].notes.text(), "Notes committed by the late input pass");
        }
    }
}

#[test]
fn a_cancelled_close_request_cannot_be_completed_by_a_later_unrelated_save() {
    let (mut app, host, ctx) = app();
    let cancelled = close_choice(&mut app, &ctx, &host);
    host.resolve_dialog(&cancelled, "cancel", "").unwrap();
    app.provider_tick();
    settle_close(&mut app, &ctx);
    let (later, _) = save(&mut app, &host);
    host.result(later, "saved".into(), "resource".into()).unwrap();
    app.provider_tick();
    settle_close(&mut app, &ctx);
    assert_eq!(app.session.documents().len(), 1);
    assert!(!app.session.active().unwrap().is_dirty());
}

#[test]
fn provider_free_browser_close_keeps_the_original_download_route() {
    for provider in ["absent", "default-off", "paused-unbound"] {
        let files = Arc::new(
            ScriptedFiles::answering([
                Picked::Downloaded("Save.deckcraft".into()),
                Picked::Downloaded("Save As.deckcraft".into()),
                Picked::Downloaded("Close.deckcraft".into()),
            ])
            .in_browser(),
        );
        let (mut app, host, ctx) = app_with_files(files.clone());
        match provider {
            "absent" => app.services.file_providers = None,
            "default-off" => app.services.file_providers = Some(Host::default()),
            _ => host.set_enabled(false).unwrap(),
        }
        app.save();
        settle_close(&mut app, &ctx);
        app.save_as_dialog("deckcraft");
        settle_close(&mut app, &ctx);
        assert_eq!(files.requests().len(), 2);
        assert!(app.session.active().unwrap().is_dirty(), "browser downloads do not create durable checkpoints");
        app.close_presentation();
        let mut harness = installed_harness(app, &ctx);
        harness.run_steps(3);
        click_save_answer(&harness);
        harness.run_steps(4);
        assert!(harness.state().session.documents().is_empty());
        assert_eq!(files.requests().len(), 3);
        assert!(!host.busy());
    }
}

#[test]
fn invalid_or_long_titles_get_a_bounded_suggestion_and_bound_names_are_preserved() {
    for save_as in [false, true] {
        let (mut app, host, ctx) = app();
        app.session.active_mut().unwrap().title = format!("/bad\\title\n{}", "界".repeat(300));
        choose_save(&mut app, save_as, "deckcraft");
        let events = host.take_events();
        let dialog = events.iter().find(|event| event.metadata["type"] == "saveDialog").unwrap();
        let name = dialog.metadata["name"].as_str().unwrap();
        assert!(crate::file_providers::valid_name(name));
        assert!(name.len() <= 255);
        assert!(name.ends_with(".deckcraft"));
    }
    let (mut app, host, ctx) = app();
    let (request, _) = save(&mut app, &host);
    host.result(request, "saved".into(), "resource".into()).unwrap();
    app.provider_tick();
    app.session.active_mut().unwrap().title = "/different/name".into();
    choose_save(&mut app, false, "pptx");
    let events = host.take_events();
    assert_eq!(events[0].metadata["name"], "Presentation.deckcraft");
}

#[test]
fn native_presentation_save_and_reopen_are_correlated_and_keep_local_recents_separate() {
    let (mut app, host, _ctx) = app();
    let count = app.session.active().unwrap().doc.slides.len();
    let (request, bytes) = save(&mut app, &host);
    assert!(app.session.active().unwrap().is_dirty());
    host.result(request, "saved".into(), "resource-one".into()).unwrap();
    app.provider_tick();
    assert!(!app.session.active().unwrap().is_dirty());
    assert!(app.ui.recent.is_empty());
    let open = host.request_open("resource-one").unwrap();
    host.open(open, "Presentation.deckcraft".into(), bytes).unwrap();
    app.provider_tick();
    assert_eq!(app.session.active().unwrap().doc.slides.len(), count);
    assert_eq!(app.session.documents().len(), 2);
    assert!(app.session.active().unwrap().path.is_none());
    assert!(app.ui.recent.is_empty());
}

#[test]
fn repaired_provider_open_preserves_the_copy_without_overwrite_authority() {
    let (mut app, host, _ctx) = app();
    let count = app.session.active().unwrap().doc.slides.len();
    let bytes = deckcraft_engine::cmd::file::save_bytes(&app.session.active().unwrap().doc, "deckcraft").unwrap();
    let connection = host.snapshot()["connectionId"].as_str().unwrap().to_string();
    let resource = Resource { id: "original".into(), name: "Example.deckcraft".into(), updated_at: String::new() };
    host.set_resources(&connection, vec![resource]).unwrap();
    let read = host.request_open("original").unwrap();
    host.take_events();
    host.open(read.clone(), "Example.deckcraft".into(), bytes).unwrap();

    // Supply a decoder's repair outcome using an ordinary, valid presentation.
    let Command::Open { request, name, bytes } = host.take_commands().pop().unwrap() else {
        panic!("expected the correlated open command");
    };
    let mut loaded = deckcraft_engine::cmd::file::loaded_file(&name, &bytes).unwrap();
    loaded.damaged.media.push("Missing picture".into());
    let token = app.session.stage_loaded(loaded);
    let result = app.run("file.adopt", json!({"path":name,"token":token})).unwrap();
    app.finish_provider_open(&host, &request, name, &result);

    let copy = app.session.active().unwrap();
    assert_eq!(app.session.documents().len(), 2);
    assert_eq!(copy.doc.slides.len(), count);
    assert!(copy.path.is_none() && copy.title.ends_with("(Repaired)"));
    assert!(!host.bound(copy.uid));
    let events = host.take_events();
    assert_eq!(events.len(), 1);
    let opened = &events[0].metadata;
    assert_eq!(opened["type"], "opened");
    assert_eq!(opened["requestId"], read);
    assert_eq!(opened["resourceId"], "original");
    assert_eq!(opened["connectionId"], connection);
    assert_eq!(opened["documentId"], copy.uid.to_string());
    assert_eq!(opened["repaired"], true);
    assert!(!host.busy());

    choose_save(&mut app, false, "deckcraft");
    let dialog = host.take_events().pop().unwrap().metadata;
    assert_eq!(dialog["name"], "Example (Repaired).deckcraft");
    assert!(dialog["resourceId"].is_null());
    host.resolve_dialog(dialog["requestId"].as_str().unwrap(), "provider", "").unwrap();
    app.provider_tick();
    let save = host.take_events().pop().unwrap().metadata;
    assert_eq!(save["type"], "save");
    assert!(save["resourceId"].is_null());
    assert_eq!(host.snapshot()["resources"][0]["name"], "Example.deckcraft");
}

#[test]
fn resolving_a_provider_save_encodes_committed_notes_on_their_own_slide() {
    for extension in ["deckcraft", "pptx"] {
        let (mut app, host, _ctx) = app();
        edit_notes(&mut app, 0, "Original notes");
        let document = app.session.active().unwrap().uid;
        let selected = app.session.active().unwrap().selection.slide;
        assert_ne!(selected, 0, "notes belong to a slide other than the current selection");
        choose_save(&mut app, false, extension);
        let request = pending_quit_request(&host, document);
        edit_notes(&mut app, 0, "Notes typed while choosing storage");

        let name = format!("Notes.{extension}");
        host.resolve_dialog(&request, "provider", &name).unwrap();
        app.provider_tick();
        let event = host.take_events().into_iter().find(|event| event.metadata["type"] == "save").unwrap();
        let restored = deckcraft_engine::cmd::file::open_presentation(&name, &event.bytes.unwrap()).unwrap();
        assert_eq!(restored.slides[0].notes.text(), "Notes typed while choosing storage");
        assert!(restored.slides[selected].notes.text().is_empty());
        assert_eq!(app.session.active().unwrap().uid, document);
        assert_eq!(app.session.active().unwrap().selection.slide, selected);

        edit_notes(&mut app, 0, "Newer notes after capture");
        host.result(request, "saved".into(), "resource-one".into()).unwrap();
        app.provider_tick();
        let doc = app.session.active().unwrap();
        assert!(doc.is_dirty());
        assert_eq!(host.snapshot()["documents"][0]["dirty"], true);
        assert_eq!(doc.doc.slides[0].notes.text(), "Newer notes after capture");
    }
}

#[test]
fn an_invalid_notes_target_and_a_closed_save_target_cannot_retarget_the_active_document() {
    let (mut app, host, _ctx) = app();
    let document = app.session.active().unwrap().uid;
    choose_save(&mut app, false, "deckcraft");
    let request = pending_quit_request(&host, document);
    app.session.execute("file.new", &json!({})).unwrap();
    let active = app.session.active().unwrap().uid;
    edit_notes(&mut app, 0, "Keep this presentation's notes");
    let current = app.session.active().unwrap().doc.clone();
    assert!(app.run("slide.notes", json!({"index": usize::MAX, "text": "Do not retarget"})).is_err());
    app.session.close_document(0);

    host.resolve_dialog(&request, "provider", "Notes.deckcraft").unwrap();
    app.provider_tick();
    let events = host.take_events();
    assert!(events.iter().any(|event| event.metadata["type"] == "saveFailed" && event.metadata["requestId"] == request));
    assert!(!events.iter().any(|event| event.metadata["type"] == "save"));
    assert!(host.result(request, "saved".into(), "resource-one".into()).is_err());
    let doc = app.session.active().unwrap();
    assert_eq!(doc.uid, active);
    assert!(Arc::ptr_eq(&doc.doc, &current));
    assert_eq!(doc.doc.slides[0].notes.text(), "Keep this presentation's notes");
    assert!(!host.bound(document) && !host.busy());
}

#[test]
fn saving_an_inactive_presentation_preserves_the_active_presentations_notes() {
    let (mut app, host, _ctx) = app();
    edit_notes(&mut app, 0, "Notes belonging to the saved presentation");
    let document = app.session.active().unwrap().uid;
    choose_save(&mut app, false, "deckcraft");
    let request = pending_quit_request(&host, document);
    app.session.execute("file.new", &json!({})).unwrap();
    let active = app.session.active().unwrap().uid;
    edit_notes(&mut app, 0, "Unrelated active presentation notes");
    let current = app.session.active().unwrap().doc.clone();
    host.resolve_dialog(&request, "provider", "Inactive.deckcraft").unwrap();
    app.provider_tick();
    let event = host.take_events().into_iter().find(|event| event.metadata["type"] == "save").unwrap();
    assert_eq!(event.metadata["documentId"], document.to_string());
    let restored = deckcraft_engine::cmd::file::open_presentation("Inactive.deckcraft", &event.bytes.unwrap()).unwrap();
    assert_eq!(restored.slides[0].notes.text(), "Notes belonging to the saved presentation");
    let doc = app.session.active().unwrap();
    assert_eq!(doc.uid, active);
    assert!(Arc::ptr_eq(&doc.doc, &current));
    assert_eq!(doc.doc.slides[0].notes.text(), "Unrelated active presentation notes");
}

#[test]
fn old_capture_ack_does_not_clean_a_newer_presentation_revision() {
    let (mut app, host, _ctx) = app();
    let (request, _) = save(&mut app, &host);
    app.session.execute("slide.new", &json!({})).unwrap();
    host.result(request, "saved".into(), "resource-one".into()).unwrap();
    app.provider_tick();
    assert!(app.session.active().unwrap().is_dirty());
}

#[test]
fn older_ack_cannot_clean_an_alias_after_another_tab_overwrites_its_resource() {
    let (mut app, host, _ctx) = app();
    let (request, bytes) = save(&mut app, &host);
    host.result(request, "saved".into(), "shared".into()).unwrap();
    app.provider_tick();
    let read = host.request_open("shared").unwrap();
    host.open(read, "Presentation.deckcraft".into(), bytes).unwrap();
    app.provider_tick();
    assert_eq!(app.session.documents().len(), 2);
    app.session.set_active(0);
    app.session.execute("slide.new", &json!({})).unwrap();
    let (old, _) = save(&mut app, &host);
    app.session.set_active(1);
    app.session.execute("slide.new", &json!({})).unwrap();
    let (new, _) = save(&mut app, &host);
    host.result(new, "saved".into(), "shared".into()).unwrap();
    app.provider_tick();
    host.result(old, "saved".into(), "shared".into()).unwrap();
    app.provider_tick();
    assert!(app.session.documents()[0].is_dirty());
}

#[test]
fn a_durable_write_invalidates_open_aliases_after_the_source_tab_closes() {
    let (mut app, host, _ctx) = app();
    let source = app.session.active().unwrap().uid;
    let (request, bytes) = save(&mut app, &host);
    host.result(request, "saved".into(), "shared".into()).unwrap();
    app.provider_tick();
    let read = host.request_open("shared").unwrap();
    host.open(read, "Presentation.deckcraft".into(), bytes).unwrap();
    app.provider_tick();
    let alias = app.session.active().unwrap().uid;
    assert!(host.bound(alias) && !app.session.active().unwrap().is_dirty());

    let connection = host.snapshot()["connectionId"].as_str().unwrap().to_string();
    let resource = Resource { id: "shared".into(), name: "Presentation.deckcraft".into(), updated_at: "Prior version".into() };
    host.set_resources(&connection, vec![resource]).unwrap();
    app.session.set_active(0);
    app.session.execute("slide.new", &json!({})).unwrap();
    let (request, _) = save(&mut app, &host);
    app.session.close_document(0);
    app.provider_tick();
    assert!(host.pending_for(source) && !host.bound(source));
    assert_eq!(host.snapshot()["resources"][0]["updatedAt"], "Prior version");

    host.result(request, "saved".into(), "shared".into()).unwrap();
    app.provider_tick();
    let state = app.session.active().unwrap();
    assert_eq!(state.uid, alias);
    assert!(state.is_dirty());
    assert!(!host.bound(source) && !host.bound(alias));
    assert_eq!(host.snapshot()["resources"][0]["id"], "shared");
    assert_eq!(host.snapshot()["resources"][0]["name"], "Presentation.deckcraft");
    assert_eq!(host.snapshot()["resources"][0]["updatedAt"], "");
    assert!(!host.busy());
}

#[test]
fn linked_media_without_bytes_cannot_be_reported_as_a_complete_provider_save() {
    let (mut app, host, _ctx) = app();
    let state = app.session.active_mut().unwrap();
    let presentation = std::sync::Arc::make_mut(&mut state.doc);
    let id = presentation.add_media("linked.wav", "audio/wav", vec![]).unwrap();
    presentation.media.iter_mut().find(|m| m.id == id).unwrap().link = Some("/unavailable/linked.wav".into());
    choose_save(&mut app, false, "deckcraft");
    let events = host.take_events();
    let request = events[0].metadata["requestId"].as_str().unwrap();
    host.resolve_dialog(request, "provider", "Presentation.deckcraft").unwrap();
    app.provider_tick();
    let events = host.take_events();
    assert!(events.iter().any(|event| event.metadata["type"] == "saveFailed"));
    assert!(!events.iter().any(|event| event.metadata["type"] == "save"));
    assert!(app.session.active().unwrap().is_dirty());
    assert!(!host.busy());
}

#[test]
fn delivery_failure_consumes_the_exact_save_and_close_without_acknowledging_later_edits() {
    let (mut app, host, ctx) = app();
    let document = app.session.active().unwrap().uid;
    let revision = app.session.active().unwrap().revision;
    let checkpoint = app.session.active().unwrap().saved_doc.clone();
    let request = close_choice(&mut app, &ctx, &host);
    assert_eq!(app.provider_close.as_ref().unwrap().request, request);
    host.resolve_dialog(&request, "provider", "Synthetic.deckcraft").unwrap();
    app.provider_tick();
    assert!(host.publish_events_with(
        |metadata, bytes| {
            assert_eq!(metadata["type"], "save");
            assert_eq!(metadata["requestId"], request);
            assert_eq!(metadata["documentId"], document.to_string());
            assert!(bytes.is_some_and(|bytes| !bytes.is_empty()));
            Err("synthetic recoverable payload-copy exception")
        },
        |_| {},
    ));
    assert!(host.pending_for(document), "the application still owns the queued failure result");
    app.provider_tick();
    let state = app.session.active().unwrap();
    assert_eq!((state.uid, state.revision), (document, revision));
    assert!(state.is_dirty());
    assert!(std::sync::Arc::ptr_eq(&state.saved_doc, &checkpoint));
    assert!(app.provider_close.is_none(), "failure carries the exact request needed to cancel deferred close");
    assert!(!host.busy() && !host.bound(document));
    assert!(host.result(request, "saved".into(), "late".into()).is_err());
    assert!(app.fresh_status().unwrap().contains("Provider save failed"));
    settle_close(&mut app, &ctx);

    app.save();
    assert!(app.provider_close.is_none(), "an ordinary retry does not inherit the cancelled close");
    let dialog = host.take_events().into_iter().find(|event| event.metadata["type"] == "saveDialog").unwrap();
    let retry = dialog.metadata["requestId"].as_str().unwrap().to_string();
    host.resolve_dialog(&retry, "provider", "Synthetic.deckcraft").unwrap();
    app.provider_tick();
    assert!(!host.publish_events_with(
        |metadata, bytes| {
            assert_eq!(metadata["requestId"], retry);
            assert!(bytes.is_some_and(|bytes| !bytes.is_empty()));
            Ok::<(), &str>(())
        },
        |error| panic!("unexpected delivery error: {error}"),
    ));
    assert!(host.pending_for(document) && app.session.active().unwrap().is_dirty());
    app.session.execute("slide.new", &json!({})).unwrap();
    let edited_revision = app.session.active().unwrap().revision;
    host.result(retry, "saved".into(), "one".into()).unwrap();
    app.provider_tick();
    let state = app.session.active().unwrap();
    assert_eq!((state.uid, state.revision), (document, edited_revision));
    assert!(state.is_dirty() && std::sync::Arc::ptr_eq(&state.saved_doc, &checkpoint));
    assert!(host.bound(document) && !host.busy());
}
