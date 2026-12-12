use super::{SlideApp, json, media};
use craft::platform::autosave::{Autosave, AutosaveDoc, INTERVAL_CHOICES_MINUTES, interval_for_minutes};
use std::time::{Duration, Instant};

impl SlideApp {
    /// The window's title: `<presentation> — DeckCraft` (the channel's name, [`crate::flavor::app_name`]),
    /// with ` •` after the name while it has unsaved changes, or the name alone with none open. The desktop shows it where the system lists
    /// windows (taskbar, window switcher); a host embedding the web build reads it to tell which
    /// presentation a drop opened and whether it is saved (#1058).
    pub fn window_title(&self) -> String {
        let app = crate::flavor::app_name();
        let Some(d) = self.session.active() else { return app.into() };
        let mut name = d.title();
        // X11 window titles are C strings: a NUL from a file name would not reach the window.
        name.retain(|c| c != '\0');
        format!("{name}{} — {app}", if d.is_dirty() { " •" } else { "" })
    }

    /// Hand the window title to the window host, which sends it only when it differs from the one
    /// it last set for the window (a viewport command schedules a repaint, so resending it every
    /// frame would keep an idle window redrawing). Runs from `logic`, so a document opened or
    /// renamed while the window is hidden updates it too, and again at the end of each UI pass, so
    /// an edit made in the pass marks the title in that same pass.
    pub(super) fn sync_window_title(&self, ctx: &egui::Context) {
        use craft::ui::runtime::windows::{WindowAction, WindowHost};
        WindowHost::of(ctx).act(egui::ViewportId::ROOT, WindowAction::SetTitle(self.window_title()));
    }

    /// AutoRecover on a monotonic deadline, even when nothing is painted.
    pub(super) fn autosave_if_due(&mut self, ctx: &egui::Context) {
        if self.session.recovery_dir.is_none() {
            self.autosave = None;
            return;
        }
        let interval = Duration::try_from_secs_f64((self.session.prefs.recovery_minutes * 60.0).max(10.0))
            .ok()
            .or_else(|| INTERVAL_CHOICES_MINUTES.into_iter().max().and_then(interval_for_minutes));
        let autosave = self.autosave.get_or_insert_with(|| Autosave::new(interval));
        autosave.set_interval(interval);
        let docs: Vec<_> = self.session.documents().iter().map(|d| AutosaveDoc { id: d.uid, revision: d.revision, dirty: d.is_dirty() }).collect();
        let due = autosave.due(Instant::now(), docs.iter().copied());
        let mut failure = None;
        for uid in due.discard {
            if let Err(error) = self.session.execute("file.recovery.discard", &json!({"uid": uid})) {
                failure = Some(error.to_string());
            }
        }
        if !due.save.is_empty() {
            let result = self.session.execute("file.recovery.save", &json!({})).map(|_| ()).map_err(|error| error.to_string());
            for doc in docs.into_iter().filter(|doc| due.save.contains(&doc.id)) {
                let _ = autosave.finished(doc.id, doc.revision, result.clone());
            }
            if let Err(error) = result {
                failure = Some(error);
            }
        }
        if let Some(deadline) = autosave.deadline() {
            ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
        }
        if let Some(error) = failure {
            self.set_status(format!("Couldn't save AutoRecover information: {error}"));
        }
    }

    /// Media clocks. Voices belong to the open presentation: closing the last one, or switching
    /// decks, stops them. The editor's media also stops when its slide is left. This runs from
    /// `logic` on every call so a minimized window keeps playing; texture upload stays in `ui`.
    pub(super) fn tick_media_clock(&mut self, ctx: &egui::Context) {
        let uid = self.session.active().map(|d| d.uid);
        self.media.set_document(uid);
        if !self.media.any_active() {
            self.session.media_status.clear();
            return;
        }
        if self.show.is_none()
            && let Some(d) = self.session.active()
        {
            let here: Vec<deckcraft_model::ShapeId> = if d.selection.target == deckcraft_engine::Target::Slides {
                media::slide_media(&d.doc, d.selection.slide).into_iter().map(|m| m.0).collect()
            } else {
                vec![]
            };
            let gone: Vec<_> =
                self.media.ids().into_iter().filter(|id| !here.contains(id) && self.media.owner(*id) == Some(media::Owner::Editor)).collect();
            for id in gone {
                self.media.stop(id);
            }
        }
        let playing = self.media.tick_clock(self.clock.now(), &mut self.session);
        if playing {
            ctx.request_repaint_after(std::time::Duration::from_millis(15));
        }
    }
}
