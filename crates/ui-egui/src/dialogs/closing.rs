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
    if app.dialogs.closing.as_ref().is_some_and(|closing| !closing.guard.is_finished()) {
        return Ok(host.get::<UnsavedChangesDialog>().map(StackDialog::id));
    }
    // The automation dialog path reaches this opener without the local close paths' flush: a
    // focused Record notes or Alt Text draft must reach the document before the show is settled
    // or dropped, or Cancel cannot restore it.
    crate::show::record::flush_record_notes(app);
    crate::panels::flush_alt_text(app);
    let owner = app
        .show
        .as_ref()
        .filter(|show| show.has_unsaved_take())
        .and_then(|show| (show.doc_uid != 0).then_some(show.doc_uid).or_else(|| app.session.active().map(|doc| doc.uid)));
    let check_owner = match scope {
        CloseScope::Close => {
            let active = app.session.active().map(|doc| doc.uid);
            owner.filter(|uid| Some(*uid) == active)
        }
        _ => owner,
    };
    if let Some(owner) = check_owner {
        crate::control::check_document_save_path(app, owner)?;
    }
    let settle = match scope {
        CloseScope::Close => app.commit_take_before_save(app.session.active().map(|doc| doc.uid)),
        _ => app.commit_take_before_save(None),
    };
    settle?;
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
                closing.pending_snapshot = None;
                app.dialogs.closing = Some(closing);
                let outcome = app.save_document(uid);
                let current = match outcome {
                    SaveOutcome::Pending => app.pending_save_snapshot(uid).or_else(|| live_snapshot(app, uid)),
                    _ => live_snapshot(app, uid),
                };
                if let Some(closing) = app.dialogs.closing.as_mut()
                    && closing.pending_uid == Some(uid)
                {
                    closing.pending_snapshot = current;
                }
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
                        closing.answered.push(Answered { uid, doc, discard: true, take: take_instance_for(app, uid) });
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
    /// The staged take that existed when this answer was given, so a successor take is not
    /// discarded by an earlier answer.
    take: Option<u64>,
}

fn take_instance_for(app: &SlideApp, uid: u64) -> Option<u64> {
    app.show
        .as_ref()
        .filter(|show| {
            show.has_unsaved_take()
                && (show.doc_uid != 0 && show.doc_uid == uid || show.doc_uid == 0 && app.session.active().is_some_and(|d| d.uid == uid))
        })
        .map(|show| show.instance)
}

impl SlideApp {
    /// Starts closing the named documents without entering the dialog host's lock.
    pub(crate) fn start_closing(&mut self, scope: CloseScope, uids: Vec<u64>) {
        // A live question or file ticket belongs to its guard until it settles.
        if self.dialogs.closing.as_ref().is_some_and(|closing| !closing.guard.is_finished()) {
            return;
        }
        let drops_show = scope == CloseScope::Quit || self.show.as_ref().is_some_and(|show| show.doc_uid == 0 || uids.contains(&show.doc_uid));
        if drops_show {
            if self.show.as_ref().is_some_and(|show| show.mic_tried) {
                self.stop_mic();
            }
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

    /// Records automation's explicit no-prompt Quit as a discard answer for every dirty document.
    pub(crate) fn authorize_quit_discard(&mut self) {
        let answers: Vec<Answered> = self
            .session
            .documents()
            .iter()
            .filter(|doc| doc.is_dirty())
            .map(|doc| Answered { uid: doc.uid, doc: doc.doc.clone(), discard: true, take: take_instance_for(self, doc.uid) })
            .collect();
        if let Some(closing) = self.dialogs.closing.as_mut() {
            closing.answered = answers;
        }
    }

    /// Whether clean documents or a completed, uncancelled Quit guard allow the window to close.
    pub(crate) fn quit_allowed(&self) -> bool {
        let documents = self.session.documents();
        !documents.iter().any(|doc| doc.is_dirty())
            || self.dialogs.closing.as_ref().is_some_and(|closing| {
                closing.scope == CloseScope::Quit
                    && closing.guard.is_finished()
                    && !closing.guard.is_cancelled()
                    && closing.answered_dirty_documents(&documents.iter().collect::<Vec<_>>())
            })
    }
}

impl Closing {
    /// Whether the closing transaction still owns an unanswered close/quit prompt.
    pub(crate) fn in_progress(&self) -> bool {
        !self.guard.is_finished()
    }

    /// Whether this guard has finished and may be replaced by a new prompt.
    pub(crate) fn finished(&self) -> bool {
        self.guard.is_finished()
    }

    /// Whether the guard holds a completed, uncancelled Quit decision to discard `uid`.
    pub(crate) fn discarded_document(&self, uid: u64, take: Option<u64>) -> bool {
        self.scope == CloseScope::Quit
            && self.guard.is_finished()
            && !self.guard.is_cancelled()
            && self.answered.iter().any(|answer| answer.uid == uid && answer.discard && answer.take == take)
    }

    /// Whether every currently dirty document has an unchanged answer in this Quit guard.
    pub(crate) fn answered_dirty_documents(&self, documents: &[&deckcraft_engine::DocState]) -> bool {
        documents
            .iter()
            .filter(|doc| doc.is_dirty())
            .all(|doc| self.answered.iter().any(|answer| answer.uid == doc.uid && std::sync::Arc::ptr_eq(&answer.doc, &doc.doc)))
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
            let staged_take = app.show.as_ref().is_some_and(|show| show.has_unsaved_take() && (show.doc_uid == 0 || show.doc_uid == uid));
            if staged_take || live.as_ref().is_some_and(|live| snapshot.as_ref().is_none_or(|snapshot| !Arc::ptr_eq(live, snapshot))) {
                // The file or download holds the serialized snapshot; a later edit or staged take still needs an answer.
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
                    closing.answered.push(Answered { uid, doc, discard: false, take: None });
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
    if crate::control::show_take_on_document(app, uid) {
        return Err("a recording take is open; save or discard it locally before closing the presentation".into());
    }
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
    fn explicit_discard_authorizes_a_dirty_quit() {
        let mut session = Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let mut h = harness(session, Services::default());
        h.state_mut().start_closing(CloseScope::Quit, Vec::new());
        h.state_mut().authorize_quit_discard();
        assert!(h.state().quit_allowed(), "automation's explicit discard closes dirty documents");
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

    /// An older pending save finishing must not confirm that a staged take was saved.
    #[test]
    fn a_pending_save_does_not_confirm_a_staged_take_was_saved() {
        let files = Arc::new(craft::host::ScriptedFiles::held().in_browser());
        let installed = files.clone();
        let mut h = crate::test_harness::harness_with(Session::with_new(), Services::default(), egui_kittest::Harness::builder(), move |platform| {
            platform.host = platform.host.with_files(installed)
        });
        h.state_mut().session.execute("slide.new", &json!({})).unwrap();
        let uid = h.state().session.active().unwrap().uid;
        assert!(matches!(h.state_mut().save_document(uid), SaveOutcome::Pending), "the older save waits");
        let ticket = h.state().pending_files.last().expect("older save ticket").ticket;
        let doc = h.state().session.active().unwrap().doc.clone();
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.record = true;
        show.record_view.captured = true;
        h.state_mut().show = Some(show);
        h.state_mut().commit_take_before_save(Some(uid)).expect("take commits into the open deck");
        assert!(h.state().show.is_none(), "the take is now part of the document");
        h.state_mut().start_closing(CloseScope::Close, vec![uid]);
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::Save));
        h.run_steps(4);
        files.answer_to(ticket, craft::host::Picked::Downloaded("Presentation.deckcraft".into()));
        h.run_steps(4);
        assert!(h.state().session.documents().iter().any(|doc| doc.uid == uid), "the older save cannot close over a committed take");
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "the committed take still needs a fresh save");
    }

    /// File Close cannot settle a successor take under an existing Close prompt.
    #[test]
    fn file_close_does_not_settle_a_take_under_an_existing_prompt() {
        let mut h = harness(Session::with_new(), Services::default());
        h.state_mut().session.execute("slide.new", &json!({})).unwrap();
        let uid = h.state().session.active().unwrap().uid;
        let doc = h.state().session.active().unwrap().doc.clone();
        h.state_mut().start_closing(CloseScope::Close, vec![uid]);
        h.run_steps(4);
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "the first prompt owns the decision");
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        h.state_mut().show = Some(show);
        h.run_steps(2);
        h.state_mut().close_presentation();
        h.run_steps(2);
        assert!(h.state().show.is_some(), "File Close leaves the successor take staged");
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(h.state().session.documents().iter().any(|doc| doc.uid == uid), "the successor take keeps the document open");
        assert!(h.state().show.is_some(), "the successor take is not lost");
    }

    /// A second Close opener cannot settle a take under an existing unfinished guard.
    #[test]
    fn a_second_close_opener_does_not_settle_a_take_under_the_active_guard() {
        let mut h = harness(Session::with_new(), Services::default());
        h.state_mut().session.execute("slide.new", &json!({})).unwrap();
        let uid = h.state().session.active().unwrap().uid;
        let doc = h.state().session.active().unwrap().doc.clone();
        h.state_mut().start_closing(CloseScope::Close, vec![uid]);
        h.run_steps(4);
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "the first prompt owns the decision");
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        h.state_mut().show = Some(show);
        let ctx = h.ctx.clone();
        craft::ui::shell::WindowDialogs::of(&ctx, &craft::ui::runtime::env::WindowKey::main()).with(|host| {
            super::open(h.state_mut(), &ctx, host, CloseScope::Close).expect("second open");
        });
        assert!(h.state().show.is_some(), "the successor take stays staged");
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(h.state().session.documents().iter().any(|doc| doc.uid == uid), "the successor take keeps the document open");
        assert!(h.state().show.is_some(), "the successor take is not lost");
    }

    /// A Close discard revalidates a take started on the document after the prompt opened.
    #[test]
    fn close_discard_revalidates_a_take_started_after_the_prompt() {
        let mut h = harness(Session::with_new(), Services::default());
        h.state_mut().session.execute("slide.new", &json!({})).unwrap();
        let uid = h.state().session.active().unwrap().uid;
        let doc = h.state().session.active().unwrap().doc.clone();
        h.state_mut().start_closing(CloseScope::Close, vec![uid]);
        h.run_steps(4);
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "the dirty deck asks first");
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        h.state_mut().show = Some(show);
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(h.state().session.documents().iter().any(|doc| doc.uid == uid), "the document with the new take stays open");
        assert!(h.state().show.is_some(), "the successor rehearsal keeps its take");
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
}
