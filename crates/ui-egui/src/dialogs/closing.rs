//! Coordinates document save questions with the root window's close decision.

use std::sync::Arc;

use craft::quit::{CloseAnswer, CloseGuard, CloseScope, GuardStep};
use craft::ui::dialog::{DialogHost, DialogId, StackDialog, UnsavedChangesDialog};
use craft::ui::runtime::windows::{WindowAction, WindowHost};
use deckcraft_model::Presentation;
use egui::{Context, ViewportId};
use serde_json::json;

use crate::SlideApp;
use crate::app::files::SaveOutcome;

/// Opens the guard's current document question, if one is needed: Quit asks about every unsaved presentation, Close
/// about the active one.
pub(crate) fn open(app: &mut SlideApp, ctx: &Context, host: &mut DialogHost, scope: CloseScope) -> Result<Option<DialogId>, String> {
    // A typed description belongs to the document before Quit or Close checks whether it is dirty.
    crate::panels::flush_alt_text(app);
    // Quit saves any open take before the guard clears the show; Close only finalizes a take
    // owned by the active deck, so an unrelated presentation's recording is neither committed nor
    // able to block this close. A retryable refusal keeps the take and reports the error.
    let active_uid = app.session.active().map(|d| d.uid);
    if let Some((destination, _)) = app.session.screen.destination()
        && (matches!(scope, CloseScope::Quit) || Some(destination) == active_uid)
    {
        return Err("Wait for the screen recording to finish before closing this presentation".into());
    }
    let owns_show = app.show.as_ref().is_some_and(|show| show.doc_uid.is_none_or(|uid| Some(uid) == active_uid));
    if matches!(scope, CloseScope::Quit) || owns_show {
        app.finish_take_for_close()?;
    }
    let uids = match scope {
        CloseScope::Close => app.session.active().filter(|doc| doc.is_dirty()).map(|doc| doc.uid).into_iter().collect(),
        _ => app.session.documents().iter().filter(|doc| doc.is_dirty()).map(|doc| doc.uid).collect(),
    };
    app.start_closing(scope, uids);
    pump(app, ctx, host);
    Ok(host.get::<UnsavedChangesDialog>().map(StackDialog::id))
}

/// Advances closing from consumed dialog answers and terminal save completions.
pub(crate) fn pump(app: &mut SlideApp, ctx: &Context, host: &mut DialogHost) {
    let answer = host.take::<UnsavedChangesDialog>();
    let Some(mut closing) = app.dialogs.closing.take() else { return };
    if closing.asked && closing.guard.is_finished() {
        app.dialogs.closing = Some(closing);
        return;
    }
    let mut step = if closing.pending_uid.is_some() {
        let Some(step) = completion_step(app, &mut closing) else {
            app.dialogs.closing = Some(closing);
            return;
        };
        step
    } else if closing.asked {
        let Some(answer) = answer else {
            app.dialogs.closing = Some(closing);
            return;
        };
        closing.asked = false;
        match answer.ok() {
            Some(answer) if answer.apply_to_all => closing.guard.answer_all(answer.answer),
            Some(answer) => closing.guard.answer(answer.answer),
            None => closing.guard.answer(CloseAnswer::Cancel),
        }
    } else {
        closing.guard.current().copied().map_or(GuardStep::Finished, GuardStep::Ask)
    };

    loop {
        step = match step {
            GuardStep::Save(uid) => {
                closing.pending_uid = Some(uid);
                closing.pending_snapshot = live_snapshot(app, uid);
                app.dialogs.closing = Some(closing);
                let outcome = app.save_document(uid);
                app.save_settled(uid, outcome);
                let Some(mut waiting) = app.dialogs.closing.take() else { return };
                let next = completion_step(app, &mut waiting);
                closing = waiting;
                let Some(next) = next else { break };
                next
            }
            GuardStep::Discard(uid) => {
                if closing.scope != CloseScope::Close {
                    // Recovery stays until the Quit commits: a later Cancel keeps this presentation open.
                    if let Some(doc) = live_snapshot(app, uid) {
                        closing.answered.push(Answered { uid, doc, discard: true });
                    }
                    closing.guard.discarded()
                } else if let Err(reason) = close_document(app, uid) {
                    app.set_status(reason);
                    closing.guard.save_failed()
                } else {
                    closing.guard.discarded()
                }
            }
            GuardStep::Ask(uid) => {
                let Some(doc) = app.session.documents().iter().find(|doc| doc.uid == uid) else {
                    // An independently closed UID must never redirect the decision to another tab.
                    step = GuardStep::Discard(uid);
                    continue;
                };
                let mut prompt = UnsavedChangesDialog::new(closing.scope, doc.title())
                    .document_wording(true)
                    .remaining(closing.guard.remaining())
                    .note(tl!("Your changes will be lost if you don't save them."));
                if let Some(reason) = closing.reason.take() {
                    prompt = prompt.reason(reason);
                }
                host.open(prompt);
                closing.asked = true;
                break;
            }
            GuardStep::Cancelled => return,
            GuardStep::Finished => {
                if closing.scope != CloseScope::Quit {
                    return;
                }
                // A presentation changed while the questions were open (a script, another window) gets its own
                // question; one still in the state it was answered for is not asked again.
                let unanswered: Vec<u64> = app
                    .session
                    .documents()
                    .iter()
                    .filter(|doc| doc.is_dirty() && !closing.answered.iter().any(|a| a.uid == doc.uid && Arc::ptr_eq(&a.doc, &doc.doc)))
                    .map(|doc| doc.uid)
                    .collect();
                if !unanswered.is_empty() {
                    closing.guard = CloseGuard::new(CloseScope::Quit, unanswered);
                    step = closing.guard.current().copied().map_or(GuardStep::Finished, GuardStep::Ask);
                    continue;
                }
                if app.session.recovery_dir.is_some() {
                    for uid in closing.answered.iter().filter(|a| a.discard).map(|a| a.uid) {
                        if let Err(error) = app.session.execute("file.recovery.discard", &json!({"uid": uid})) {
                            app.set_status(error.to_string());
                        }
                    }
                }
                // Retain permission after issuing Close, without issuing it again next pass.
                closing.asked = true;
                app.dialogs.closing = Some(closing);
                WindowHost::of(ctx).act(ViewportId::ROOT, WindowAction::Close);
                return;
            }
        };
    }
    app.dialogs.closing = Some(closing);
}

/// The guard and the outstanding prompt or save that may advance it.
pub(crate) struct Closing {
    guard: CloseGuard<u64>,
    scope: CloseScope,
    asked: bool,
    pending_uid: Option<u64>,
    /// The document state the pending save serialized: its outcome covers that state, not a later edit.
    pending_snapshot: Option<Arc<Presentation>>,
    completion: Option<(u64, SaveOutcome)>,
    reason: Option<String>,
    /// Quit's settled answers, each for the document state it was given for.
    answered: Vec<Answered>,
}

/// A Quit answer that lets a document close while it stays in the answered state.
struct Answered {
    uid: u64,
    doc: Arc<Presentation>,
    /// Don't Save: its recovery files go when the Quit commits.
    discard: bool,
}

impl SlideApp {
    /// Starts closing the named documents without entering the dialog host's lock.
    pub(crate) fn start_closing(&mut self, scope: CloseScope, uids: Vec<u64>) {
        // A live question or file ticket belongs to its guard until it settles.
        if self.dialogs.closing.as_ref().is_some_and(|closing| !closing.guard.is_finished()) {
            return;
        }
        // A Close of one deck must leave a Show owned by another presentation running; Quit or
        // an owning Close tears the show down.
        let active_uid = self.session.active().map(|d| d.uid);
        let clear_show =
            !matches!(scope, CloseScope::Close) || self.show.as_ref().is_some_and(|show| show.doc_uid.is_none_or(|uid| Some(uid) == active_uid));
        if clear_show {
            self.show = None;
        }
        self.dialogs.closing = Some(Closing {
            guard: CloseGuard::new(scope, uids),
            scope,
            asked: false,
            pending_uid: None,
            pending_snapshot: None,
            completion: None,
            reason: None,
            answered: Vec::new(),
        });
    }

    /// Automation's explicit discard decision: records the current dirty document states as
    /// answered (Don't Save) so the Quit guard completes without a prompt, while a document
    /// changed after this approval still needs its own answer.
    pub(crate) fn approve_quit_discard(&mut self) {
        let dirty: Vec<(u64, Arc<Presentation>)> =
            self.session.documents().iter().filter(|doc| doc.is_dirty()).map(|doc| (doc.uid, Arc::clone(&doc.doc))).collect();
        let Some(closing) = self.dialogs.closing.as_mut() else { return };
        if closing.scope != CloseScope::Quit || !closing.guard.is_finished() {
            return;
        }
        for (uid, doc) in dirty {
            if !closing.answered.iter().any(|a| a.uid == uid) {
                closing.answered.push(Answered { uid, doc, discard: true });
            }
        }
    }

    /// Whether clean documents or a completed, uncancelled Quit guard allow the window to close.
    /// The approval covers the document states it was given for: a document changed since its
    /// answer (a recording inserted after a Stop held the close) needs its own question.
    pub(crate) fn quit_allowed(&self) -> bool {
        if !self.session.documents().iter().any(|doc| doc.is_dirty()) {
            return true;
        }
        let Some(closing) = self.dialogs.closing.as_ref() else { return false };
        closing.scope == CloseScope::Quit
            && closing.guard.is_finished()
            && !closing.guard.is_cancelled()
            && self
                .session
                .documents()
                .iter()
                .filter(|doc| doc.is_dirty())
                .all(|doc| closing.answered.iter().any(|a| a.uid == doc.uid && Arc::ptr_eq(&a.doc, &doc.doc)))
    }
}

impl Closing {
    /// Whether the guard finished asking; its approval may no longer cover a document edited
    /// since it was given.
    pub(crate) fn is_finished(&self) -> bool {
        self.guard.is_finished()
    }

    /// Records the matching save's terminal outcome once for the closing pump.
    pub(crate) fn settle(&mut self, uid: u64, outcome: SaveOutcome) {
        if self.pending_uid == Some(uid) && self.completion.is_none() && !matches!(outcome, SaveOutcome::Pending) {
            self.completion = Some((uid, outcome));
        }
    }
}

fn completion_step(app: &mut SlideApp, closing: &mut Closing) -> Option<GuardStep<u64>> {
    let (uid, outcome) = closing.completion.take()?;
    closing.pending_uid = None;
    let snapshot = closing.pending_snapshot.take();
    Some(match outcome {
        SaveOutcome::Saved | SaveOutcome::Downloaded => {
            let live = live_snapshot(app, uid);
            if live.as_ref().is_some_and(|live| snapshot.as_ref().is_none_or(|snapshot| !Arc::ptr_eq(live, snapshot))) {
                // The file or download holds the serialized snapshot; a later edit still needs an answer.
                closing.guard.retry_after_failure()
            } else if closing.scope == CloseScope::Close {
                match close_document(app, uid) {
                    Ok(()) => closing.guard.saved(),
                    Err(reason) => {
                        closing.reason = Some(reason);
                        closing.guard.retry_after_failure()
                    }
                }
            } else {
                if let Some(doc) = live {
                    closing.answered.push(Answered { uid, doc, discard: false });
                }
                closing.guard.saved()
            }
        }
        SaveOutcome::Failed(reason) => {
            closing.reason = Some(reason);
            closing.guard.retry_after_failure()
        }
        SaveOutcome::Cancelled => closing.guard.save_failed(),
        SaveOutcome::Pending => return None,
    })
}

/// The document's current state, absent once it is closed.
fn live_snapshot(app: &SlideApp, uid: u64) -> Option<Arc<Presentation>> {
    app.session.documents().iter().find(|doc| doc.uid == uid).map(|doc| doc.doc.clone())
}

fn close_document(app: &mut SlideApp, uid: u64) -> Result<(), String> {
    let Some(index) = app.session.documents().iter().position(|doc| doc.uid == uid) else { return Ok(()) };
    let previous = app.session.active().map(|doc| doc.uid);
    app.session.execute("window.next", &json!({"index": index})).map_err(|error| error.to_string())?;
    let result = app.session.execute("file.close", &json!({})).map(|_| ()).map_err(|error| error.to_string());
    if let Some(index) = app.session.documents().iter().position(|doc| Some(doc.uid) == previous) {
        app.session.execute("window.next", &json!({"index": index})).map_err(|error| error.to_string())?;
    }
    result
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft::ui::shell::embed::CloseDecision;
    use deckcraft_engine::Session;

    use super::*;
    use crate::Services;
    use crate::test_harness::harness;

    /// Answers the open prompt through the host's programmatic answer, `None` being Cancel.
    fn answer(h: &egui_kittest::Harness<'static, SlideApp>, answer: Option<CloseAnswer>) {
        let dialogs = craft::ui::shell::WindowDialogs::of(&h.ctx, &craft::ui::runtime::env::WindowKey::main());
        dialogs.with(|host| match answer {
            Some(answer) => {
                let id = host.stack().top().expect("a prompt is open");
                host.get_dyn_mut(id).and_then(|dialog| dialog.downcast_mut::<UnsavedChangesDialog>()).expect("the prompt").set_answer(answer);
                assert!(host.confirm::<UnsavedChangesDialog>(&h.ctx));
            }
            None => assert!(host.cancel::<UnsavedChangesDialog>(&h.ctx)),
        });
    }

    #[test]
    fn a_quit_asks_for_each_unsaved_document_and_lets_the_window_close_only_after_the_last_answer() {
        let mut session = Session::new();
        for title in ["First", "Second"] {
            session.execute("file.new", &json!({})).unwrap();
            session.execute("file.properties", &json!({"title": title})).unwrap();
        }
        let uids: Vec<_> = session.documents().iter().map(|doc| doc.uid).collect();
        let mut h = harness(session, Services::default());
        h.ctx.on_begin_pass(
            "closing answer replay",
            Arc::new(|ui| {
                if ui.ctx().current_pass_index() == 0 {
                    ui.ctx().request_discard("exercise closing across both passes");
                }
            }),
        );
        h.state_mut().start_closing(CloseScope::Quit, uids.clone());
        h.run_steps(4);
        assert!(!h.state().quit_allowed());
        assert_eq!(h.state_mut().close_decision(), CloseDecision::Hold);
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(!h.state().quit_allowed());
        assert_eq!(h.state().dialogs.closing.as_ref().unwrap().guard.current(), uids.last());
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some());
        answer(&h, None);
        h.run_steps(4);
        assert!(!h.state().quit_allowed());
        assert!(h.state().dialogs.closing.is_none());
        assert!(crate::dialogs::top_dialog(&h.ctx).is_none());
        assert_eq!(h.state().session.documents().iter().map(|doc| doc.uid).collect::<Vec<_>>(), uids);

        h.state_mut().start_closing(CloseScope::Quit, uids);
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(!h.state().quit_allowed());
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(h.state().quit_allowed());
        assert!(crate::dialogs::top_dialog(&h.ctx).is_none());
        assert_eq!(h.state_mut().close_decision(), CloseDecision::Close);
    }

    fn two_unsaved() -> (Session, Vec<u64>) {
        let mut session = Session::new();
        for title in ["First", "Second"] {
            session.execute("file.new", &json!({})).unwrap();
            session.execute("file.properties", &json!({"title": title})).unwrap();
        }
        let uids = session.documents().iter().map(|doc| doc.uid).collect();
        (session, uids)
    }

    /// The bug this prevents: Don't Save for the first presentation deleted its recovery files at once, so a Cancel
    /// for the second left it open with nothing to recover after a crash.
    #[test]
    fn a_cancelled_quit_keeps_the_recovery_of_a_presentation_answered_dont_save() {
        let (mut session, uids) = two_unsaved();
        let dir = std::env::temp_dir().join(format!("deckcraft-closing-recovery-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        session.recovery_dir = Some(dir.clone());
        deckcraft_engine::recovery::save(&session, &dir).unwrap();
        let recoverable = || deckcraft_engine::recovery::list(&dir).into_iter().map(|(uid, _)| uid).collect::<Vec<_>>();
        let mut h = harness(session, Services::default());
        h.state_mut().start_closing(CloseScope::Quit, uids.clone());
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        answer(&h, None);
        h.run_steps(4);
        assert!(recoverable().contains(&uids[0]), "the Quit was cancelled, so the presentation stays recoverable");

        h.state_mut().start_closing(CloseScope::Quit, uids.clone());
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(h.state().quit_allowed());
        assert!(!uids.iter().any(|uid| recoverable().contains(uid)), "a Quit that goes through discards what was not saved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The bug this prevents: a presentation changed by a script while Quit's question about another one was open
    /// closed with its changes, never asked about.
    #[test]
    fn a_presentation_changed_during_quit_is_asked_about() {
        let (mut session, uids) = two_unsaved();
        let second = session.documents()[1].doc.clone();
        deckcraft_engine::cmd::file::mark_saved_snapshot(&mut session, uids[1], second, None).unwrap();
        session.set_active(1);
        let mut h = harness(session, Services::default());
        h.state_mut().start_closing(CloseScope::Quit, vec![uids[0]]);
        h.run_steps(4);
        h.state_mut().session.execute("file.properties", &json!({"title": "Changed"})).unwrap();
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(!h.state().quit_allowed(), "the changed presentation has not been answered for");
        assert_eq!(h.state().dialogs.closing.as_ref().unwrap().guard.current(), Some(&uids[1]));
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(h.state().quit_allowed(), "the first answer still holds for the unchanged presentation");
    }

    /// The bug this prevents: Save in the Close question on the web closed the presentation when its download
    /// finished, losing an edit made while the download was pending.
    #[test]
    fn a_download_does_not_close_a_presentation_edited_after_it_started() {
        let files = Arc::new(craft::host::ScriptedFiles::held().in_browser());
        let installed = files.clone();
        let mut h = crate::test_harness::harness_with(Session::with_new(), Services::default(), egui_kittest::Harness::builder(), move |platform| {
            platform.host = platform.host.with_files(installed)
        });
        h.state_mut().session.execute("slide.new", &json!({})).unwrap();
        let uid = h.state().session.active().unwrap().uid;
        h.state_mut().start_closing(CloseScope::Close, vec![uid]);
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::Save));
        h.run_steps(4);
        let ticket = h.state().pending_files.last().expect("the download waits").ticket;
        h.state_mut().session.execute("slide.new", &json!({})).unwrap();
        files.answer_to(ticket, craft::host::Picked::Downloaded("Presentation.deckcraft".into()));
        h.run_steps(4);
        assert!(h.state().session.documents().iter().any(|doc| doc.uid == uid), "the later edit keeps the presentation open");
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "the later edit is asked about");
    }

    /// The `close` dialog key asks about the active presentation alone, and only when it has unsaved changes.
    #[test]
    fn the_close_key_asks_about_the_active_unsaved_presentation() {
        let mut session = Session::new();
        for title in ["First", "Second"] {
            session.execute("file.new", &json!({})).unwrap();
            session.execute("file.properties", &json!({"title": title})).unwrap();
        }
        let mut h = harness(session, Services::default());
        h.run_steps(2);
        let ctx = h.ctx.clone();
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.open", &json!({"id": "close"})).expect("a dialog method").unwrap();
        h.run_steps(4);
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "an unsaved presentation is asked about");
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert_eq!(h.state().session.documents().len(), 1, "Don't Save closes the active presentation and keeps the other");
        assert!(!h.state().quit_allowed(), "the other presentation still has its changes");

        let mut h = harness(Session::with_new(), Services::default());
        h.run_steps(2);
        let ctx = h.ctx.clone();
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.open", &json!({"id": "close"})).expect("a dialog method").unwrap();
        h.run_steps(4);
        assert!(crate::dialogs::top_dialog(&h.ctx).is_none(), "a presentation without changes needs no question");
    }

    /// A description typed into the Alt Text field belongs to the document before Quit checks
    /// whether it is dirty: opening Quit commits the draft and asks about the document holding it.
    #[test]
    fn a_quit_flushes_a_typed_alt_text_draft_and_asks_about_its_document() {
        let mut s = Session::with_new();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let shape = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 200, 80], "text": "Box"})).unwrap()["id"].as_u64().unwrap();
        let id = deckcraft_model::ShapeId(u32::try_from(shape).unwrap());
        s.execute("edit.select", &json!({"ids": [shape]})).unwrap();
        let doc = s.active().unwrap().doc.clone();
        let uid = s.active().unwrap().uid;
        let slide = doc.slides[0].id;
        let base = s.active().unwrap().shape(id).unwrap().descr.clone();
        let mut h = harness(s, Services::default());
        h.state_mut().ui.pane = Some("altText".into());
        h.run_steps(2);
        {
            let st = h.state_mut().session.active_mut().unwrap();
            st.saved_doc = st.doc.clone();
        }
        assert!(!h.state().session.active().unwrap().is_dirty(), "the document itself is clean");
        h.state_mut().ui.alt_text_draft = Some(crate::state::AltTextDraft {
            uid,
            shape: u32::try_from(shape).unwrap(),
            target: crate::state::AltTextTree::Slides,
            slide: Some(slide),
            base,
            text: "Typed description".into(),
        });
        let ctx = h.ctx.clone();
        crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.open", &json!({"id": "quit"})).expect("a dialog method").unwrap();
        h.state_mut().ui.pane = None;
        h.run_steps(2);
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "the flushed document is asked about before Quit");
        assert_eq!(
            h.state().session.active().unwrap().shape(id).unwrap().descr,
            "Typed description",
            "the typed draft was committed before the dirty check"
        );
        assert!(h.state().ui.alt_text_draft.is_none(), "the draft is consumed by the flush");
    }

    /// An edit after a completed Quit answer invalidates the approval: the document needs a fresh
    /// question instead of closing with the change, and a new close request asks again.
    #[test]
    fn an_edit_after_a_quit_answer_invalidates_the_approval() {
        let mut session = Session::with_new();
        session.execute("file.properties", &json!({"title": "First"})).unwrap();
        let uid = session.active().unwrap().uid;
        let mut h = harness(session, Services::default());
        h.state_mut().start_closing(CloseScope::Quit, vec![uid]);
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(h.state().quit_allowed(), "the completed answer allows the window to close");
        h.state_mut().session.execute("file.properties", &json!({"title": "Changed after the answer"})).unwrap();
        assert!(!h.state().quit_allowed(), "a document changed after its answer needs a new answer");
        assert_eq!(h.state_mut().close_decision(), CloseDecision::Hold, "the changed document holds the close");
        h.run_steps(4);
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "the changed document is asked about again");
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(h.state().quit_allowed(), "a fresh answer for the changed document allows the close");
    }
}
