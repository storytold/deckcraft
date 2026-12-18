use super::{SlideApp, json, media, monotonic_secs, theme};

impl SlideApp {
    /// Style, fonts and zoom setup. Runs in a real UI pass, not from `run_logic`, because
    /// `set_fonts`/`set_visuals` only take effect for the pass that lays out the UI.
    pub(super) fn ui_setup(&mut self, ctx: &egui::Context) -> bool {
        let scale = self.ui.ui_scale.clamp(0.5, 3.0);
        if (ctx.zoom_factor() - scale).abs() > 1e-3 {
            ctx.set_zoom_factor(scale);
        }
        if !self.styled {
            theme::install_fonts_with(ctx, &self.ui_fonts.faces);
            self.styled = true;
            self.restyle = true;
            // Font definitions take effect at the next pass boundary. Do not paint a language
            // or symbol with the old font set while the new set is still pending.
            ctx.request_discard("install interface fonts before layout");
            return false;
        }
        if self.restyle {
            theme::apply(ctx, &theme::Tokens::for_brightness(self.ui.brightness));
            self.restyle = false;
        }
        self.fonts_ready = true;
        true
    }

    /// AutoRecover on a monotonic deadline, even when nothing is painted.
    pub(super) fn autosave_if_due(&mut self, ctx: &egui::Context) {
        if self.session.recovery_dir.is_none() {
            return;
        }
        let every = (self.session.prefs.recovery_minutes * 60.0).max(10.0);
        let now = monotonic_secs();
        if now - self.last_recovery > every {
            self.last_recovery = now;
            if self.session.documents().iter().any(|d| d.is_dirty())
                && let Err(e) = self.session.execute("file.recovery.save", &json!({}))
            {
                self.set_status(format!("Couldn't save AutoRecover information: {e}"));
            }
        }
        if self.session.documents().iter().any(|d| d.is_dirty()) {
            let wait = (every - (monotonic_secs() - self.last_recovery)).clamp(0.5, every);
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
        }
    }

    /// Issue due screenshots and finish pass-local UI bookkeeping. Call once at the end of a real
    /// pass after layout; the outer [`Self::ui`] wrapper observes IME output after this returns.
    pub(super) fn ui_end(&mut self, ctx: &egui::Context) {
        self.ime_frame_viewport = None;
        self.capture.observe_ui(ctx);
        if !ctx.will_discard() {
            let doc = self.session.active().map(|d| d.uid);
            self.capture.issue(ctx, doc, web_time::Instant::now());
        }
        if self.fonts_ready && !ctx.will_discard() {
            self.synthetic_pending = false;
            self.synthetic_injected.clear();
            self.synthetic_injected_at = None;
            self.synthetic_injected_time = None;
            self.synthetic_focus = None;
            if self.synthetic.is_empty() {
                self.synthetic_target = None;
            }
            self.promote_next_synthetic();
        }
        if self.fonts_ready && !ctx.will_discard() {
            let now = ctx.input(|i| i.time);
            let dt = now - self.last_time;
            if dt > 0.0 {
                self.perf.fps = self.perf.fps * 0.9 + (1.0 / dt).min(240.0) * 0.1;
            }
            self.last_time = now;
        }
    }

    /// Record where the editor was for the voice of `id` just started from the editor (its media
    /// bar, or a `media.*` command run with the editor at `selection`), so a slide or selection
    /// change before the next tick is measured from there.
    pub(crate) fn note_editor_media(&mut self, id: deckcraft_model::ShapeId, selection: &deckcraft_engine::Selection) {
        let (Some(d), Some(play)) = (self.session.active(), self.media.play_count(id)) else { return };
        if self.media.owner(id) != Some(media::Owner::Editor) || self.media_seen.get(&id).is_some_and(|(p, ..)| *p == play) {
            return;
        }
        let (slide, selected) = editor_place(&d.doc, selection);
        self.media_seen.insert(id, (play, slide, selected));
    }

    /// Media clocks. Voices belong to the open presentation: closing the last one, or switching
    /// decks, stops them. The editor's media also stops, as in PowerPoint, when its slide is left
    /// (#2329) or the clip is deselected (#2328); it keeps no position, so Play then starts it
    /// over. This
    /// runs from `logic` on every call so a minimized window keeps playing; texture upload stays
    /// in `ui`.
    pub(super) fn tick_media_clock(&mut self, ctx: &egui::Context) {
        let uid = self.session.active().map(|d| d.uid);
        self.media.set_document(uid);
        if !self.media.any_active() {
            self.media_seen.clear();
            self.session.media_status.clear();
            return;
        }
        if self.show.is_none()
            && let Some(d) = self.session.active()
        {
            let (slide, selected) = editor_place(&d.doc, &d.selection);
            let here: Vec<deckcraft_model::ShapeId> =
                if slide.is_some() { media::slide_media(&d.doc, d.selection.slide).into_iter().map(|m| m.0).collect() } else { vec![] };
            let mut stop = vec![];
            let editor: Vec<_> = self.media.ids().into_iter().filter(|id| self.media.owner(*id) == Some(media::Owner::Editor)).collect();
            for id in &editor {
                let play = self.media.play_count(*id).unwrap_or(0);
                // A clip is judged against the slide it started on and the selection since its
                // last tick (at first the one it started with), so a script that changes slide or
                // selection and plays in one batch keeps its playback.
                match self.media_seen.get_mut(id) {
                    Some((p, was_slide, was_selected)) if *p == play => {
                        // Another slide's clip can have the same shape id: a slide change stops it.
                        let left = *was_slide != slide;
                        // A selection change stops the clips it deselected. One played without
                        // selecting it (media.play from the CLI or MCP) plays on until then.
                        let deselected = *was_selected != selected && !selected.contains(id);
                        if left || deselected || !here.contains(id) {
                            stop.push(*id);
                        } else {
                            // Playing on: later changes are measured from here, so selecting the
                            // clip and then deselecting it stops it even if the selection is back
                            // where it started.
                            *was_selected = selected.clone();
                        }
                    }
                    _ if !here.contains(id) => stop.push(*id),
                    _ => {
                        self.media_seen.insert(*id, (play, slide, selected.clone()));
                    }
                }
            }
            for id in stop {
                self.media.stop(id);
            }
            self.media_seen.retain(|id, _| editor.contains(id) && self.media.status(*id).is_some());
        }
        let playing = self.media.tick_clock(monotonic_secs(), &mut self.session);
        if playing {
            ctx.request_repaint_after(std::time::Duration::from_millis(15));
        }
    }
}

/// Where the editor is: its slide (none outside the slides) and the selected shapes.
/// The editor's slide (none away from the slides) and its selected shapes, sorted so selections
/// compare as sets.
fn editor_place(
    doc: &deckcraft_model::Presentation,
    sel: &deckcraft_engine::Selection,
) -> (Option<deckcraft_model::SlideId>, Vec<deckcraft_model::ShapeId>) {
    let slide = (sel.target == deckcraft_engine::Target::Slides).then(|| doc.slides.get(sel.slide).map(|s| s.id)).flatten();
    let mut shapes = sel.shapes.clone();
    shapes.sort_unstable();
    shapes.dedup();
    (slide, shapes)
}
