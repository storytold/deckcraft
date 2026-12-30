use super::{SlideApp, json, media};
use craft::platform::autosave::{Autosave, AutosaveDoc, INTERVAL_CHOICES_MINUTES, interval_for_minutes};
use std::time::{Duration, Instant};

impl SlideApp {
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

    /// Camera preview clocks: drain the capture channel (never blocking), upload the newest frame
    /// for the canvas/show to draw, and follow the running show's cameo need. Texture upload stays
    /// out of the paint pass so the canvas and the show never disagree within one frame.
    pub(super) fn tick_camera(&mut self, ctx: &egui::Context) {
        self.cancel_screenshots_for_live_camera();
        // The show recomputes camera demand when its identity or its current slide changes:
        // normal navigation skips hidden slides, but an explicit jump can land on one, and its
        // Cameo must not start the camera.
        if let Some(show) = self.show.as_mut() {
            if self.injected_active && show.state.slide != show.camera_slide {
                show.agent_started = true;
            }
            show.camera_slide = show.state.slide;
        }
        // The end screen is no longer a slide: withdrawing the key releases show-owned capture.
        let current = self.show.as_ref().filter(|show| !show.ended && !show.agent_started).map(|show| (show.instance, show.state.slide));
        crate::camera::wants_show_camera(self, current);
        if let Some(message) = self.camera.tick(ctx) {
            self.notify(message);
        }
        self.session.camera_status = self.camera.status().clone();
        self.session.camera_preview_on = self.camera.preview_on();
        self.session.camera_device = self.camera.device().cloned();
        self.cancel_screenshots_for_live_camera();
    }

    /// Media clocks. Voices belong to the open presentation: closing the last one, or switching
    /// decks, stops them. The editor's media also stops when its slide is left. This runs from
    /// `logic` on every call so a minimized window keeps playing; texture upload stays in `ui`.
    pub(super) fn tick_media_clock(&mut self, ctx: &egui::Context) {
        let docs: Vec<u64> = self.session.documents().iter().map(|d| d.uid).collect();
        self.media.retain_documents(&docs);
        if !self.media.any_active() {
            self.session.media_status.clear();
            return;
        }
        let orphaned: Vec<(u64, deckcraft_model::ShapeId)> = self
            .session
            .documents()
            .iter()
            .flat_map(|doc| {
                self.media.ids_in(doc.uid).into_iter().filter_map(|id| {
                    if self.media.owner_in(doc.uid, id) != Some(media::Owner::Editor) {
                        return None;
                    }
                    let exists = doc.doc.slides.iter().enumerate().any(|(i, _)| {
                        media::clip_on(&doc.doc, i, id).is_some_and(|clip| self.media.editor_clip_matches(doc.uid, &doc.doc, id, &clip))
                    });
                    (!exists).then_some((doc.uid, id))
                })
            })
            .collect();
        for (uid, id) in orphaned {
            self.media.stop_in(uid, id);
        }
        if let Some((active_uid, doc, slide, target)) = self.session.active().map(|d| (d.uid, d.doc.clone(), d.selection.slide, d.selection.target)) {
            let here: Vec<deckcraft_model::ShapeId> =
                if target == deckcraft_engine::Target::Slides { media::slide_media(&doc, slide).into_iter().map(|m| m.id).collect() } else { vec![] };
            let current_slide = doc.slides.get(slide).map(|s| s.id);
            let gone: Vec<_> = self
                .media
                .ids_in(active_uid)
                .into_iter()
                .filter(|id| {
                    self.media.owner_in(active_uid, *id) == Some(media::Owner::Editor)
                        && (!here.contains(id)
                            || !self.media.voice_on_slide_in(active_uid, *id, current_slide)
                            || !media::clip_on(&doc, slide, *id).is_some_and(|clip| self.media.editor_clip_matches(active_uid, &doc, *id, &clip)))
                })
                .collect();
            for id in gone {
                self.media.stop_in(active_uid, id);
            }
        }
        let playing = self.media.tick_clock(self.clock.now(), &mut self.session);
        if playing {
            ctx.request_repaint_after(std::time::Duration::from_millis(15));
        }
    }
}
