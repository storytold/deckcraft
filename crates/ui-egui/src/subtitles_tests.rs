//! Live captions: the host state machine, exercised with the deterministic fake provider.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_asr::{Event, FakeTranscriber, ModelState, ModelStatus, Position, ProviderState, SubtitleSettings, Transcriber};

use crate::subtitles::Subtitles;

/// A unique, empty temp path per call: the tests run in parallel, and two of them sharing a
/// path would race on `remove_dir_all`.
fn temp_dir(name: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!("deckcraft-subtitles-{}-{name}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// A starting provider that verified the files supplies the host's readiness, so a cold show
/// start does not hash the same 151 MB a second time in a host check.
#[test]
fn the_starting_provider_supplies_model_readiness() {
    let settings = on(SubtitleSettings::default());
    let dir = std::path::PathBuf::from("/models/verified-by-the-provider");
    let verified = ModelStatus { state: ModelState::Ready, dir: Some(dir), problem: None };
    let mut subs = Subtitles::default();
    // `locate()` reports this folder by presence alone: Ready, but nothing hashed yet. The
    // provider loaded the same folder; the production directory filter still applies to it.
    subs.set_presence_only(verified.clone());
    subs.install(Box::new(FakeTranscriber::scripted(&["hello"]).verified(verified)), &settings);
    subs.sync(&settings, true);
    assert!(subs.is_checked(), "the provider's own hash counts as the host's check");
    assert!(subs.available(), "the provider's check must stand without a second host hash");
}

fn on(settings: SubtitleSettings) -> SubtitleSettings {
    SubtitleSettings { on: true, ..settings }
}

#[test]
fn partial_then_final_lines_become_the_caption() {
    let settings = on(SubtitleSettings { position: Position::BottomOverlay, ..Default::default() });
    let mut subs = Subtitles::default();
    subs.install(Box::new(FakeTranscriber::scripted(&["hello"])), &settings);
    assert!(subs.caption.is_none(), "nothing is drawn before the first line");
    subs.sync(&settings, true);
    assert_eq!(subs.caption.as_deref(), Some("hello"));
    subs.sync(&settings, true);
    assert_eq!(subs.caption.as_deref(), Some("hello"), "a final line stays until the next one");
    assert!(subs.is_running());
}

#[test]
fn a_provider_failure_is_reported_once_and_leaves_the_show_alone() {
    let settings = on(SubtitleSettings::default());
    let mut subs = Subtitles::default();
    subs.install(Box::new(FakeTranscriber::failing("model hash mismatch")), &settings);
    let message = subs.sync(&settings, true).expect("one report");
    assert!(message.contains("model hash mismatch"), "{message}");
    assert_eq!(subs.status().state, ProviderState::Failed);
    assert!(!subs.is_running(), "a failed provider is dropped");
    // The show keeps running: the same settings do not restart and do not report again.
    assert_eq!(subs.sync(&settings, true), None);
    assert!(subs.caption.is_none());
    // Changing the settings retries, as the user asked.
    let other = on(SubtitleSettings { spoken: "es".into(), ..Default::default() });
    subs.install(Box::new(FakeTranscriber::scripted(&["hola"])), &other);
    subs.sync(&other, true);
    assert_eq!(subs.caption.as_deref(), Some("hola"));
}

#[test]
fn ending_the_show_stops_the_stream_and_takes_the_caption_with_it() {
    let settings = on(SubtitleSettings::default());
    let mut subs = Subtitles::default();
    subs.install(Box::new(FakeTranscriber::scripted(&["a line"])), &settings);
    subs.sync(&settings, true);
    assert!(subs.caption.is_some());
    subs.sync(&settings, false);
    assert!(subs.caption.is_none(), "the caption does not outlive the show");
    assert!(!subs.is_running(), "no thread and no microphone are left");
    assert_eq!(subs.status().state, ProviderState::Stopped);
    // Calling it again is harmless (the show was already closed).
    subs.sync(&settings, false);
    assert!(!subs.is_running());
}

#[test]
fn turning_captions_off_clears_the_caption_and_stops() {
    let settings = on(SubtitleSettings::default());
    let mut subs = Subtitles::default();
    subs.install(Box::new(FakeTranscriber::scripted(&["a line"])), &settings);
    subs.sync(&settings, true);
    let off = SubtitleSettings { on: false, ..settings.clone() };
    subs.sync(&off, true);
    assert!(subs.caption.is_none());
    assert!(!subs.is_running());
    assert_eq!(subs.status().state, ProviderState::Idle);
    // Turning them back on starts a fresh stream (the same settings may run again).
    subs.install(Box::new(FakeTranscriber::scripted(&["again"])), &settings);
    subs.sync(&settings, true);
    assert_eq!(subs.caption.as_deref(), Some("again"));
}

#[test]
fn a_missing_model_is_reported_once_and_does_not_restart_each_frame() {
    let dir = temp_dir("missing");
    let _ = std::fs::remove_dir_all(&dir);
    let settings = on(SubtitleSettings::default());
    let mut subs = Subtitles::default();
    subs.set_model_dir(dir);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let first = subs.sync(&settings, true).expect("a missing model is reported");
        assert!(first.contains("not installed"), "{first}");
        assert_eq!(subs.sync(&settings, true), None, "the failure is not repeated every frame");
        assert!(!subs.is_running());
    }
    #[cfg(target_arch = "wasm32")]
    {
        assert!(subs.sync(&settings, true).is_some());
    }
}
#[test]
fn a_check_that_cannot_start_reports_instead_of_hashing_on_the_ui_thread() {
    let dir = temp_dir("present");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    for name in ["model.safetensors", "config.json", "tokenizer.json"] {
        std::fs::write(dir.join(name), b"not the model").expect("write");
    }
    let mut subs = Subtitles::default();
    subs.adopt_dir(dir.clone());
    assert_eq!(subs.presence_state(), ModelState::Ready, "presence is reported at once");
    subs.verify_unavailable();
    assert!(!subs.is_verifying(), "no worker means no repaint wait");
    assert_eq!(subs.presence_state(), ModelState::Ready, "the presence-only state is kept, not hashed here");
    assert!(subs.verify_error.as_deref().is_some_and(|e| e.contains("background check")), "the dialog names the failure: {:?}", subs.verify_error);
    assert!(!subs.available(), "presence without a finished hash check is not available");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cosmetic_settings_do_not_restart_the_stream() {
    let settings = on(SubtitleSettings::default());
    let mut subs = Subtitles::default();
    subs.install(Box::new(FakeTranscriber::scripted(&["steady"])), &settings);
    subs.sync(&settings, true);
    assert!(subs.is_running());
    let moved = on(SubtitleSettings { position: Position::TopOverlay, font_pt: 40.0, ..settings.clone() });
    subs.sync(&moved, true);
    assert!(subs.is_running(), "moving the caption keeps the audio");
    assert_eq!(subs.caption.as_deref(), Some("steady"));
}

#[test]
fn the_fake_provider_reports_lines_through_the_host() {
    let mut fake = FakeTranscriber::scripted(&["one", "two"]);
    assert!(fake.start().is_ok());
    assert_eq!(fake.poll(), vec![Event::Partial { text: "one".into() }]);
    fake.stop();
    assert!(fake.poll().is_empty());
}

#[test]
fn adopting_a_folder_verifies_it_off_the_ui_thread() {
    let dir = temp_dir("adopt");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    for name in ["model.safetensors", "config.json", "tokenizer.json"] {
        std::fs::write(dir.join(name), b"not the model").expect("write");
    }
    let settings = SubtitleSettings::default();
    let mut subs = Subtitles::default();
    subs.adopt_dir(dir.clone());
    // Read without polling: the worker may finish at any moment, and this asserts what `adopt_dir`
    // reports before it does.
    assert_eq!(subs.presence_state(), ModelState::Ready, "the presence check reports without waiting for the hash");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        subs.sync(&settings, false);
        if subs.model().state != ModelState::Ready {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(subs.model().state, ModelState::Corrupt, "the full check still runs, and reports the wrong contents");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_provider_that_stops_on_its_own_takes_the_caption_with_it() {
    let settings = on(SubtitleSettings::default());
    let mut subs = Subtitles::default();
    subs.install(Box::new(FakeTranscriber::new(vec![Event::partial("half a line"), Event::Stopped])), &settings);
    subs.sync(&settings, true);
    assert_eq!(subs.caption.as_deref(), Some("half a line"));
    subs.sync(&settings, true);
    assert!(subs.caption.is_none(), "a stopped provider leaves no live-looking line on screen");
    assert_eq!(subs.status().state, ProviderState::Stopped);
    assert!(!subs.is_running());
}

#[cfg(not(target_arch = "wasm32"))]
fn missing_model_dir() -> std::path::PathBuf {
    temp_dir("restart")
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_second_show_starts_again_after_the_first_one_ended() {
    let settings = on(SubtitleSettings::default());
    let mut subs = Subtitles::default();
    subs.set_model_dir(missing_model_dir());
    let first = subs.sync(&settings, true).expect("a missing model is reported");
    assert!(first.contains("not installed"), "{first}");
    subs.sync(&settings, false);
    // Ending a show must not remember that captions "already started": the next one tries again.
    let second = subs.sync(&settings, true).expect("the next show reports again");
    assert!(second.contains("not installed"), "{second}");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_settings_change_restarts_a_running_stream() {
    let settings = on(SubtitleSettings::default());
    let mut subs = Subtitles::default();
    subs.set_model_dir(missing_model_dir());
    subs.install(Box::new(FakeTranscriber::scripted(&["one"])), &settings);
    subs.sync(&settings, true);
    assert!(subs.is_running());
    // The model vanished after the provider started; a spoken-language change must still stop the
    // old stream and attempt the new settings instead of keeping the stale provider.
    let changed = on(SubtitleSettings { spoken: "es".into(), ..settings.clone() });
    let message = subs.sync(&changed, true).expect("the restart is reported");
    assert!(message.contains("not installed"), "{message}");
    assert!(!subs.is_running(), "the provider started with the old settings was stopped");
    assert!(subs.caption.is_none(), "the old stream's line does not outlive the restart");
}

#[test]
fn stopping_reports_stopped_and_a_failure_survives() {
    let settings = on(SubtitleSettings::default());
    let mut subs = Subtitles::default();
    subs.install(Box::new(FakeTranscriber::scripted(&["a"])), &settings);
    subs.sync(&settings, true);
    assert_eq!(subs.status().state, ProviderState::Running);
    subs.stop();
    assert_eq!(subs.status().state, ProviderState::Stopped, "the engine is not told captions are still live");

    let mut failed = Subtitles::default();
    failed.install(Box::new(FakeTranscriber::failing("no microphone")), &settings);
    failed.sync(&settings, true);
    assert_eq!(failed.status().state, ProviderState::Failed);
    failed.stop();
    assert_eq!(failed.status().state, ProviderState::Failed, "the failure stays visible after a stop");
}

#[test]
fn a_caption_is_drawn_only_when_the_show_can_show_it() {
    use crate::subtitles::caption_line;
    assert_eq!(caption_line(true, false, false, false, Some("hello")), Some("hello"));
    assert_eq!(caption_line(false, false, false, false, Some("hello")), None, "captions are off");
    assert_eq!(caption_line(true, true, false, false, Some("hello")), None, "the show ended");
    assert_eq!(caption_line(true, false, true, false, Some("hello")), None, "the grid is up");
    assert_eq!(caption_line(true, false, false, true, Some("hello")), None, "the screen is blank");
    assert_eq!(caption_line(true, false, false, false, None), None);
    assert_eq!(caption_line(true, false, false, false, Some("   ")), None, "whitespace is not a caption");
    assert_eq!(caption_line(true, false, false, false, Some("  padded  ")), Some("padded"));
}

#[test]
fn the_caption_layout_is_cached_until_its_key_changes() {
    use crate::subtitles::CaptionCache;
    use deckcraft_asr::caption::{self, LayoutInput};
    let screen = caption::Rect::new(0.0, 0.0, 1280.0, 720.0);
    let slide = caption::Rect::new(80.0, 45.0, 1120.0, 630.0);
    let input = LayoutInput::new(screen, slide, Position::BottomOverlay, "one two three four five six seven eight nine ten");
    let mut cache = CaptionCache::default();
    let first = cache.layout(&input).clone();
    let second = cache.layout(&input).clone();
    assert_eq!(first, second);
    let mut changed = input.clone();
    changed.text = "other words that wrap differently and then some more words";
    let third = cache.layout(&changed).clone();
    assert_ne!(first.lines, third.lines, "a changed transcript is laid out again");
    let mut moved = input.clone();
    moved.position = Position::TopOverlay;
    let fourth = cache.layout(&moved).clone();
    assert_eq!(fourth.position, Position::TopOverlay);
}

#[test]
fn a_short_screen_shows_only_the_lines_that_fit() {
    use deckcraft_asr::caption::{self, LayoutInput};
    let screen = caption::Rect::new(0.0, 0.0, 320.0, 120.0);
    let slide = caption::Rect::new(10.0, 10.0, 300.0, 100.0);
    let mut input = LayoutInput::new(screen, slide, Position::BottomOverlay, "a b c d e f g h i j k l m n o p q r s t");
    input.font_pt = deckcraft_asr::caption::MAX_FONT_PT;
    input.max_lines = deckcraft_asr::caption::MAX_LINES_CAP;
    let laid = caption::layout(&input);
    let fit = crate::subtitles::visible_lines(&laid);
    assert!(fit <= laid.lines.len());
    assert!(fit as f64 * laid.line_height <= laid.rect.h + 0.001, "the drawn lines fit the capped box");
}

/// A box holding fewer lines than the wrap keeps the newest ones: the oldest words are dropped
/// first, so the oldest lines must drop first too.
#[test]
fn a_short_screen_keeps_the_newest_caption_lines() {
    let lines: Vec<String> = ["one", "two", "three", "four"].iter().map(|s| (*s).to_string()).collect();
    let kept: Vec<&str> = crate::subtitles::fitting_lines(&lines, 2).iter().map(String::as_str).collect();
    assert_eq!(kept, ["three", "four"]);
    let all: Vec<&str> = crate::subtitles::fitting_lines(&lines, 9).iter().map(String::as_str).collect();
    assert_eq!(all, ["one", "two", "three", "four"], "a box that holds every line keeps all of them");
    assert!(crate::subtitles::fitting_lines(&lines, 0).is_empty());
}

/// A box one float ulp short of `lines * line_height` still holds every line it sized for.
#[test]
fn a_fractionally_short_box_shows_all_its_lines() {
    let laid = deckcraft_asr::caption::CaptionLayout {
        rect: deckcraft_asr::caption::Rect::new(0.0, 0.0, 100.0, 7.0 * 10.0 - 1e-7),
        lines: vec!["a".to_string(); 7],
        position: Position::BottomOverlay,
        font_pt: 8.02,
        line_height: 10.0,
        clipped: false,
        overlaps_slide: false,
    };
    assert_eq!(crate::subtitles::visible_lines(&laid), 7);
}

#[test]
fn the_microphone_list_is_enumerated_once() {
    let mut subs = Subtitles::default();
    let first: *const String = subs.microphones().as_ptr();
    let second: *const String = subs.microphones().as_ptr();
    assert_eq!(first, second, "the second frame reuses the cached list");
    subs.refresh_microphones();
    assert!(!subs.microphones_cached(), "a refresh drops the snapshot so the next ask enumerates the host again");
}

/// Opening Subtitle Settings leaves a valid language the menu does not list alone (the command
/// accepts all 99 Whisper codes), refreshes the device list, and Cancel still restores the
/// values the dialog itself changed.
#[test]
fn opening_subtitle_settings_keeps_languages_and_cancel_restores_them() {
    use egui_kittest::kittest::Queryable;
    let mut session = deckcraft_engine::Session::with_new();
    session.prefs.subtitles.spoken = "ca".into();
    session.prefs.subtitles.subtitle = "fi".into();
    session.prefs.subtitles.on = false;
    let mut h = crate::test_harness::harness(session, crate::Services::default());
    // The harness build has no craft-fonts input; drawing the dialog must not panic on a glyph.
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    h.state_mut().open_dialog("subtitles", serde_json::json!({}));
    h.run_steps(3);
    assert!(h.state().subtitles.dialog_open);
    assert_eq!(h.state().session.prefs.subtitles.spoken, "ca", "a valid code outside the menu is kept");
    assert_eq!(h.state().session.prefs.subtitles.subtitle, "fi");
    // A change made through the dialog applies immediately; Cancel puts it back.
    h.get_by_label("Always use subtitles in the slide show").click();
    h.run_steps(2);
    assert!(h.state().session.prefs.subtitles.on, "the dialog change applies immediately");
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(!h.state().subtitles.dialog_open);
    assert!(!h.state().session.prefs.subtitles.on, "Cancel restores the caption switch the dialog changed");
    assert_eq!(h.state().session.prefs.subtitles.spoken, "ca", "an untouched language keeps its value");
    assert_eq!(h.state().session.prefs.subtitles.subtitle, "fi");
}

/// Cancel must not overwrite a newer caption decision made through desktop control while the
/// dialog was open with captions on.
#[test]
fn cancel_does_not_overwrite_a_newer_caption_decision() {
    use egui_kittest::kittest::Queryable;
    let mut session = deckcraft_engine::Session::with_new();
    session.prefs.subtitles.on = true;
    session.prefs.subtitles.spoken = "ca".into();
    let mut h = crate::test_harness::harness(session, crate::Services::default());
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    h.state_mut().open_dialog("subtitles", serde_json::json!({}));
    h.run_steps(3);
    assert!(h.state().subtitles.dialog_open);
    h.state_mut().run("show.subtitles", serde_json::json!({"on": false})).unwrap();
    assert!(!h.state().session.prefs.subtitles.on, "desktop control turned captions off");
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(!h.state().subtitles.dialog_open);
    assert!(!h.state().session.prefs.subtitles.on, "Cancel leaves the newer desktop decision intact");
    assert_eq!(h.state().session.prefs.subtitles.spoken, "ca");
}

/// Close keeps the settings applied while the window is open; only Cancel restores the baseline.
/// The window must also stay open across frames until the user closes it.
#[test]
fn closing_subtitle_settings_keeps_the_changes() {
    use egui_kittest::kittest::Queryable;
    let mut session = deckcraft_engine::Session::with_new();
    session.prefs.subtitles.on = false;
    let mut h = crate::test_harness::harness(session, crate::Services::default());
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    h.state_mut().open_dialog("subtitles", serde_json::json!({}));
    h.run_steps(3);
    assert!(h.state().subtitles.dialog_open, "the window stays open while the user has not closed it");
    h.state_mut().run("show.subtitles", serde_json::json!({"spoken": "es"})).unwrap();
    h.get_by_label("Close").click();
    h.run_steps(2);
    assert!(!h.state().subtitles.dialog_open, "Close closes the window");
    assert_eq!(h.state().session.prefs.subtitles.spoken, "es", "Close keeps the change");
}

/// A failed `ui.dialog.open` for Subtitle Settings has no side effect: it rejects fields before
/// the window opens, while a request with no fields still opens it.
#[test]
fn a_failed_subtitles_open_does_not_open_the_window() {
    use serde_json::json;
    let mut h = crate::test_harness::harness(deckcraft_engine::Session::with_new(), crate::Services::default());
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(1);
    let ctx = h.ctx.clone();
    let error = crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.open", &json!({"id": "subtitles", "fields": {"spoken": "es"}}))
        .expect("ui.dialog.open is a dialog method")
        .expect_err("subtitles takes no fields");
    assert!(error.contains("takes no fields"), "{error}");
    h.run_steps(2);
    assert!(!h.state().subtitles.dialog_open, "the rejected request must not leave the window open");
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.open", &json!({"id": "subtitles"}))
        .expect("ui.dialog.open is a dialog method")
        .expect("a request with no fields still opens Subtitle Settings");
    h.run_steps(1);
    assert!(h.state().subtitles.dialog_open, "a request with no fields still opens the window");
}

/// A provider started on an earlier folder keeps publishing that folder's status. After the user
/// adopts a different folder, the old status must not revert the folder in use.
#[test]
fn a_provider_status_for_another_folder_does_not_revert_the_chosen_folder() {
    let settings = on(SubtitleSettings::default());
    let old = std::path::PathBuf::from("/models/provider-started-here");
    let verified = ModelStatus { state: ModelState::Ready, dir: Some(old.clone()), problem: None };
    let chosen = temp_dir("chosen-folder");
    let _ = std::fs::remove_dir_all(&chosen);
    std::fs::create_dir_all(&chosen).expect("temp dir");
    let mut subs = Subtitles::default();
    subs.adopt_dir(chosen.clone());
    subs.install(Box::new(FakeTranscriber::scripted(&["hello"]).verified(verified)), &settings);
    subs.sync(&settings, true);
    assert_eq!(subs.model_dir, chosen, "the running provider's old folder must not override the chosen folder");
    assert_ne!(subs.model().dir, Some(old), "the old folder's verification result is ignored");
    let _ = std::fs::remove_dir_all(&chosen);
}

/// A direct `show.subtitles` command runs in the request scope; the later UI startup must keep
/// that grant instead of inheriting desktop authority.
#[test]
fn a_command_grant_is_kept_for_provider_startup() {
    use deckcraft_engine::file_access::AutomationRoots;
    let allowed = temp_dir("startup-grant");
    let _ = std::fs::remove_dir_all(&allowed);
    std::fs::create_dir_all(&allowed).expect("granted folder");
    let outside = temp_dir("outside-grant");
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir_all(&outside).expect("outside folder");
    for name in ["model.safetensors", "config.json", "tokenizer.json"] {
        std::fs::write(outside.join(name), b"not the model").expect("write");
    }
    let roots = AutomationRoots::new(std::slice::from_ref(&allowed), &[]).expect("roots").expect("some");
    let settings = on(SubtitleSettings::default());
    let mut subs = Subtitles::default();
    subs.show_instance = Some(7);
    subs.set_model_dir(outside.clone());
    subs.remember_start_grant_for(Some(roots), Some(7));
    let message = subs.sync(&settings, true).expect("the startup is refused");
    assert!(message.contains("read grant"), "{message}");
    assert!(!subs.is_running(), "a confined command cannot start a provider outside its grant");
}

/// A grant remembered by a preference command before any show does not confine a later show:
/// only a grant bound to the show instance survives startup.
#[test]
fn a_pre_show_preference_grant_does_not_carry_into_a_later_show() {
    use deckcraft_engine::file_access::AutomationRoots;
    let allowed = temp_dir("pre-show-grant");
    let _ = std::fs::remove_dir_all(&allowed);
    std::fs::create_dir_all(&allowed).expect("granted folder");
    let outside = temp_dir("pre-show-outside");
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir_all(&outside).expect("outside folder");
    let roots = AutomationRoots::new(std::slice::from_ref(&allowed), &[]).expect("roots").expect("some");
    let settings = on(SubtitleSettings::default());
    let mut subs = Subtitles::default();
    subs.show_instance = Some(3);
    subs.set_model_dir(outside.clone());
    subs.remember_start_grant_for(Some(roots), None);
    let message = subs.sync(&settings, true).expect("the desktop start runs the host check");
    assert!(!subs.has_restricted_start(), "the pre-show grant is discarded at show startup");
    assert!(!subs.is_running(), "the incomplete folder does not start a provider");
    assert!(!message.contains("read grant"), "{message}");
    let _ = std::fs::remove_dir_all(&allowed);
    let _ = std::fs::remove_dir_all(&outside);
}

/// A confined recheck checks the read grant before the synchronous presence probe, so it cannot
/// publish a provisional diagnosis for a folder it may not read.
#[test]
fn a_confined_recheck_checks_the_grant_before_presence() {
    use deckcraft_engine::file_access::{self, AutomationRoots};
    let allowed = temp_dir("recheck-grant");
    let _ = std::fs::remove_dir_all(&allowed);
    std::fs::create_dir_all(&allowed).expect("granted folder");
    let outside = temp_dir("recheck-outside");
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir_all(&outside).expect("outside folder");
    for name in ["model.safetensors", "config.json", "tokenizer.json"] {
        std::fs::write(outside.join(name), b"not the model").expect("write");
    }
    let roots = AutomationRoots::new(std::slice::from_ref(&allowed), &[]).expect("roots").expect("some");
    let mut subs = Subtitles::default();
    subs.set_model_dir(outside);
    file_access::confine(Some(&roots), || subs.recheck());
    assert!(!subs.is_verifying(), "no worker is started for a folder outside the grant");
    assert!(subs.verify_error.as_deref().is_some_and(|error| error.contains("read grant")), "{:?}", subs.verify_error);
    assert_ne!(subs.presence_state(), ModelState::Ready, "no provisional Ready is published");
}

/// A confined caller must not see the desktop operator's cached verdict or selected folder:
/// the cached diagnosis belongs to the grant that produced it.
#[test]
fn a_confined_caller_does_not_see_another_grants_cached_verdict() {
    use deckcraft_engine::file_access::{self, AutomationRoots};
    let allowed = temp_dir("scope-mask");
    let _ = std::fs::remove_dir_all(&allowed);
    std::fs::create_dir_all(&allowed).expect("granted folder");
    let roots = AutomationRoots::new(std::slice::from_ref(&allowed), &[]).expect("roots").expect("some");
    let operator = std::path::PathBuf::from("/models/operator-verified");
    let mut subs = Subtitles::default();
    subs.set_cached_model(ModelStatus { state: ModelState::Ready, dir: Some(operator.clone()), problem: None });
    assert_eq!(subs.model().state, ModelState::Ready, "the operator sees the cached verdict");
    file_access::confine(Some(&roots), || {
        subs.ensure_checked();
        assert_ne!(subs.presence_state(), ModelState::Ready, "a confined caller cannot reuse another grant's verdict");
        assert_ne!(subs.model_dir, operator, "the selected folder is not disclosed to the confined caller");
    });
}

/// A timed show that ends while the window is hidden must stop capture without waiting for a
/// visible paint pass (the hidden logic path has no show UI finish).
#[test]
fn a_hidden_show_that_ends_stops_the_capture() {
    use crate::test_harness::harness;
    let mut session = deckcraft_engine::Session::with_new();
    session.prefs.subtitles.on = true;
    session.execute("transition.timing", &serde_json::json!({"index": 0, "after": 50})).unwrap();
    let mut h = harness(session, crate::Services::default());
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    let settings = h.state().session.prefs.subtitles.clone();
    h.state_mut().subtitles.install(Box::new(FakeTranscriber::scripted(&["hello"])), &settings);
    h.state_mut().start_show(0, false);
    h.run_steps(1);
    assert!(h.state().subtitles.is_running(), "the visible pass starts the installed provider");
    assert_eq!(h.state().subtitles.caption.as_deref(), Some("hello"));
    std::thread::sleep(std::time::Duration::from_millis(100));
    let ctx = h.ctx.clone();
    let mut raw = egui::RawInput::default();
    raw.viewports.insert(
        egui::ViewportId::ROOT,
        egui::ViewportInfo { minimized: Some(true), occluded: Some(false), native_pixels_per_point: Some(1.0), ..Default::default() },
    );
    let app = h.state_mut();
    app.raw_input_hook(&ctx, &mut raw);
    let _ = ctx.run_logic(&raw, |ctx| app.logic(ctx));
    assert!(app.show.as_ref().is_some_and(|show| show.ended), "the timed slide reached the end screen hidden");
    assert!(!app.subtitles.is_running(), "the hidden show end stops the provider");
    assert!(app.subtitles.caption.is_none(), "no caption outlives the show");
    assert_eq!(app.session.subtitle_status.state, ProviderState::Stopped);
}

/// Turning captions off through desktop control while the window is hidden stops capture on the
/// next logic pass, before any paint reconciles the preference.
#[test]
fn hidden_desktop_control_turns_captions_off() {
    use crate::test_harness::harness;
    let mut session = deckcraft_engine::Session::with_new();
    session.prefs.subtitles.on = true;
    let mut h = harness(session, crate::Services::default());
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    let settings = h.state().session.prefs.subtitles.clone();
    h.state_mut().subtitles.install(Box::new(FakeTranscriber::scripted(&["hello"])), &settings);
    h.state_mut().start_show(0, false);
    h.run_steps(1);
    assert!(h.state().subtitles.is_running());
    h.state_mut().run("show.subtitles", serde_json::json!({"on": false})).unwrap();
    assert!(h.state().subtitles.is_running(), "the command changes the preference; the pass reconciles the provider");
    let ctx = h.ctx.clone();
    let mut raw = egui::RawInput::default();
    raw.viewports.insert(
        egui::ViewportId::ROOT,
        egui::ViewportInfo { minimized: Some(true), occluded: Some(false), native_pixels_per_point: Some(1.0), ..Default::default() },
    );
    let app = h.state_mut();
    app.raw_input_hook(&ctx, &mut raw);
    let _ = ctx.run_logic(&raw, |ctx| app.logic(ctx));
    assert!(app.subtitles.caption.is_none());
    assert!(!app.subtitles.is_running(), "the hidden logic pass stops capture after desktop control turned captions off");
    assert_eq!(app.session.subtitle_status.state, ProviderState::Idle);
}

/// A local dialog or ribbon change (both call `show.subtitles`) clears an earlier agent
/// command's remembered startup grant.
#[test]
fn a_local_provider_setting_change_clears_the_agents_start_grant() {
    use crate::test_harness::harness;
    use deckcraft_engine::file_access::{self, AutomationRoots};
    let allowed = temp_dir("local-grant");
    let _ = std::fs::remove_dir_all(&allowed);
    std::fs::create_dir_all(&allowed).expect("granted folder");
    let roots = AutomationRoots::new(std::slice::from_ref(&allowed), &[]).expect("roots").expect("some");
    let mut session = deckcraft_engine::Session::with_new();
    session.prefs.subtitles.on = false;
    let mut h = harness(session, crate::Services::default());
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    h.state_mut().start_show(0, false);
    h.run_steps(1);
    file_access::confine(Some(&roots), || h.state_mut().run("show.subtitles", serde_json::json!({"on": true})).unwrap());
    assert!(h.state().subtitles.has_restricted_start(), "the agent command's grant is remembered for the running show");
    h.state_mut().run("show.subtitles", serde_json::json!({"on": false})).unwrap();
    assert!(!h.state().subtitles.has_restricted_start(), "local input clears the agent's remembered restriction");
    let _ = std::fs::remove_dir_all(&allowed);
}

/// Subtitle Settings must not report "Model installed" from a presence-only Ready before the
/// background hash check succeeds, including when the check cannot start.
#[test]
fn subtitle_settings_waits_for_model_verification_before_claiming_installed() {
    use crate::test_harness::harness;
    use egui_kittest::kittest::Queryable;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = temp_dir("verifying-label");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    for name in ["model.safetensors", "config.json", "tokenizer.json"] {
        std::fs::write(dir.join(name), b"not the model").expect("write");
    }
    let mut h = harness(deckcraft_engine::Session::with_new(), crate::Services::default());
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    h.state_mut().open_dialog("subtitles", serde_json::json!({}));
    h.run_steps(3);
    h.state_mut().subtitles.verify_off_thread_with(dir.clone(), |_, _, _| Err(std::io::Error::other("cannot spawn")));
    h.run_steps(1);
    assert!(h.query_all_by_label_contains("Model installed").next().is_none(), "a failed check is not installation");
    assert!(h.query_all_by_label_contains("Model not verified").next().is_some(), "the dialog shows the unverified state");
    let release = Arc::new(AtomicBool::new(false));
    let worker_release = release.clone();
    h.state_mut().subtitles.verify_off_thread_with(dir.clone(), move |dir, stop, tx| {
        std::thread::Builder::new().name("test-model-check".into()).spawn(move || {
            while !worker_release.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            if !stop.load(Ordering::Relaxed) {
                let _ = tx.send(ModelStatus { state: ModelState::Ready, dir: Some(dir), problem: None });
            }
        })
    });
    h.run_steps(1);
    assert!(h.query_all_by_label_contains("Model installed").next().is_none(), "a pending check is not installation");
    assert!(h.query_all_by_label_contains("Checking the files").next().is_some(), "the dialog shows the check is running");
    release.store(true, Ordering::Relaxed);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.state().subtitles.is_verifying() && std::time::Instant::now() < deadline {
        h.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!h.state().subtitles.is_verifying(), "the background check finishes");
    assert!(h.query_all_by_label_contains("Model installed").next().is_some(), "a verified model is installed");
    assert!(h.query_all_by_label_contains("Model not verified").next().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Subtitle Settings redacts a stale download error during a confined screenshot, while the
/// operator still sees the real error.
#[test]
fn subtitle_settings_redacts_the_download_error_during_a_confined_screenshot() {
    use egui_kittest::kittest::Queryable;
    let mut h = crate::test_harness::harness(deckcraft_engine::Session::with_new(), crate::Services::default());
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    h.state_mut().open_dialog("subtitles", serde_json::json!({}));
    h.run_steps(2);
    h.state_mut().subtitles.download_error = Some("cannot write /secret/models/whisper-tiny/model.safetensors".into());
    h.run_steps(1);
    assert!(h.query_all_by_label_contains("/secret/models").next().is_some(), "the operator sees the real error");
    h.state_mut().redact_model_path.store(true, std::sync::atomic::Ordering::Relaxed);
    h.run_steps(1);
    assert!(h.query_all_by_label_contains("/secret/models").next().is_none(), "a confined capture must not carry the model folder");
    assert!(h.query_all_by_label_contains("the model download was refused").next().is_some(), "the path-free refusal is shown instead");
}

/// Subtitle Settings hides the model problem text during a confined screenshot while keeping the
/// full diagnosis for the local user.
#[test]
fn subtitle_settings_redacts_the_model_problem_during_a_confined_capture() {
    use egui_kittest::kittest::Queryable;
    let mut h = crate::test_harness::harness(deckcraft_engine::Session::with_new(), crate::Services::default());
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    h.state_mut().subtitles.set_cached_model(ModelStatus {
        state: ModelState::Corrupt,
        dir: Some("/secret/models/whisper-tiny".into()),
        problem: Some("cannot read /secret/models/whisper-tiny/model.safetensors".into()),
    });
    h.state_mut().open_dialog("subtitles", serde_json::json!({}));
    h.run_steps(2);
    assert!(h.query_all_by_label_contains("/secret/models").next().is_some(), "the operator sees the full model problem");
    h.state_mut().redact_model_path.store(true, std::sync::atomic::Ordering::Relaxed);
    h.run_steps(1);
    assert!(h.query_all_by_label_contains("/secret/models").next().is_none(), "a confined capture must not carry the model problem path");
    assert!(h.query_all_by_label_contains("Model corrupt").next().is_some(), "the generic corrupt state stays visible");
}

/// A confined screenshot hides a retained status that may name the model folder, and the full
/// diagnostic returns for the local user after the capture.
#[test]
fn a_confined_capture_hides_retained_status_text() {
    use egui_kittest::kittest::Queryable;
    let mut h = crate::test_harness::harness(deckcraft_engine::Session::with_new(), crate::Services::default());
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    h.state_mut().set_status("Subtitles unavailable: Model not installed (/secret/models/whisper-tiny)");
    h.run_steps(1);
    assert!(h.query_all_by_label_contains("/secret/models").next().is_some(), "the local user sees the status");
    h.state_mut().redact_model_path.store(true, std::sync::atomic::Ordering::Relaxed);
    h.run_steps(1);
    assert!(h.query_all_by_label_contains("/secret/models").next().is_none(), "a confined capture must not carry the status path");
    assert!(!h.query_all_by_label_contains("Subtitles unavailable").next().is_some(), "the status message is hidden while the capture runs");
    assert!(h.state_mut().fresh_status().is_some(), "the stored diagnostic is kept");
    h.state_mut().redact_model_path.store(false, std::sync::atomic::Ordering::Relaxed);
    h.run_steps(1);
    assert!(h.query_all_by_label_contains("/secret/models").next().is_some(), "the full diagnostic returns for the local user");
}

/// A control write to a different field does not prevent Cancel restoring the field the dialog
/// changed and the control client left alone.
#[test]
fn cancel_restores_fields_a_control_write_did_not_touch() {
    use egui_kittest::kittest::Queryable;
    let mut session = deckcraft_engine::Session::with_new();
    session.prefs.subtitles.on = false;
    let mut h = crate::test_harness::harness(session, crate::Services::default());
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    h.state_mut().open_dialog("subtitles", serde_json::json!({}));
    h.run_steps(2);
    h.get_by_label("Always use subtitles in the slide show").click();
    h.run_steps(2);
    assert!(h.state().session.prefs.subtitles.on, "the dialog turned captions on");
    h.state_mut().run("show.subtitles", serde_json::json!({"fontSizePt": 30})).unwrap();
    assert_eq!(h.state().session.prefs.subtitles.font_pt, 30.0, "the control client changed the text size");
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(!h.state().session.prefs.subtitles.on, "Cancel restores the caption switch the dialog changed");
    assert_eq!(h.state().session.prefs.subtitles.font_pt, 30.0, "Cancel keeps the control client's text size");
}

/// An empty control command changes no field, so Cancel still restores what the dialog changed.
#[test]
fn an_empty_control_command_does_not_block_the_dialog_cancel() {
    use egui_kittest::kittest::Queryable;
    let mut session = deckcraft_engine::Session::with_new();
    session.prefs.subtitles.on = false;
    let mut h = crate::test_harness::harness(session, crate::Services::default());
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    h.state_mut().open_dialog("subtitles", serde_json::json!({}));
    h.run_steps(2);
    h.get_by_label("Always use subtitles in the slide show").click();
    h.run_steps(2);
    assert!(h.state().session.prefs.subtitles.on, "the dialog turned captions on");
    h.state_mut().run("show.subtitles", serde_json::json!({})).unwrap();
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(!h.state().session.prefs.subtitles.on, "the empty control command does not block restoration");
}

/// A confined accessibility reply filters model paths and the dialog's path-bearing diagnostics
/// even when the kept tree came from an unconfined desktop frame.
#[test]
fn confined_accessibility_replies_hide_model_paths_and_diagnostics() -> Result<(), Box<dyn std::error::Error>> {
    use craft::automation::control::{ControlChannel, ControlRequest};
    use deckcraft_engine::file_access::AutomationRoots;
    use egui_kittest::kittest::Queryable;
    use std::sync::mpsc;
    let (sender, receiver) = mpsc::channel();
    let mut h = crate::test_harness::harness_with(
        deckcraft_engine::Session::with_new(),
        crate::Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
        |platform| platform.control = Some(ControlChannel::new(receiver)),
    );
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    let chosen = temp_dir("access-chosen");
    let install = temp_dir("access-install");
    std::fs::create_dir_all(&chosen).expect("chosen folder");
    let model_problem = format!("cannot read {}/model.safetensors", chosen.display());
    let download_error = format!("cannot write {}", install.join("whisper-tiny/model.safetensors").display());
    h.state_mut().subtitles.set_cached_model(ModelStatus {
        state: ModelState::Corrupt,
        dir: Some(chosen.clone()),
        problem: Some(model_problem.clone()),
    });
    h.state_mut().subtitles.set_adopted_dir(chosen.clone());
    h.state_mut().subtitles.set_install_dir(install.clone());
    h.state_mut().subtitles.download_error = Some(download_error);
    h.state_mut().open_dialog("subtitles", serde_json::json!({}));
    h.run_steps(2);
    let chosen_text = chosen.display().to_string();
    let install_text = install.display().to_string();
    assert!(h.query_all_by_label_contains(&chosen_text).next().is_some(), "the operator sees the chosen folder and model problem");
    assert!(h.query_all_by_label_contains(&install_text).next().is_some(), "the operator sees the download destination");

    let allowed = temp_dir("access-root");
    std::fs::create_dir_all(&allowed).expect("allowed folder");
    let roots = AutomationRoots::new(std::slice::from_ref(&allowed), &[]).expect("roots").expect("some root");
    h.state_mut().control_roots = Some(roots);

    let (request, reply) = ControlRequest::new("ui.accessTree", serde_json::json!({}));
    sender.send(request).expect("send ui.accessTree");
    h.run_steps(3);
    let tree = reply.try_recv().expect("ui.accessTree reply");
    assert_eq!(tree["ok"], true, "{tree}");
    let text = tree.to_string();
    for path in [&chosen_text, &install_text] {
        assert!(!text.contains(path.as_str()), "the confined access tree does not carry {path}");
    }
    assert!(text.contains("the model download was refused"), "the download diagnostic is filtered");
    assert!(!text.contains("cannot read"), "the model problem is filtered: {text}");
    let _ = std::fs::remove_dir_all(&chosen);
    let _ = std::fs::remove_dir_all(&install);
    let _ = std::fs::remove_dir_all(&allowed);
    Ok(())
}

/// A folder discovered by the dialog's first render after a confined `ui.accessTree` was queued
/// is still redacted when the held reply settles.
#[test]
fn confined_access_tree_hides_a_folder_discovered_after_queueing() -> Result<(), Box<dyn std::error::Error>> {
    use craft::automation::control::{ControlChannel, ControlRequest};
    use deckcraft_engine::file_access::AutomationRoots;
    use std::sync::mpsc;
    let (sender, receiver) = mpsc::channel();
    let mut h = crate::test_harness::harness_with(
        deckcraft_engine::Session::with_new(),
        crate::Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
        |platform| platform.control = Some(ControlChannel::new(receiver)),
    );
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    let allowed = temp_dir("access-discover-root");
    std::fs::create_dir_all(&allowed).expect("allowed folder");
    let roots = AutomationRoots::new(std::slice::from_ref(&allowed), &[]).expect("roots").expect("some root");
    h.state_mut().control_roots = Some(roots);
    let (open, _open_reply) = ControlRequest::new("ui.dialog.open", serde_json::json!({"id": "subtitles"}));
    sender.send(open).expect("send dialog open");
    let (request, reply) = ControlRequest::new("ui.accessTree", serde_json::json!({}));
    sender.send(request).expect("send access tree");
    h.run_steps(4);
    let tree = reply.try_recv().expect("accessTree reply");
    assert_eq!(tree["ok"], true, "{tree}");
    let discovered = h.state().subtitles.model_dir.display().to_string();
    assert!(!discovered.is_empty(), "the rendered dialog discovered the model folder");
    let text = tree.to_string();
    assert!(!text.contains(&discovered), "the confined tree omits the discovered folder {discovered}");
    assert!(text.contains("[redacted]"), "the folder label is redacted: {text}");
    let _ = std::fs::remove_dir_all(&allowed);
    Ok(())
}

/// A control write that returns a field to the dialog's value is still a newer decision: Cancel
/// must not revert it back to the dialog's opening value.
#[test]
fn cancel_leaves_a_control_write_that_returns_to_the_dialog_value() {
    use egui_kittest::kittest::Queryable;
    let mut session = deckcraft_engine::Session::with_new();
    session.prefs.subtitles.on = false;
    let mut h = crate::test_harness::harness(session, crate::Services::default());
    h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    h.run_steps(2);
    h.state_mut().open_dialog("subtitles", serde_json::json!({}));
    h.run_steps(2);
    h.get_by_label("Always use subtitles in the slide show").click();
    h.run_steps(2);
    assert!(h.state().session.prefs.subtitles.on, "the dialog turned captions on");
    h.state_mut().run("show.subtitles", serde_json::json!({"on": false})).unwrap();
    h.state_mut().run("show.subtitles", serde_json::json!({"on": true})).unwrap();
    assert!(h.state().session.prefs.subtitles.on, "the control client turned captions back on");
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(h.state().session.prefs.subtitles.on, "Cancel keeps the newer control decision even though it equals the dialog's value");
}

/// A model directory whose hash-check worker could not start is not available: presence alone
/// is not a completed check, and the dialog must leave Download available.
#[test]
fn a_spawn_failure_leaves_the_model_unavailable() {
    let dir = temp_dir("spawn-failure");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    for name in ["model.safetensors", "config.json", "tokenizer.json"] {
        std::fs::write(dir.join(name), b"not the model").expect("write");
    }
    let mut subs = Subtitles::default();
    subs.verify_off_thread_with(dir.clone(), |_, _, _| Err(std::io::Error::other("cannot spawn the check")));
    assert_eq!(subs.presence_state(), ModelState::Ready, "presence is reported at once");
    assert!(!subs.is_verifying(), "a spawn failure leaves no worker running");
    assert!(subs.verify_error.as_deref().is_some_and(|e| e.contains("background check")), "the dialog names the failure");
    assert!(!subs.available(), "a model whose hash check never started is not available");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A model verified before a file disappeared must not keep reporting Ready: the start path stores
/// the fresh presence diagnosis so availability and Download follow the disk.
#[test]
fn a_vanished_model_file_clears_a_cached_ready_state() {
    let dir = temp_dir("vanished-model");
    let _ = std::fs::remove_dir_all(&dir);
    let settings = on(SubtitleSettings::default());
    let mut subs = Subtitles::default();
    subs.set_cached_model(ModelStatus { state: ModelState::Ready, dir: Some(dir.clone()), problem: None });
    let message = subs.sync(&settings, true).expect("a missing model is reported");
    assert!(message.contains("not installed"), "{message}");
    assert_ne!(subs.presence_state(), ModelState::Ready, "the cached Ready diagnosis is corrected");
    assert!(!subs.available(), "the model is not available after its files disappeared");
}

/// A cancelled download must not make a failed show start retry when the worker still finishes
/// successfully; the install is withdrawn rather than activated.
#[test]
fn a_cancelled_download_does_not_retry_a_failed_start() {
    use std::sync::Arc;
    let settings = on(SubtitleSettings::default());
    let dir = temp_dir("cancelled-download");
    let _ = std::fs::remove_dir_all(&dir);
    let mut subs = Subtitles::default();
    subs.set_model_dir(dir.clone());
    #[cfg(not(target_arch = "wasm32"))]
    {
        assert!(subs.sync(&settings, true).is_some(), "the missing model is reported once");
        let hook: crate::services::ModelDownloadFn = Arc::new(|_, _, _, _| Ok(()));
        subs.begin_download(hook);
        subs.cancel_download();
        let mut reported = None;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while subs.download.is_some() && std::time::Instant::now() < deadline {
            reported = subs.sync(&settings, true);
            if reported.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(subs.download.is_none(), "the cancelled worker finishes");
        // The cancelled result reconciles the installed diagnosis in the background; let it
        // finish so the no-retry assertion covers the completion path, not just the transfer.
        let verify_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while subs.is_verifying() && std::time::Instant::now() < verify_deadline {
            if let Some(message) = subs.sync(&settings, true) {
                reported = Some(message);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!subs.is_verifying(), "the cancelled install's verification finishes");
        assert_eq!(reported, None, "a cancelled download must not activate its result or retry the start");
        assert!(subs.suppression_active(), "the cancelled install suppresses this show until an explicit off→on");
        let off = SubtitleSettings { on: false, ..settings.clone() };
        subs.sync(&off, true);
        let _ = subs.sync(&settings, true);
        assert!(!subs.suppression_active(), "an explicit captions-off→on activation clears the cancellation suppression");
    }
}

/// A cancelled transfer that completes after an off→on toggle must not undo the toggle's
/// cleared suppression.
#[test]
fn a_late_cancelled_download_does_not_undo_an_off_on_reset() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let settings = on(SubtitleSettings::default());
    let dir = temp_dir("late-cancel");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let mut subs = Subtitles::default();
    subs.show_instance = Some(1);
    subs.set_model_dir(dir.clone());
    let release = Arc::new(AtomicBool::new(false));
    let waiting = release.clone();
    let hook: crate::services::ModelDownloadFn = Arc::new(move |_, _, _, _| {
        while !waiting.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        Ok(())
    });
    subs.begin_download(hook);
    subs.cancel_download();
    let off = SubtitleSettings { on: false, ..settings.clone() };
    subs.sync(&off, true);
    subs.sync(&settings, true);
    assert!(!subs.suppression_active(), "off→on clears the cancellation suppression");
    release.store(true, Ordering::Relaxed);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while subs.download.is_some() && std::time::Instant::now() < deadline {
        let _ = subs.sync(&settings, true);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(subs.download.is_none(), "the cancelled worker finishes");
    assert!(!subs.suppression_active(), "a late completion does not undo the off→on reset");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A cancelled transfer that completed after cancellation acknowledges its files without
/// replacing the folder the operator chose by hand.
#[test]
fn a_cancelled_completed_download_keeps_the_chosen_folder() {
    use std::sync::Arc;
    let chosen = temp_dir("cancelled-chosen");
    let _ = std::fs::remove_dir_all(&chosen);
    std::fs::create_dir_all(&chosen).expect("chosen folder");
    let mut subs = Subtitles::default();
    subs.adopt_dir(chosen.clone());
    let settings = on(SubtitleSettings::default());
    let verify_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while subs.is_verifying() && std::time::Instant::now() < verify_deadline {
        let _ = subs.sync(&settings, false);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!subs.is_verifying(), "the chosen-folder verification finishes before the download starts");
    let hook: crate::services::ModelDownloadFn = Arc::new(|_, _, _, _| Ok(()));
    subs.begin_download(hook);
    subs.cancel_download();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while subs.download.is_some() && std::time::Instant::now() < deadline {
        let _ = subs.sync(&settings, false);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(subs.download.is_none(), "the cancelled worker finishes");
    assert_eq!(subs.adopted_dir(), Some(chosen.as_path()), "the operator's chosen folder stays selected");
    assert_eq!(subs.model_dir, chosen, "the cancelled completion does not switch to the install root");
    assert!(!subs.is_verifying(), "no check of the install root replaces the chosen folder");
    let _ = std::fs::remove_dir_all(&chosen);
}

/// An agent clicking Download is held to the folder grant in force when the job started: the
/// worker cannot write the model under the host's root when that root is outside the grant.
#[test]
fn an_agent_folder_grant_confines_the_model_download() {
    use deckcraft_engine::file_access::{self, AutomationRoots};
    use std::sync::Arc;
    let allowed = temp_dir("agent-root");
    let _ = std::fs::remove_dir_all(&allowed);
    std::fs::create_dir_all(&allowed).expect("granted folder");
    let roots = AutomationRoots::new(&[], std::slice::from_ref(&allowed)).expect("roots").expect("some");
    let hook: crate::services::ModelDownloadFn = Arc::new(|_, dir, _, _| file_access::check_write_path(dir));
    let mut subs = Subtitles::default();
    file_access::confine(Some(&roots), || subs.begin_download(hook));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while subs.download.is_some() && std::time::Instant::now() < deadline {
        subs.sync(&on(SubtitleSettings::default()), false);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(subs.download.is_none(), "the download worker finishes");
    assert_eq!(
        subs.download_error.as_deref(),
        Some("the model download was refused"),
        "a confined job gets a path-free refusal, not the host's canonical path"
    );
}
