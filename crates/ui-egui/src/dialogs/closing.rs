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
use crate::record::ORPHAN_AUDIO_UID;
use crate::show::Show;

/// Opens the guard's current document question, if one is needed: Quit asks about every unsaved presentation, Close
/// about the active one.
pub(crate) fn open(app: &mut SlideApp, ctx: &Context, host: &mut DialogHost, scope: CloseScope) -> Result<Option<DialogId>, String> {
    let audio_uid = if app.audio_recording() { app.audio_owner_uid() } else { None };
    let unsaved = |app: &SlideApp, doc: &deckcraft_engine::DocState| {
        let notes = crate::show::has_unsaved_notes(app.show.as_ref(), app.session.active().map(|d| d.uid), doc.uid);
        doc.is_dirty() || app.show.as_ref().is_some_and(|show| show.has_unsaved_take_for(doc.uid)) || audio_uid == Some(doc.uid) || notes
    };
    let uids = match scope {
        CloseScope::Close => app.session.active().filter(|doc| unsaved(app, doc)).map(|doc| doc.uid).into_iter().collect(),
        _ => {
            // The orphaned recording is answered first: its Save inserts onto the active
            // presentation, which must not already have been saved without it.
            let mut uids = Vec::new();
            if app.audio_orphaned() {
                uids.push(ORPHAN_AUDIO_UID);
            }
            uids.extend(app.session.documents().iter().filter(|doc| unsaved(app, doc)).map(|doc| doc.uid));
            uids
        }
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
            GuardStep::Save(uid) if uid == ORPHAN_AUDIO_UID => {
                match app.insert_audio_recording_here() {
                    Ok(()) => step = closing.guard.saved(),
                    Err(reason) => {
                        closing.reason = Some(reason);
                        step = closing.guard.retry_after_failure();
                    }
                }
                continue;
            }
            GuardStep::Save(uid) => {
                // Save must write a standalone audio take and the show's recording before the
                // document snapshot is serialized. Cancel at the question never reaches this
                // branch, so both stay intact until the user has chosen Save. A failed commit keeps
                // the operation pending and asks again instead of granting Quit and losing the take.
                // An orphaned recording already answered Don't Save stays retained until Quit is
                // confirmed, but must not block saving another presentation in the meantime.
                if !(closing.orphan_discarded && app.audio_orphaned())
                    && let Err(reason) = finalize_audio_for(app, uid)
                {
                    closing.reason = Some(reason);
                    step = closing.guard.retry_after_failure();
                    continue;
                }
                if let Err(reason) = finalize_take(app, uid, ctx.input(|input| input.time)) {
                    closing.reason = Some(reason);
                    step = closing.guard.retry_after_failure();
                    continue;
                }
                // The notes draft is part of the document the save serializes: flush it before the
                // guard records the snapshot, or the write and the acknowledgment name different Arcs.
                if let Err(reason) = crate::show::flush_record_notes(app, Some(uid)) {
                    closing.reason = Some(reason);
                    step = closing.guard.retry_after_failure();
                    continue;
                }
                closing.pending_uid = Some(uid);
                closing.pending_snapshot = live_snapshot(app, uid);
                closing.stale_pending |= app.document_save_pending(uid);
                app.dialogs.closing = Some(closing);
                let outcome = app.save_document(uid);
                app.save_settled(uid, None, outcome);
                let Some(mut waiting) = app.dialogs.closing.take() else { return };
                let next = completion_step(app, &mut waiting);
                closing = waiting;
                let Some(next) = next else { break };
                next
            }
            GuardStep::Discard(uid) if uid == ORPHAN_AUDIO_UID => {
                // Keep the captured samples for a possible Cancel, but stop collecting new speech
                // after the user answered Discard.
                app.drain_audio_recording();
                app.stop_mic();
                closing.orphan_discarded = true;
                closing.orphan_audio_version = Some(app.record.generation());
                step = closing.guard.discarded();
                continue;
            }
            GuardStep::Discard(uid) => {
                if closing.scope != CloseScope::Close {
                    // Recovery stays until the Quit commits: a later Cancel keeps this presentation open.
                    if let Some(doc) = live_snapshot(app, uid) {
                        let take = app.show.as_ref().and_then(|show| show.unsaved_take_version_for(uid));
                        let audio = app.audio_unsaved_version_for(uid);
                        let notes = crate::show::unsaved_notes_revision(app.show.as_ref(), app.session.active().map(|active| active.uid), uid);
                        // Keep the draft until Quit is confirmed: a later Cancel leaves this
                        // presentation open and its script must still be there.
                        closing.answered.push(Answered { uid, doc, discard: true, take, audio, notes });
                    }
                    // Don't Save for a live show take must not keep collecting speech while
                    // Quit waits on the other presentations. Pause the capture; a later Cancel
                    // resumes it only if this same take is still current.
                    let paused = app.show.as_ref().is_some_and(|show| show.has_unsaved_take_for(uid) && show.capturing);
                    // The show may own A while another document is active; pause using A's document
                    // dimensions, never the active document's.
                    if let Some(doc) = app.session.documents().iter().find(|doc| doc.uid == uid).map(|doc| doc.doc.clone())
                        && paused
                    {
                        let now = ctx.input(|input| input.time);
                        if let Some(mut show) = app.show.take() {
                            show.pause_capture(&doc, app.services.mic.as_deref_mut(), now);
                            let version = show.unsaved_take_version_for(uid);
                            app.show = Some(show);
                            closing.paused_capture = version.map(|version| (uid, version));
                            // The pause drains narration, which advances the take version the
                            // answered record must cover or the next prompt re-asks about it.
                            if let Some(answered) = closing.answered.last_mut()
                                && answered.uid == uid
                            {
                                answered.take = version;
                            }
                        }
                    }
                    closing.guard.discarded()
                } else if let Err(reason) = close_document(app, uid) {
                    app.set_status(reason);
                    closing.guard.save_failed()
                } else {
                    closing.guard.discarded()
                }
            }
            GuardStep::Ask(uid) if uid == ORPHAN_AUDIO_UID => {
                let note = if app.session.active().is_some() {
                    tl!("Save inserts the recording on the current slide.")
                } else {
                    tl!("Save creates a new presentation for the recording.")
                };
                let mut prompt = UnsavedChangesDialog::new(closing.scope, tl!("Recording audio"))
                    .document_wording(true)
                    .remaining(closing.guard.remaining())
                    .title(tl!("Unsaved audio recording"))
                    .message(tl!("The slide or presentation this recording was made for is gone."))
                    .note(note)
                    .dont_save_label(tl!("Discard recording"));
                if let Some(reason) = closing.reason.take() {
                    prompt = prompt.reason(reason);
                }
                host.open(prompt);
                closing.asked = true;
                break;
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
            GuardStep::Cancelled => {
                if closing.orphan_discarded && closing.orphan_audio_version == Some(app.record.generation()) && !app.record.has_pending() {
                    if app.record.take_usable() {
                        // The discard answered a Quit that was cancelled: turn the retained samples
                        // into a take ready to insert on the current slide or discard, instead of
                        // leaving the bar saying "Recording audio" over a stopped microphone.
                        let _ = app.stop_audio_recording();
                    } else {
                        // Clear only the take the orphan prompt answered; a newer standalone take stays.
                        app.cancel_audio_recording();
                    }
                }
                if let Some((uid, version)) = closing.paused_capture.take() {
                    let now = ctx.input(|input| input.time);
                    if let Some(show) = app.show.as_mut()
                        && show.unsaved_take_version_for(uid) == Some(version)
                    {
                        show.resume_capture(now);
                    }
                }
                return;
            }
            GuardStep::Finished => {
                if closing.scope != CloseScope::Quit {
                    return;
                }
                // A presentation changed while the questions were open (a script, another window) gets its own
                // question; one still in the state it was answered for is not asked again. A take or
                // standalone audio that started after an answer is also unanswered.
                let mut unanswered = Vec::new();
                if app.audio_orphaned() && !closing.orphan_discarded {
                    unanswered.push(ORPHAN_AUDIO_UID);
                }
                let active = app.session.active().map(|doc| doc.uid);
                unanswered.extend(
                    app.session
                        .documents()
                        .iter()
                        .filter(|doc| {
                            let changed = doc.is_dirty() && !closing.answered.iter().any(|a| a.uid == doc.uid && Arc::ptr_eq(&a.doc, &doc.doc));
                            let notes = crate::show::unsaved_notes_revision(app.show.as_ref(), active, doc.uid)
                                .is_some_and(|rev| !closing.answered.iter().any(|a| a.uid == doc.uid && a.notes == Some(rev)));
                            changed || notes
                        })
                        .map(|doc| doc.uid),
                );
                if let Some((uid, version)) = app.show.as_ref().and_then(Show::unsaved_take_identity)
                    && app.session.documents().iter().any(|doc| doc.uid == uid)
                    && !closing.answered.iter().any(|a| a.uid == uid && a.take == Some(version))
                    && !unanswered.contains(&uid)
                {
                    unanswered.push(uid);
                }
                if let Some(uid) = app.audio_owner_uid()
                    && let Some(version) = app.audio_unsaved_version_for(uid)
                    && app.session.documents().iter().any(|doc| doc.uid == uid)
                    && !closing.answered.iter().any(|a| a.uid == uid && a.audio == Some(version))
                    && !unanswered.contains(&uid)
                {
                    unanswered.push(uid);
                }
                if !unanswered.is_empty() {
                    closing.guard = CloseGuard::new(CloseScope::Quit, unanswered);
                    step = closing.guard.current().copied().map_or(GuardStep::Finished, GuardStep::Ask);
                    continue;
                }
                if closing.orphan_discarded {
                    app.cancel_audio_recording();
                }
                if app.session.recovery_dir.is_some() {
                    for uid in closing.answered.iter().filter(|a| a.discard).map(|a| a.uid) {
                        if let Err(error) = app.session.execute("file.recovery.discard", &json!({"uid": uid})) {
                            app.set_status(error.to_string());
                        }
                    }
                }
                // The Quit is confirmed: now drop the drafts answered Don't Save, so the finished
                // guard can grant permission without touching them on a Cancel. Only the revision
                // that was answered is discarded: an edit made while Quit waited was asked about
                // again above and is never dropped by this loop.
                let drafts: Vec<u64> = closing
                    .answered
                    .iter()
                    .filter(|a| a.discard && a.notes.is_some())
                    .filter(|a| crate::show::unsaved_notes_revision(app.show.as_ref(), active, a.uid) == a.notes)
                    .map(|a| a.uid)
                    .collect();
                for uid in drafts {
                    crate::show::discard_notes_for(app, uid);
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
    /// Save was requested while an older save was already pending: its completion cannot be
    /// accepted as the new snapshot's acknowledgment.
    stale_pending: bool,
    /// The orphaned recording was answered Don't Save; it is cancelled when Quit is confirmed.
    orphan_discarded: bool,
    /// Recorder generation answered by the orphan Discard.
    orphan_audio_version: Option<u64>,
    /// A live show take answered Don't Save was paused for the wait: (owner uid, take version).
    paused_capture: Option<(u64, u64)>,
    /// A completed save: the document, the snapshot it actually wrote (when it serialized one), and
    /// the outcome. The saved snapshot decides whether the result covers what the guard asked for.
    completion: Option<(u64, Option<Arc<Presentation>>, SaveOutcome)>,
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
    /// The show take captured version answered for this document, if any.
    take: Option<u64>,
    /// The standalone audio generation answered for this document, if any.
    audio: Option<u64>,
    /// A pending Record notes draft was answered for this document: its text revision at the answer.
    notes: Option<u64>,
}

impl SlideApp {
    /// Starts closing the named documents without entering the dialog host's lock.
    pub(crate) fn start_closing(&mut self, scope: CloseScope, uids: Vec<u64>) {
        // A live question or file ticket belongs to its guard until it settles.
        if self.dialogs.closing.as_ref().is_some_and(|closing| !closing.guard.is_finished()) {
            return;
        }
        // Keep the take alive until the user confirms or the save finishes; dropping it here
        // loses narration, timings, ink and laser.
        self.dialogs.closing = Some(Closing {
            guard: CloseGuard::new(scope, uids),
            scope,
            asked: false,
            pending_uid: None,
            pending_snapshot: None,
            stale_pending: false,
            orphan_discarded: false,
            orphan_audio_version: None,
            paused_capture: None,
            completion: None,
            reason: None,
            answered: Vec::new(),
        });
    }

    /// Whether clean documents or a completed, uncancelled Quit guard allow the window to close.
    pub(crate) fn quit_allowed(&self) -> bool {
        let active = self.session.active().map(|d| d.uid);
        let notes_pending = self.session.documents().iter().any(|doc| crate::show::has_unsaved_notes(self.show.as_ref(), active, doc.uid));
        if notes_pending {
            return false;
        }
        let clean = !self.session.documents().iter().any(|doc| doc.is_dirty())
            && !self.show.as_ref().is_some_and(Show::has_unsaved_take)
            && !self.audio_recording();
        clean
            || self
                .dialogs
                .closing
                .as_ref()
                .is_some_and(|closing| closing.scope == CloseScope::Quit && closing.guard.is_finished() && !closing.guard.is_cancelled())
    }
}

impl Closing {
    /// Records the matching save's terminal outcome once for the closing pump.
    pub(crate) fn settle(&mut self, uid: u64, snapshot: Option<Arc<Presentation>>, outcome: SaveOutcome) {
        if self.pending_uid == Some(uid) && self.completion.is_none() && !matches!(outcome, SaveOutcome::Pending) {
            self.completion = Some((uid, snapshot, outcome));
        }
    }
}

fn finalize_audio_for(app: &mut SlideApp, uid: u64) -> Result<(), String> {
    if !app.audio_recording() {
        return Ok(());
    }
    if app.audio_owner_uid() == Some(uid) {
        return app.stop_audio_recording();
    }
    if app.audio_target_uid() == Some(uid) {
        return Err("the slide this recording was made for is gone; insert it on the current slide or discard it first".into());
    }
    Ok(())
}

fn finalize_take(app: &mut SlideApp, uid: u64, now: f64) -> Result<(), String> {
    if !app.show.as_ref().is_some_and(|show| show.has_unsaved_take_for(uid)) {
        return Ok(());
    }
    let Some(mut show) = app.show.take() else { return Ok(()) };
    let result = crate::show::finalize_show_take_for(app, &mut show, uid, now).map(|_| ());
    app.show = Some(show);
    result
}

fn completion_step(app: &mut SlideApp, closing: &mut Closing) -> Option<GuardStep<u64>> {
    let (uid, written, outcome) = closing.completion.take()?;
    closing.pending_uid = None;
    let snapshot = closing.pending_snapshot.take();
    Some(match outcome {
        SaveOutcome::Saved | SaveOutcome::Downloaded => {
            if closing.stale_pending {
                // This success belongs to a save requested before the guard's snapshot: save again.
                closing.stale_pending = false;
                return Some(GuardStep::Save(uid));
            }
            let live = live_snapshot(app, uid);
            // A success only covers the state the guard asked to save: an earlier save that was
            // already pending when Save was chosen reports its older snapshot here. Saving again
            // is the only way to make the finalized take/audio durable.
            let wrote_requested = match (&snapshot, &written) {
                (Some(requested), Some(saved)) => Arc::ptr_eq(requested, saved),
                _ => false,
            };
            if !wrote_requested {
                return Some(if written.is_some() && live.is_some() { GuardStep::Save(uid) } else { closing.guard.retry_after_failure() });
            }
            if live.as_ref().is_some_and(|live| snapshot.as_ref().is_none_or(|snapshot| !Arc::ptr_eq(live, snapshot))) {
                // The file or download holds the serialized snapshot; a later edit still needs an answer.
                closing.guard.retry_after_failure()
            } else if closing.scope == CloseScope::Close && has_unsaved_capture(app, uid) {
                // A recording started while the save was pending: the saved file does not hold it,
                // so that capture needs its own answer before the document goes.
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
                    closing.answered.push(Answered { uid, doc, discard: false, take: None, audio: None, notes: None });
                }
                closing.guard.saved()
            }
        }
        SaveOutcome::Failed(reason) => {
            closing.stale_pending = false;
            // The flow's own prompt shows this reason; a Cancel there must not open the save-failure alert for it too.
            app.dialogs.save_failures.remove(&uid);
            closing.reason = Some(reason);
            closing.guard.retry_after_failure()
        }
        SaveOutcome::Cancelled => closing.guard.save_failed(),
        SaveOutcome::Pending => return None,
    })
}

/// Whether a take or an audio recording owned by `uid` is still unsaved, whichever started last.
fn has_unsaved_capture(app: &SlideApp, uid: u64) -> bool {
    let take = app.show.as_ref().is_some_and(|show| show.doc_uid == Some(uid) && show.has_unsaved_take());
    let audio = app.audio_recording() && app.audio_owner_uid() == Some(uid);
    let notes = crate::show::has_unsaved_notes(app.show.as_ref(), app.session.active().map(|d| d.uid), uid);
    take || audio || notes
}

/// The document's current state, absent once it is closed.
fn live_snapshot(app: &SlideApp, uid: u64) -> Option<Arc<Presentation>> {
    app.session.documents().iter().find(|doc| doc.uid == uid).map(|doc| doc.doc.clone())
}

fn close_document(app: &mut SlideApp, uid: u64) -> Result<(), String> {
    let Some(index) = app.session.documents().iter().position(|doc| doc.uid == uid) else { return Ok(()) };
    if app.show.as_ref().is_some_and(|show| show.doc_uid == Some(uid)) {
        let mic_tried = app.show.as_ref().is_some_and(|show| show.mic_tried);
        if mic_tried {
            app.stop_mic();
        }
        if let Some(show) = app.show.as_mut() {
            show.mic_ok = false;
            show.mic_tried = false;
        }
        if let Some(host) = app.services.presenter.as_mut() {
            host.close();
        }
        app.media.stop_owned(crate::media::Owner::Show);
        app.show = None;
    }
    if app.audio_recording() && app.audio_target_uid() == Some(uid) {
        app.cancel_audio_recording();
    }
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
    use std::path::Path;
    use std::sync::Arc;

    use craft::host::{Picked, ScriptedFiles};
    use craft::ui::shell::embed::CloseDecision;
    use deckcraft_engine::Session;
    use egui_kittest::kittest::Queryable;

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

    /// A typed Record script is unsaved work even when the deck has no other change: Close must ask
    /// instead of dropping it, and Discard may then close the document.
    #[test]
    fn a_pending_record_script_is_asked_about_before_close() {
        let session = Session::with_new();
        let uid = session.active().unwrap().uid;
        let slide = session.active().unwrap().doc.slides[0].id;
        let mut h = harness(session, Services::default());
        h.state_mut().start_show(0, false);
        crate::show::record::notes::set_draft_for_tests(h.state_mut(), uid, slide, "Typed script");
        h.run_steps(2);
        h.state_mut().close_presentation();
        h.run_steps(4);
        assert!(h.state().dialogs.closing.is_some(), "the pending script triggers the close question");
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "the prompt is open");
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(6);
        assert!(h.state().session.documents().iter().all(|d| d.uid != uid), "Discard closes the document");
    }

    /// Closing the window flushes a pending Record script before the dirty check, so the Quit
    /// question covers it instead of the draft being dropped at exit.
    #[test]
    fn the_close_decision_holds_for_a_pending_record_script() {
        let session = Session::with_new();
        let uid = session.active().unwrap().uid;
        let slide = session.active().unwrap().doc.slides[0].id;
        let mut h = harness(session, Services::default());
        h.state_mut().start_show(0, false);
        crate::show::record::notes::set_draft_for_tests(h.state_mut(), uid, slide, "Typed script");
        let decision = h.state_mut().close_decision();
        assert_eq!(decision, CloseDecision::Hold, "the unflushed script keeps the window open");
        assert_eq!(h.state().session.active().unwrap().doc.slides[0].notes_text(), "Typed script", "the draft is in the document for the question");
        assert!(!h.state().quit_allowed());
    }

    /// A notes draft flushed by the close Save makes the guard and the save name the same
    /// snapshot: one save completes the step instead of asking again.
    #[test]
    fn a_save_flushed_record_script_is_acknowledged_once() {
        let dir = std::env::temp_dir().join(format!("deckcraft-closing-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Script.pptx");
        let files = Arc::new(ScriptedFiles::held());
        let installed = files.clone();
        let mut h = crate::test_harness::harness_with(Session::with_new(), Services::default(), egui_kittest::Harness::builder(), move |platform| {
            platform.host = platform.host.with_files(installed)
        });
        h.run_steps(2);
        let uid = h.state().session.active().unwrap().uid;
        let slide = h.state().session.active().unwrap().doc.slides[0].id;
        h.state_mut().start_show(0, false);
        crate::show::record::notes::set_draft_for_tests(h.state_mut(), uid, slide, "Typed script");
        h.state_mut().start_closing(CloseScope::Close, vec![uid]);
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::Save));
        h.run_steps(4);
        let ticket = h.state().pending_files.last().expect("the save waits").ticket;
        files.answer_to(ticket, Picked::Saved { path: path.clone(), file_type: None });
        h.run_steps(8);
        assert!(h.state().session.documents().iter().all(|d| d.uid != uid), "one save closes the document");
        assert!(h.state().pending_files.is_empty(), "the flushed snapshot needs no second save");
        let bytes = files.file(&path).expect("the save wrote the script");
        let back = deckcraft_engine::cmd::file::loaded_file("Script.pptx", &bytes).expect("reopens");
        assert_eq!(back.doc.slides[0].notes_text(), "Typed script");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Don't Save keeps a pending Record script until Quit is confirmed: cancelling at a later
    /// presentation leaves the open deck's draft intact.
    #[test]
    fn a_cancelled_quit_keeps_an_answered_record_script() {
        let mut session = Session::with_new();
        let first = session.active().unwrap().uid;
        session.execute("file.new", &json!({})).unwrap();
        session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let second = session.active().unwrap().uid;
        session.set_active(0);
        let slide = session.active().unwrap().doc.slides[0].id;
        let mut h = harness(session, Services::default());
        h.run_steps(2);
        h.state_mut().start_show(0, false);
        crate::show::record::notes::set_draft_for_tests(h.state_mut(), first, slide, "Keep me");
        h.state_mut().start_closing(CloseScope::Quit, vec![first, second]);
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(crate::show::has_unsaved_notes(h.state().show.as_ref(), Some(first), first), "Don't Save keeps the draft until the Quit commits");
        answer(&h, None);
        h.run_steps(4);
        assert!(crate::show::has_unsaved_notes(h.state().show.as_ref(), Some(first), first), "cancelling the Quit restores the open deck's draft");
    }

    /// Don't Save answers the notes draft it was given for: a script edited while Quit waits for
    /// another save is asked about again, and only the answered revision is discarded on commit.
    #[test]
    fn a_record_script_edited_after_dont_save_is_asked_about_again() {
        let mut session = Session::with_new();
        let first = session.active().unwrap().uid;
        session.execute("file.new", &json!({})).unwrap();
        let second = session.active().unwrap().uid;
        session.set_active(0);
        let slide = session.active().unwrap().doc.slides[0].id;
        let mut h = harness(session, Services::default());
        h.run_steps(2);
        h.state_mut().start_show(0, false);
        crate::show::record::notes::set_draft_for_tests(h.state_mut(), first, slide, "First script");
        h.state_mut().start_closing(CloseScope::Quit, vec![first, second]);
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        // The script changes again before the other presentation's question is answered.
        crate::show::record::notes::set_draft_for_tests(h.state_mut(), first, slide, "Edited script");
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert_eq!(
            h.state().dialogs.closing.as_ref().and_then(|c| c.guard.current().copied()),
            Some(first),
            "the later edit is not covered by the earlier answer"
        );
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some());
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(h.state().quit_allowed());
        assert_eq!(h.state_mut().close_decision(), CloseDecision::Close);
        assert!(!crate::show::has_unsaved_notes(h.state().show.as_ref(), Some(first), first), "the answered revision was discarded on commit");
    }

    /// `app.quit {"save":false}` is an explicit discard: a pending Record script is dropped and
    /// the empty Quit guard grants permission instead of reporting the guard unfinished.
    #[test]
    fn an_explicit_quit_without_saving_answers_a_pending_record_script() {
        use craft::automation::control::{ControlRequest, Reply};
        let session = Session::with_new();
        let uid = session.active().unwrap().uid;
        let slide = session.active().unwrap().doc.slides[0].id;
        let mut h = harness(session, Services::default());
        h.run_steps(2);
        h.state_mut().start_show(0, false);
        crate::show::record::notes::set_draft_for_tests(h.state_mut(), uid, slide, "Typed script");
        let ctx = h.ctx.clone();
        let (request, _reply) = ControlRequest::new("app.quit", json!({"save": false}));
        let Reply::Done(answer) = crate::control::handle(h.state_mut(), &ctx, &request) else { panic!("app.quit must reply") };
        assert_eq!(answer["ok"], true, "app.quit: {answer}");
        assert_eq!(h.state_mut().close_decision(), CloseDecision::Close);
        assert!(!crate::show::has_unsaved_notes(h.state().show.as_ref(), Some(uid), uid), "the pending script was discarded");
    }

    /// Don't Save pauses a live show take while the Quit waits; Cancel resumes that same take.
    #[test]
    fn a_cancelled_quit_resumes_the_paused_show_capture() {
        let (mut session, uids) = two_unsaved();
        session.set_active(0);
        let mut h = harness(session, Services::default());
        h.run_steps(2);
        h.state_mut().start_show(0, false);
        {
            let show = h.state_mut().show.as_mut().unwrap();
            show.record = true;
            show.start_record_view(10.0);
            show.record_view.captured = true;
        }
        h.state_mut().start_closing(CloseScope::Quit, uids.clone());
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        assert!(!h.state().show.as_ref().unwrap().capturing, "the answered take stops collecting while Quit waits");
        answer(&h, None);
        h.run_steps(4);
        assert!(h.state().show.as_ref().unwrap().capturing, "cancelling the Quit resumes the same take");
    }

    /// An earlier, already-pending save must not acknowledge a recording finalized after it: the
    /// guard saves the newer snapshot before closing.
    #[test]
    fn an_older_pending_save_does_not_close_a_newly_finalized_take() {
        let dir = std::env::temp_dir().join(format!("deckcraft-closing-ack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Acked.pptx");
        let files = Arc::new(ScriptedFiles::held());
        let installed = files.clone();
        let mut h = crate::test_harness::harness_with(Session::with_new(), Services::default(), egui_kittest::Harness::builder(), move |platform| {
            platform.host = platform.host.with_files(installed)
        });
        h.run_steps(2);
        let uid = h.state().session.active().unwrap().uid;
        h.state_mut().start_show(0, false);
        {
            let show = h.state_mut().show.as_mut().unwrap();
            show.record = true;
            show.record_view.captured = true;
            show.begin_recording(10.0);
            show.end_take_timing(11.0);
            show.end_recording();
        }
        // An older save is waiting before the take is finalized into the document.
        assert!(matches!(h.state_mut().save_document(uid), SaveOutcome::Pending));
        let old = h.state().pending_files.last().expect("the earlier save waits").ticket;
        h.state_mut().start_closing(CloseScope::Close, vec![uid]);
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::Save));
        h.run_steps(4);
        assert_eq!(h.state().pending_files.len(), 1, "the close reuses the outstanding save");
        files.answer_to(old, Picked::Saved { path: path.clone(), file_type: None });
        h.run_steps(6);
        // The acknowledged old save must not close the document; the newer snapshot is saved
        // again, either through a new held picker or synchronously now that the file exists.
        if h.state().session.documents().iter().any(|d| d.uid == uid) {
            let newer = h
                .state()
                .pending_files
                .last()
                .map(|pending| pending.ticket)
                .filter(|ticket| *ticket != old)
                .expect("the finalized snapshot is saved again");
            files.answer_to(newer, Picked::Saved { path: path.clone(), file_type: None });
            h.run_steps(8);
        }
        assert!(h.state().session.documents().iter().all(|d| d.uid != uid), "the newer save closes the document");
        let bytes = files.file(&path).expect("the newer save wrote the file");
        let back = deckcraft_engine::cmd::file::loaded_file("Acked.pptx", &bytes).expect("reopens");
        assert_eq!(back.doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms), Some(1000), "the file holds the take");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_take_is_asked_about_only_on_its_own_presentation() {
        let (mut session, uids) = two_unsaved();
        session.set_active(0);
        // Both presentations are clean; the first one's unsaved work is only the take.
        let snapshots: Vec<_> = session.documents().iter().map(|doc| doc.doc.clone()).collect();
        deckcraft_engine::cmd::file::mark_saved_snapshot(&mut session, uids[0], snapshots[0].clone(), None).unwrap();
        deckcraft_engine::cmd::file::mark_saved_snapshot(&mut session, uids[1], snapshots[1].clone(), None).unwrap();
        let mut h = harness(session, Services::default());
        h.run_steps(2);
        h.state_mut().start_show(0, false);
        {
            let show = h.state_mut().show.as_mut().unwrap();
            show.record = true;
            show.record_view.captured = true;
        }
        h.state_mut().session.set_active(1);
        assert_eq!(h.state_mut().close_decision(), CloseDecision::Hold);
        let closing = h.state().dialogs.closing.as_ref().expect("the take is asked about");
        assert_eq!(closing.guard.current(), Some(&uids[0]), "only the take's presentation is in the guard");
        assert_eq!(closing.guard.remaining(), 1);
    }

    #[test]
    fn saving_before_close_writes_the_recorded_take() {
        let dir = std::env::temp_dir().join(format!("deckcraft-closing-take-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Recorded.pptx");
        let mut session = Session::with_new();
        session.active_mut().unwrap().path = Some(path.to_string_lossy().into_owned());
        let uid = session.active().unwrap().uid;
        let files = Arc::new(ScriptedFiles::new().saving_suggested());
        let installed = files.clone();
        let mut h = crate::test_harness::harness_with(session, Services::default(), egui_kittest::Harness::builder(), move |platform| {
            platform.host = platform.host.with_files(installed);
        });
        h.run_steps(2);
        h.state_mut().start_show(0, false);
        {
            let show = h.state_mut().show.as_mut().unwrap();
            show.record = true;
            show.record_view.captured = true;
            show.begin_recording(10.0);
            show.end_take_timing(12.5);
            show.end_recording();
        }
        h.state_mut().start_closing(CloseScope::Close, vec![uid]);
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::Save));
        h.run_steps(8);
        let bytes = files.file(&path).expect("the close Save wrote the presentation");
        let back = deckcraft_engine::cmd::file::loaded_file("Recorded.pptx", &bytes).expect("the saved file reopens");
        assert_eq!(
            back.doc.slides[0].transition.as_ref().and_then(|transition| transition.advance_after_ms),
            Some(2500),
            "Save wrote the take's recorded timing, not just the clean document"
        );
        let _ = std::fs::remove_dir_all(Path::new(&path).parent().unwrap_or(Path::new(".")));
    }

    #[test]
    fn a_failed_take_commit_keeps_quit_pending() {
        let session = Session::with_new();
        let uid = session.active().unwrap().uid;
        let mut h = harness(session, Services::default());
        h.run_steps(2);
        h.state_mut().start_show(0, false);
        {
            let show = h.state_mut().show.as_mut().unwrap();
            show.record = true;
            show.record_view.captured = true;
            show.begin_recording(10.0);
            // One `ink.stroke` command per recorded stroke takes the take past the batch limit.
            show.record_test_strokes(10_001);
            show.end_recording();
        }
        h.state_mut().start_closing(CloseScope::Quit, vec![uid]);
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::Save));
        h.run_steps(4);
        assert!(!h.state().quit_allowed(), "a failed take commit must not grant Quit");
        assert!(h.state().show.as_ref().is_some_and(Show::has_unsaved_take), "the take stays retryable");
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "the question asks again");
        assert!(h.query_all_by_label_contains("could not be saved").next().is_some(), "the retry prompt carries the failure");
        assert!(h.state().session.active().unwrap().doc.slides[0].transition.is_none(), "nothing was committed");
    }

    #[test]
    fn saving_before_quit_commits_the_take_before_the_snapshot() {
        let dir = std::env::temp_dir().join(format!("deckcraft-closing-quit-take-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("RecordedQuit.pptx");
        let mut session = Session::with_new();
        session.active_mut().unwrap().path = Some(path.to_string_lossy().into_owned());
        let uid = session.active().unwrap().uid;
        let files = Arc::new(ScriptedFiles::new().saving_suggested());
        let installed = files.clone();
        let mut h = crate::test_harness::harness_with(session, Services::default(), egui_kittest::Harness::builder(), move |platform| {
            platform.host = platform.host.with_files(installed);
        });
        h.run_steps(2);
        h.state_mut().start_show(0, false);
        {
            let show = h.state_mut().show.as_mut().unwrap();
            show.record = true;
            show.record_view.captured = true;
            show.begin_recording(10.0);
            show.end_take_timing(12.5);
            show.end_recording();
        }
        h.state_mut().start_closing(CloseScope::Quit, vec![uid]);
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::Save));
        h.run_steps(8);
        assert!(h.state().quit_allowed(), "Quit is granted after the take and document save");
        let bytes = files.file(&path).expect("the Quit Save wrote the presentation");
        let back = deckcraft_engine::cmd::file::loaded_file("RecordedQuit.pptx", &bytes).expect("the saved file reopens");
        assert_eq!(
            back.doc.slides[0].transition.as_ref().and_then(|transition| transition.advance_after_ms),
            Some(2500),
            "the saved snapshot contains the committed take"
        );
        let _ = std::fs::remove_dir_all(Path::new(&path).parent().unwrap_or(Path::new(".")));
    }

    struct OneMic;
    impl deckcraft_media::MicIn for OneMic {
        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn take(&mut self) -> (u32, Vec<f32>) {
            (8_000, vec![0.0; 4_000])
        }
        fn stop(&mut self) {}
    }

    #[test]
    fn orphaned_audio_gets_its_own_save_discard_prompt() {
        let mut session = Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        session.execute("file.new", &json!({})).unwrap();
        let mut h = harness(session, Services { mic: Some(Box::new(OneMic)), ..Default::default() });
        h.run_steps(2);
        h.state_mut().start_audio_recording().unwrap();
        h.state_mut().tick_audio_recording();
        // Close the recording's destination directly (bypassing the app guard).
        h.state_mut().session.execute("file.close", &json!({})).unwrap();
        let _ = h.state_mut().stop_audio_recording();
        assert!(h.state().audio_orphaned(), "the retained recording has no destination");
        assert_eq!(h.state_mut().close_decision(), CloseDecision::Hold);
        h.run_steps(4);
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "orphaned audio asks for a decision");
        answer(&h, Some(CloseAnswer::Save));
        h.run_steps(6);
        assert!(!h.state().audio_orphaned(), "Save resolved the orphaned recording");
        let active = h.state().session.active().expect("an active presentation");
        assert!(
            active.doc.slides.iter().flat_map(|sl| sl.shapes.iter()).any(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Media(_))),
            "Save inserted the recording on the current slide"
        );
    }

    /// Cancelling Quit after discarding a usable orphaned recording turns the retained samples
    /// into a ready take (insert on the current slide or discard), not a silent recording bar.
    #[test]
    fn cancelling_quit_after_orphan_discard_keeps_the_take_as_pending_audio() {
        let mut session = Session::with_new();
        let other = session.active().unwrap().uid;
        session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        session.execute("file.new", &json!({})).unwrap();
        let mut h = harness(session, Services { mic: Some(Box::new(OneMic)), ..Default::default() });
        h.run_steps(2);
        h.state_mut().start_audio_recording().unwrap();
        h.state_mut().tick_audio_recording();
        // The recording's destination is closed directly (bypassing the app guard).
        h.state_mut().session.execute("file.close", &json!({})).unwrap();
        assert!(h.state().audio_orphaned(), "the live take lost its destination");
        assert!(!h.state().record.has_pending(), "the live take is not parked yet");
        h.state_mut().start_closing(CloseScope::Quit, vec![ORPHAN_AUDIO_UID, other]);
        h.run_steps(4);
        answer(&h, Some(CloseAnswer::DontSave));
        h.run_steps(4);
        answer(&h, None);
        h.run_steps(4);
        assert!(h.state().dialogs.closing.is_none(), "the cancelled Quit closed");
        assert!(h.state().record.has_pending(), "the retained samples are a ready take again");
        assert!(!h.state().record.is_recording(), "the bar no longer says Recording audio over a stopped microphone");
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
