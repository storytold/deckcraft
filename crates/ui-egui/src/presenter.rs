//! Bounded presenter-window messages. The audience owns the show; the remote window
//! receives previews and sends input, never a second independently advancing show.
use serde::{Deserialize, Serialize};

pub const MAX_PREVIEW_SIDE: usize = 640;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preview {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}
impl Preview {
    pub fn from_image(image: &egui::ColorImage) -> Option<Self> {
        let [w, h] = image.size;
        if w == 0 || h == 0 || w.checked_mul(h)? != image.pixels.len() {
            return None;
        }
        let scale = (MAX_PREVIEW_SIDE as f64 / w.max(h) as f64).min(1.0);
        let width = ((w as f64 * scale) as usize).max(1);
        let height = ((h as f64 * scale) as usize).max(1);
        let mut rgba = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                let pixel = image.pixels.get((y * h / height) * w + x * w / width)?;
                rgba.extend_from_slice(&pixel.to_srgba_unmultiplied());
            }
        }
        Some(Self { width, height, rgba })
    }
    pub fn image(&self) -> Option<egui::ColorImage> {
        if self.width == 0
            || self.height == 0
            || self.width > MAX_PREVIEW_SIDE
            || self.height > MAX_PREVIEW_SIDE
            || self.width.checked_mul(self.height)?.checked_mul(4)? != self.rgba.len()
        {
            return None;
        }
        Some(egui::ColorImage::from_rgba_unmultiplied([self.width, self.height], &self.rgba))
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    /// Document slide aspect used by both shown and pending presenter pictures.
    pub aspect: f32,
    pub slide: usize,
    pub total: usize,
    pub ended: bool,
    /// Rich speaker notes of the displayed slide.
    pub notes: deckcraft_model::TextBody,
    /// Audience timer duration in seconds.
    pub elapsed: f64,
    pub paused: bool,
    pub notes_px: f32,
    pub blank: Option<String>,
    /// All slides is open in the presenter window (#1866); the audience keeps the current slide.
    pub grid: bool,
    pub zoom_armed: bool,
    /// The audience sees a zoomed part of the slide.
    #[serde(default)]
    pub zoomed: bool,
    pub current: Option<Preview>,
    pub next: Option<Preview>,
    /// The All slides thumbnails, in slide order, while `grid` is on. `None` in a sent delta
    /// means "unchanged since the last snapshot the window received".
    #[serde(default)]
    pub slides: Option<Vec<Preview>>,
    /// The audience window's interface language (one of `i18n::LANGUAGES`), so the popup, its own
    /// program on the web, draws in the same one. Empty from an older build: the popup follows
    /// the system language then.
    #[serde(default)]
    pub language: String,
}

/// Draw the popup in the language of its latest snapshot (the system's before the first one).
pub fn apply_language(snapshot: Option<&Snapshot>) {
    crate::i18n::set_current(crate::i18n::Lang::from_pref(snapshot.map_or(crate::i18n::AUTO, |s| s.language.as_str())));
}

/// Images acknowledged by a successful transport send, never merely attempted images.
#[derive(Default)]
pub struct DeltaCache {
    current: Option<Preview>,
    next: Option<Preview>,
    slides: Option<Vec<Preview>>,
    acknowledged: bool,
    sent: u64,
}
impl DeltaCache {
    /// The sequence number the next successful send carries.
    pub fn seq(&self) -> u64 {
        self.sent
    }

    /// The window missed a delta, and with it maybe an image: the next send carries every image again.
    pub fn resend(&mut self) {
        self.acknowledged = false;
    }

    /// Sends changed images, acknowledging them only after the transport succeeds.
    pub fn send<E>(&mut self, mut snapshot: Snapshot, refresh: bool, send: impl FnOnce(&SnapshotDelta) -> Result<(), E>) -> Result<(), E> {
        if refresh {
            self.acknowledged = false;
        }
        let fresh = !self.acknowledged;
        let current_changed = fresh || self.current != snapshot.current;
        let next_changed = fresh || self.next != snapshot.next;
        let slides_changed = fresh || self.slides != snapshot.slides;
        let slides_present = snapshot.slides.is_some();
        if !slides_changed {
            snapshot.slides = None;
        } else if !slides_present {
            snapshot.slides = Some(Vec::new());
        }
        if !current_changed {
            snapshot.current = None;
        }
        if !next_changed {
            snapshot.next = None;
        }
        let delta = SnapshotDelta { snapshot, current_changed, next_changed, seq: self.sent };
        send(&delta)?;
        // Take ownership only after the transport has accepted the envelope.
        if current_changed {
            self.current = delta.snapshot.current;
        }
        if next_changed {
            self.next = delta.snapshot.next;
        }
        if slides_changed {
            self.slides = if slides_present { delta.snapshot.slides } else { None };
        }
        self.acknowledged = true;
        self.sent = self.sent.wrapping_add(1);
        Ok(())
    }
}
/// An action requested by a presenter window; the audience applies it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Command {
    /// Runs a show command, including the typed slide-number commands.
    Run {
        /// Registered show command identifier.
        command: String,
    },
    /// Zooms about a point in unit picture coordinates.
    Zoom {
        /// Horizontal coordinate over the picture.
        x: f32,
        /// Vertical coordinate over the picture.
        y: f32,
    },
    /// A slide chosen in the presenter window's All slides grid (#1866).
    Goto {
        /// Zero-based slide index.
        slide: usize,
    },
    /// The window missed a snapshot (its inbox was full): the audience sends every image again.
    Resync,
}
impl Command {
    /// Reads an action, refusing malformed messages and nonfinite zoom coordinates.
    pub fn from_payload(text: &str) -> Option<Self> {
        let command = serde_json::from_str(text).ok()?;
        match command {
            Self::Zoom { x, y } if !x.is_finite() || !y.is_finite() => None,
            _ => Some(command),
        }
    }

    /// Writes the action as JSON text for the window link.
    pub fn to_payload(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Presenter state with explicit image-change flags, distinguishing omission from clearing.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotDelta {
    /// The audience's current presenter state.
    pub snapshot: Snapshot,
    /// Whether to replace the current preview, including replacement with no image.
    pub current_changed: bool,
    /// Whether to replace the next preview, including replacement with no image.
    pub next_changed: bool,
    /// The send's number ([`DeltaCache::seq`]); a number that does not follow the last one received means a delta
    /// was lost.
    #[serde(default)]
    pub seq: u64,
}

impl SnapshotDelta {
    /// Reads the envelope, requiring boolean change flags and a usable document aspect.
    pub fn from_payload(text: &str) -> Option<Self> {
        let delta: Self = serde_json::from_str(text).ok()?;
        (delta.snapshot.aspect.is_finite() && delta.snapshot.aspect > 0.0).then_some(delta)
    }

    /// Writes the snapshot and its change flags as JSON text for the window link.
    pub fn to_payload(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Keeps omitted images and grid thumbnails from the previous accepted snapshot.
pub fn merge(previous: Option<Snapshot>, delta: SnapshotDelta) -> Snapshot {
    let SnapshotDelta { mut snapshot, current_changed, next_changed, .. } = delta;
    if let Some(previous) = previous {
        if !current_changed {
            snapshot.current = previous.current;
        }
        if !next_changed {
            snapshot.next = previous.next;
        }
        if snapshot.slides.is_none() {
            snapshot.slides = previous.slides;
        }
    }
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Snapshot {
        Snapshot {
            aspect: 16.0 / 9.0,
            slide: 0,
            total: 2,
            ended: false,
            notes: deckcraft_model::TextBody::default(),
            elapsed: 0.0,
            paused: false,
            notes_px: 18.0,
            blank: None,
            grid: false,
            zoom_armed: false,
            zoomed: false,
            current: Some(Preview { width: 1, height: 1, rgba: vec![255; 4] }),
            next: Some(Preview { width: 1, height: 1, rgba: vec![0; 4] }),
            slides: None,
            language: String::new(),
        }
    }

    /// The web popup is its own program: it takes the audience window's language from the
    /// snapshot, and a snapshot from an older build without one follows the system.
    #[test]
    fn the_popup_draws_in_the_audience_language() {
        crate::i18n::use_fixture("de", "@id\tlanguage.name\tDeutsch\n");
        let mut s = snapshot();
        s.language = "de".into();
        apply_language(Some(&s));
        assert_eq!(crate::i18n::current().code(), "de");
        let mut old = serde_json::to_value(&s).unwrap();
        old.as_object_mut().unwrap().remove("language");
        let old: Snapshot = serde_json::from_value(old).unwrap();
        assert_eq!(old.language, "");
        apply_language(Some(&old));
        assert_eq!(crate::i18n::current().code(), "en", "the system language, English in tests");
        apply_language(Some(&s));
        apply_language(None);
        assert_eq!(crate::i18n::current().code(), "en", "before the first snapshot");
    }

    #[test]
    fn failed_transport_retries_images_and_only_success_deduplicates() {
        let mut cache = DeltaCache::default();
        let first = snapshot();
        let failed = cache.send(first.clone(), false, |envelope| {
            let (current, next) = (envelope.current_changed, envelope.next_changed);
            let delta = &envelope.snapshot;
            assert!(current && next);
            assert_eq!(delta.current, first.current);
            assert_eq!(delta.next, first.next);
            Err("serialization or postMessage failed")
        });
        assert!(failed.is_err());
        let sent = cache.send(first.clone(), false, |envelope| {
            let (current, next) = (envelope.current_changed, envelope.next_changed);
            let delta = &envelope.snapshot;
            assert!(current && next, "a failed initial send must not suppress either image");
            assert_eq!(delta.current, first.current);
            assert_eq!(delta.next, first.next);
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
        let sent = cache.send(first.clone(), false, |envelope| {
            let (current, next) = (envelope.current_changed, envelope.next_changed);
            let delta = &envelope.snapshot;
            assert!(!current && !next);
            assert!(delta.current.is_none() && delta.next.is_none());
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
        let mut changed = first.clone();
        changed.current.as_mut().unwrap().rgba = vec![42; 4];
        let failed = cache.send(changed.clone(), false, |envelope| {
            let (current, next) = (envelope.current_changed, envelope.next_changed);
            assert!(current && !next);
            Err(())
        });
        assert!(failed.is_err());
        let sent = cache.send(changed.clone(), false, |envelope| {
            let (current, next) = (envelope.current_changed, envelope.next_changed);
            let delta = &envelope.snapshot;
            assert!(current && !next, "unchanged retry after a failed changed-image send");
            assert_eq!(delta.current, changed.current);
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
    }

    #[test]
    fn transport_refreshes_new_sessions_reloads_and_clears_previews() {
        let mut cache = DeltaCache::default();
        let mut populated = snapshot();
        populated.slides = Some(vec![populated.current.clone().unwrap(), populated.next.clone().unwrap()]);
        for refresh in [false, true, true] {
            let sent = cache.send(populated.clone(), refresh, |envelope| {
                let (current, next) = (envelope.current_changed, envelope.next_changed);
                let delta = &envelope.snapshot;
                assert!(current && next);
                assert!(delta.current.is_some() && delta.next.is_some());
                assert_eq!(delta.slides, populated.slides);
                Ok::<_, ()>(())
            });
            assert!(sent.is_ok());
        }
        let failed = cache.send(populated.clone(), true, |envelope| {
            let (current, next) = (envelope.current_changed, envelope.next_changed);
            let delta = &envelope.snapshot;
            assert!(current && next);
            assert_eq!(delta.slides, populated.slides);
            Err(())
        });
        assert!(failed.is_err());
        // The ready handshake is consumed once; a retry must remember its failed refresh.
        let sent = cache.send(populated.clone(), false, |envelope| {
            let (current, next) = (envelope.current_changed, envelope.next_changed);
            let delta = &envelope.snapshot;
            assert!(current && next, "reload refresh must survive a failed send");
            assert_eq!(delta.slides, populated.slides);
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
        let mut cleared = snapshot();
        cleared.current = None;
        cleared.next = None;
        let failed = cache.send(cleared.clone(), false, |envelope| {
            let (current, next) = (envelope.current_changed, envelope.next_changed);
            let delta = &envelope.snapshot;
            assert!(current && next);
            assert!(delta.slides.as_ref().unwrap().is_empty());
            Err(())
        });
        assert!(failed.is_err());
        let sent = cache.send(cleared.clone(), false, |envelope| {
            let (current, next) = (envelope.current_changed, envelope.next_changed);
            let delta = &envelope.snapshot;
            assert!(current && next, "clearing images is retried too");
            assert!(delta.current.is_none() && delta.next.is_none());
            assert!(delta.slides.as_ref().unwrap().is_empty());
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
        let sent = cache.send(cleared.clone(), true, |envelope| {
            let (current, next) = (envelope.current_changed, envelope.next_changed);
            let delta = &envelope.snapshot;
            assert!(current && next, "a fresh peer must receive explicit clears even when the cached images are absent");
            assert!(delta.current.is_none() && delta.next.is_none());
            assert!(delta.slides.as_ref().unwrap().is_empty());
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
        let sent = cache.send(cleared, false, |envelope| {
            let (current, next) = (envelope.current_changed, envelope.next_changed);
            let delta = &envelope.snapshot;
            assert!(!current && !next);
            assert!(delta.slides.is_none());
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
    }

    #[test]
    fn acknowledged_previews_keep_their_allocations_and_wire_state() {
        let mut cache = DeltaCache::default();
        let mut first = snapshot();
        first.slides = Some(vec![first.current.clone().unwrap()]);
        let current = first.current.as_ref().unwrap().rgba.as_ptr();
        let next = first.next.as_ref().unwrap().rgba.as_ptr();
        let grid = first.slides.as_ref().unwrap().as_ptr();
        let grid_pixels = first.slides.as_ref().unwrap()[0].rgba.as_ptr();

        let sent = cache.send(first, false, |delta| {
            assert_eq!(delta.snapshot.current.as_ref().unwrap().rgba.as_ptr(), current);
            assert_eq!(delta.snapshot.next.as_ref().unwrap().rgba.as_ptr(), next);
            assert_eq!(delta.snapshot.slides.as_ref().unwrap().as_ptr(), grid);
            assert_eq!(delta.snapshot.slides.as_ref().unwrap()[0].rgba.as_ptr(), grid_pixels);
            let decoded = SnapshotDelta::from_payload(&delta.to_payload()).unwrap();
            assert_eq!(decoded.seq, 0);
            assert!(decoded.current_changed && decoded.next_changed);
            assert_eq!(decoded.snapshot.current, delta.snapshot.current);
            assert_eq!(decoded.snapshot.next, delta.snapshot.next);
            assert_eq!(decoded.snapshot.slides, delta.snapshot.slides);
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
        assert_eq!(cache.current.as_ref().unwrap().rgba.as_ptr(), current);
        assert_eq!(cache.next.as_ref().unwrap().rgba.as_ptr(), next);
        assert_eq!(cache.slides.as_ref().unwrap().as_ptr(), grid);
        assert_eq!(cache.slides.as_ref().unwrap()[0].rgba.as_ptr(), grid_pixels);
        assert_eq!(cache.seq(), 1);

        let mut cleared = snapshot();
        cleared.current = None;
        cleared.next = None;
        let failed = cache.send(cleared.clone(), false, |delta| {
            assert_eq!(delta.seq, 1);
            assert!(delta.current_changed && delta.next_changed);
            assert!(delta.snapshot.slides.as_ref().unwrap().is_empty());
            Err(())
        });
        assert!(failed.is_err());
        assert_eq!(cache.seq(), 1);
        assert_eq!(cache.current.as_ref().unwrap().rgba.as_ptr(), current);
        assert_eq!(cache.slides.as_ref().unwrap().as_ptr(), grid);

        let sent = cache.send(cleared.clone(), false, |delta| {
            let decoded = SnapshotDelta::from_payload(&delta.to_payload()).unwrap();
            assert_eq!(decoded.seq, 1);
            assert!(decoded.current_changed && decoded.next_changed);
            assert!(decoded.snapshot.current.is_none() && decoded.snapshot.next.is_none());
            assert!(decoded.snapshot.slides.as_ref().unwrap().is_empty());
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
        assert!(cache.slides.is_none());
        cleared.slides = Some(Vec::new());
        let sent = cache.send(cleared.clone(), false, |delta| {
            assert_eq!(delta.seq, 2);
            assert!(!delta.current_changed && !delta.next_changed);
            assert!(delta.snapshot.slides.as_ref().unwrap().is_empty());
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
        let sent = cache.send(cleared.clone(), false, |delta| {
            assert_eq!(delta.seq, 3);
            assert!(delta.snapshot.slides.is_none());
            Err(())
        });
        assert!(sent.is_err());
        assert_eq!(cache.seq(), 3);
        cache.resend();
        let sent = cache.send(cleared, false, |delta| {
            assert_eq!(delta.seq, 3);
            assert!(delta.current_changed && delta.next_changed);
            assert!(delta.snapshot.slides.as_ref().unwrap().is_empty());
            Ok::<_, ()>(())
        });
        assert!(sent.is_ok());
        assert_eq!(cache.seq(), 4);
    }

    struct PopupTrial {
        snapshot: Snapshot,
        sent: Vec<Command>,
        rerun: bool,
    }

    fn popup_harness(snapshot: Snapshot) -> egui_kittest::Harness<'static, PopupTrial> {
        use crate::presenter_view::{NextPic, PresenterModel, PreviewPic, presenter_body};
        use crate::show::commands::ShowCommands;
        use craft::ui::primitives::{Revision, TextureStore, TextureStoreOptions};
        use craft::ui::runtime::commands::CommandSet as _;
        use craft::ui::runtime::env::{RootEnv, WindowKey};
        use craft::ui::runtime::frame::FrameInput;
        use craft::ui::shell::{AppShell, embed};

        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1000.0, 700.0))
            .with_step_dt(1.0 / 60.0)
            .with_context_setup(|ctx| {
                let install = craft::ui::runtime::InstallSpec::new(Default::default(), std::sync::Arc::new(craft::window::system::NoWindows));
                embed::install(ctx, install, &crate::app::ui_fonts()).unwrap();
                embed::before_input(ctx, |_| FrameInput::new(RootEnv::default()));
            })
            .build_ui_state(
                |ui, trial: &mut PopupTrial| {
                    let store = TextureStore::in_context(ui.ctx(), "presenter-trial", TextureStoreOptions::thumbnails());
                    let pictures: Vec<_> = trial
                        .snapshot
                        .slides
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .enumerate()
                        .map(|(index, preview)| {
                            let image = preview.image()?;
                            Some(store.get_or_put(ui.ctx(), index, Revision::new(0), || image))
                        })
                        .collect();
                    AppShell::new(WindowKey::main())
                        .page(
                            true,
                            ShowCommands::SCOPE,
                            |_| None,
                            |ui, cx, trial: &mut PopupTrial| {
                                let snapshot = &trial.snapshot;
                                let model = PresenterModel {
                                    aspect: snapshot.aspect,
                                    slide: snapshot.slide,
                                    total: snapshot.total,
                                    ended: snapshot.ended,
                                    elapsed: snapshot.elapsed,
                                    paused: snapshot.paused,
                                    notes: &snapshot.notes,
                                    notes_px: snapshot.notes_px,
                                    blank: None,
                                    grid: snapshot.grid,
                                    zoom_armed: snapshot.zoom_armed,
                                    zoomed: snapshot.zoomed,
                                    zoom_frame: None,
                                    current: PreviewPic::Pending,
                                    next: NextPic::Pending,
                                    slides: crate::show::GridSource::Pictures(&pictures),
                                };
                                presenter_body(ui, cx, &model, &mut trial.sent);
                            },
                        )
                        .show(ui, trial);
                    // Replaying a pass within the same frame must not replay its presses.
                    if trial.rerun && ui.ctx().current_pass_index() == 0 {
                        ui.ctx().request_discard("exercise presenter input in a second pass");
                    }
                },
                PopupTrial { snapshot, sent: Vec::new(), rerun: false },
            );
        harness.state_mut().rerun = true;
        harness
    }

    #[test]
    fn popup_input_is_forwarded_once_without_advancing_its_own_state() {
        use crate::show::commands::ShowCommands;
        use craft::ui::runtime::commands::CommandSet as _;
        use egui_kittest::kittest::Queryable;
        let data = snapshot();
        let original_slide = data.slide;
        let mut h = popup_harness(data);
        h.run_steps(2);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Next ▶").click();
        h.run_steps(2);
        let next = Command::Run { command: ShowCommands::Next.id().into() };
        assert_eq!(h.state().sent, vec![next.clone()]);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Next ▶").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        assert_eq!(h.state().sent, vec![next.clone(), next], "Space and the focused button must emit one action per press");
        assert_eq!(h.state().snapshot.slide, original_slide, "only an audience snapshot changes the displayed position");
    }

    #[test]
    fn zoom_reads_on_while_the_audience_is_zoomed() {
        use egui::accesskit::Toggled;
        use egui_kittest::kittest::{NodeT, Queryable};
        for zoomed in [false, true] {
            let mut snapshot = snapshot();
            snapshot.zoomed = zoomed;
            let mut h = popup_harness(snapshot);
            h.run_steps(2);
            let on = h.get_by_label("Zoom").accesskit_node().toggled() == Some(Toggled::True);
            assert_eq!(on, zoomed, "Zoom stays on after the zoom click has zoomed the audience, as the audience window shows it");
        }
    }

    #[test]
    fn all_slides_opens_in_the_popup_and_picks_a_slide() {
        use egui_kittest::kittest::Queryable;
        let thumb = Preview { width: 16, height: 9, rgba: vec![200; 16 * 9 * 4] };
        let mut snapshot = snapshot();
        snapshot.total = 3;
        snapshot.grid = true;
        snapshot.slides = Some(vec![thumb.clone(), thumb.clone(), thumb]);
        let original_slide = snapshot.slide;
        let mut h = popup_harness(snapshot);
        h.run_steps(2);
        assert!(h.query_by_label("Notes").is_none(), "the grid replaces the presenter panes, as on desktop (#1866)");
        h.get_by_label("3").click();
        h.run_steps(2);
        assert_eq!(h.state().sent, vec![Command::Goto { slide: 2 }]);
        h.get_by_label("3").focus();
        h.run_steps(2);
        let before_enter = h.state().sent.len();
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        let picked: Vec<_> = h.state().sent[before_enter..].iter().filter(|command| matches!(command, Command::Goto { .. })).collect();
        assert_eq!(picked, vec![&Command::Goto { slide: 2 }], "Enter chooses the focused tile once");
        assert_eq!(h.state().snapshot.slide, original_slide);
        // PLAN: assumed enter_with_the_presenter_grid_open_moves_to_the_picked_slide_only in show/tests.rs (show-w10)
    }

    #[test]
    fn malformed_thumbnail_keeps_other_slides_and_indices() {
        use egui_kittest::kittest::Queryable;
        let thumb = Preview { width: 16, height: 9, rgba: vec![200; 16 * 9 * 4] };
        let bad = Preview { width: 1, height: 1, rgba: vec![0; 3] };
        let mut snapshot = snapshot();
        snapshot.total = 3;
        snapshot.grid = true;
        snapshot.slides = Some(vec![thumb.clone(), bad, thumb]);
        let mut h = popup_harness(snapshot);
        h.run_steps(2);
        for label in ["1", "2", "3"] {
            assert!(h.query_by_label(label).is_some(), "tile {label} stays visible when another thumbnail fails to decode");
        }
        h.get_by_label("3").click();
        h.run_steps(2);
        assert_eq!(h.state().sent, vec![Command::Goto { slide: 2 }], "clicking tile 3 still targets slide index 2");
    }

    #[test]
    fn all_slides_grid_shows_cap_notice_past_48_slides() {
        use egui_kittest::kittest::Queryable;
        let thumb = Preview { width: 16, height: 9, rgba: vec![200; 16 * 9 * 4] };
        let mut snapshot = snapshot();
        snapshot.total = 50;
        snapshot.grid = true;
        snapshot.slides = Some(vec![thumb; 48]);
        let mut h = popup_harness(snapshot);
        h.run_steps(2);
        assert!(h.query_by_label("First 48 slides").is_some(), "remote All-slides grid discloses the 48-slide cap when total > 48");
    }

    #[test]
    fn previews_are_bounded_and_bad_dimensions_are_rejected() {
        let image = egui::ColorImage::filled([1280, 720], egui::Color32::RED);
        let p = Preview::from_image(&image).unwrap();
        assert!(p.width.max(p.height) <= MAX_PREVIEW_SIDE);
        assert!((p.width * 720).abs_diff(p.height * 1280) <= 1280);
        assert_eq!(p.image().unwrap().pixels[0], image.pixels[0]);
        for (width, height, rgba) in [(usize::MAX, 1, vec![]), (0, 1, vec![]), (1, 1, vec![0; 3]), (641, 1, vec![0; 2564])] {
            assert!(Preview { width, height, rgba }.image().is_none());
        }
    }

    #[test]
    fn a_delta_that_marks_an_image_unchanged_keeps_the_one_the_window_has() {
        let mut previous = snapshot();
        previous.slides = Some(vec![previous.current.clone().unwrap()]);
        let mut incoming = snapshot();
        incoming.current = None;
        incoming.next = None;
        incoming.elapsed += 1.0;
        let decode = |snapshot: Snapshot, current_changed, next_changed| {
            let delta = SnapshotDelta { snapshot, current_changed, next_changed, seq: 0 };
            SnapshotDelta::from_payload(&delta.to_payload()).unwrap()
        };
        let kept = merge(Some(previous.clone()), decode(incoming.clone(), false, false));
        assert_eq!(kept.current, previous.current);
        assert_eq!(kept.next, previous.next);
        assert_eq!(kept.slides, previous.slides);
        assert!(kept.elapsed > previous.elapsed);

        let current_cleared = merge(Some(previous.clone()), decode(incoming.clone(), true, false));
        assert!(current_cleared.current.is_none());
        assert_eq!(current_cleared.next, previous.next);
        let next_cleared = merge(Some(previous.clone()), decode(incoming.clone(), false, true));
        assert_eq!(next_cleared.current, previous.current);
        assert!(next_cleared.next.is_none());

        // Arrival order matters: omission after an explicit clear must preserve the clear.
        let cleared = merge(Some(kept.clone()), decode(incoming.clone(), true, true));
        let after_clear = merge(Some(cleared), decode(incoming.clone(), false, false));
        assert!(after_clear.current.is_none() && after_clear.next.is_none());
        incoming.slides = Some(Vec::new());
        let grid_cleared = merge(Some(previous.clone()), decode(incoming.clone(), false, false));
        assert!(grid_cleared.slides.as_ref().unwrap().is_empty());

        // Without a previous window state, even false flags retain the payload's pictures.
        let first = merge(None, decode(previous.clone(), false, false));
        assert_eq!(first.current, previous.current);
        assert_eq!(first.next, previous.next);
        assert_eq!(first.slides, previous.slides);
    }

    #[test]
    fn a_payload_that_does_not_parse_or_names_an_unknown_variant_is_refused() {
        use crate::show::commands::ShowCommands;
        use craft::ui::runtime::commands::CommandSet as _;

        for text in [
            "not JSON",
            r#"{"Unknown":{}}"#,
            r#"{"Digit":{"digit":7}}"#,
            r#"{"Digit":{"digit":12}}"#,
            r#"{"Zoom":{"x":null,"y":0.5}}"#,
            r#"{"Zoom":{"x":1e39,"y":0.5}}"#,
            r#"{"Zoom":{"x":0.5,"y":-1e39}}"#,
        ] {
            assert!(Command::from_payload(text).is_none(), "refuse {text}");
        }
        for command in [
            Command::Run { command: ShowCommands::Next.id().into() },
            Command::Run { command: ShowCommands::Digit7.id().into() },
            Command::Goto { slide: 2 },
            Command::Zoom { x: 0.25, y: 0.75 },
        ] {
            assert_eq!(Command::from_payload(&command.to_payload()), Some(command));
        }
        let envelope = SnapshotDelta { snapshot: snapshot(), current_changed: true, next_changed: false, seq: 0 };
        let wire = envelope.to_payload();
        let decoded = SnapshotDelta::from_payload(&wire).unwrap();
        assert_eq!(decoded.snapshot.current, envelope.snapshot.current);
        assert_eq!(decoded.snapshot.next, envelope.snapshot.next);
        assert_eq!(decoded.current_changed, envelope.current_changed);
        assert_eq!(decoded.next_changed, envelope.next_changed);
        let valid: serde_json::Value = serde_json::from_str(&wire).unwrap();
        for flag in ["currentChanged", "nextChanged"] {
            let mut omitted = valid.clone();
            omitted.as_object_mut().unwrap().remove(flag);
            assert!(SnapshotDelta::from_payload(&omitted.to_string()).is_none());
            for value in [serde_json::Value::Null, serde_json::json!(0), serde_json::json!("false")] {
                let mut malformed = valid.clone();
                malformed[flag] = value;
                assert!(SnapshotDelta::from_payload(&malformed.to_string()).is_none());
            }
        }
        for aspect in [serde_json::json!(0), serde_json::json!(-1), serde_json::Value::Null] {
            let mut malformed = valid.clone();
            malformed["snapshot"]["aspect"] = aspect;
            assert!(SnapshotDelta::from_payload(&malformed.to_string()).is_none());
        }
        assert!(SnapshotDelta::from_payload("not JSON").is_none());
    }
    mod receive_tests;
}
