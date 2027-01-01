//! Screen recording in the editor: the Record tab's Screen Recording button, the target/region
//! picker and the dark control window.
//!
//! The capture device is the host's (`Services::screen_in`); the recording itself lives in the
//! session ([`deckcraft_engine::screen`]), so the control window only drives `show.screenRecord`
//! and reads its state. Errors are the command's one message; nothing here panics.

use egui::{Align2, Color32, RichText, Vec2};

use crate::SlideApp;

/// One capturable display or window.
#[derive(Clone, Debug)]
struct TargetRow {
    id: u64,
    kind: String,
    title: String,
    width: u32,
    height: u32,
}

impl TargetRow {
    fn label(&self) -> String {
        if self.title.trim().is_empty() { format!("{} {}", self.kind, self.id) } else { format!("{} — {}", self.kind, self.title) }
    }
}

/// The picker and control window's own state.
pub struct ScreenUi {
    /// The window is open (picking or controlling a recording).
    pub open: bool,
    targets: Vec<TargetRow>,
    /// The chosen target's index. `None` after a reload whose chosen identity disappeared: the
    /// user must pick the rediscovered target instead of the picker silently substituting one.
    selected: Option<usize>,
    /// The target id the user chose (or the first listing selected), kept across a failed reload
    /// while the list is temporarily empty so the same target is restored when it returns.
    chosen_id: Option<u64>,
    /// A successful listing has happened: the automatic first-target default applies only before
    /// this, never again after a failed Reload cleared the list.
    listed: bool,
    /// Record the whole target rather than `region`.
    full: bool,
    region: [i64; 4],
    fps: u32,
    cursor: bool,
    quality: u8,
    status: String,
    /// The host picks the capture source itself (Linux: `scap` lists no targets and chooses when
    /// the recorder is built), so the picker can start without a listed target.
    implicit: bool,
    /// The recording window is collapsed to a small status bar (the take keeps running).
    compact: bool,
    /// The show's owning document and displayed slide when the picker was opened from the
    /// Record view inside a show; the take is inserted there, not on the editor's selection.
    destination: Option<(u64, u32)>,
    error: Option<String>,
}

impl Default for ScreenUi {
    fn default() -> Self {
        ScreenUi {
            open: false,
            targets: Vec::new(),
            selected: None,
            chosen_id: None,
            listed: false,
            full: true,
            region: [0, 0, 64, 64],
            fps: 30,
            cursor: false,
            quality: 24,
            status: String::new(),
            implicit: false,
            compact: false,
            destination: None,
            error: None,
        }
    }
}

/// The Record tab's button: open the picker on the host's targets.
pub fn pick(app: &mut SlideApp) {
    app.screen.destination = None;
    open_picker(app);
}

/// The Record view's screen action inside a slide show: bind the take to the show's document
/// and displayed slide (falling back to the editor's current slide when either is unknown).
pub fn pick_for_show(app: &mut SlideApp, doc_uid: Option<u64>, slide_id: Option<u32>) {
    app.screen.destination = doc_uid.zip(slide_id);
    open_picker(app);
}

fn open_picker(app: &mut SlideApp) {
    app.screen.open = true;
    app.screen.error = None;
    reload(app, false);
}

/// What the picker selects after a reload: the target whose id was chosen before, or the first
/// target on the picker's first listing. A chosen identity that disappeared is not replaced
/// silently; the user must confirm the rediscovered target.
fn selection_after_reload(chosen: Option<u64>, initial: bool, targets: &[TargetRow]) -> Option<usize> {
    match chosen {
        Some(id) => targets.iter().position(|t| t.id == id),
        None => (initial && !targets.is_empty()).then_some(0),
    }
}

fn reload(app: &mut SlideApp, refresh: bool) {
    // The list is re-read here (the picker opening, Refresh, a granted permission): the target the
    // user chose and the region they typed for it must survive that. Explicit Refresh asks the
    // host to re-list so a display whose identity changed is discovered under its new id.
    let chosen = app.screen.selected.and_then(|i| app.screen.targets.get(i)).map(|t| t.id).or(app.screen.chosen_id);
    let initial = !app.screen.listed;
    let region = app.screen.region;
    match app.run("show.screenRecord", serde_json::json!({"action": "targets", "refresh": refresh})) {
        Ok(v) => {
            app.screen.status = v.get("status").and_then(|s| s.as_str()).unwrap_or("").to_string();
            app.screen.implicit = v.get("implicit").and_then(serde_json::Value::as_bool).unwrap_or(false);
            app.screen.targets = v
                .get("targets")
                .and_then(|t| t.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|t| {
                            Some(TargetRow {
                                id: t.get("id")?.as_u64()?,
                                kind: t.get("kind").and_then(|k| k.as_str()).unwrap_or("target").to_string(),
                                title: t.get("title").and_then(|k| k.as_str()).unwrap_or("").to_string(),
                                width: t.get("width").and_then(|k| k.as_u64()).unwrap_or(0) as u32,
                                height: t.get("height").and_then(|k| k.as_u64()).unwrap_or(0) as u32,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            app.screen.listed = true;
            app.screen.selected = selection_after_reload(chosen, initial, &app.screen.targets);
            if let Some(t) = app.screen.selected.and_then(|i| app.screen.targets.get(i)) {
                app.screen.chosen_id = Some(t.id);
                app.screen.region = region_after_reload(region, chosen == Some(t.id), t);
            }
            app.screen.error = None;
        }
        Err(e) => {
            app.screen.status.clear();
            app.screen.targets.clear();
            app.screen.selected = None;
            app.screen.error = Some(e);
        }
    }
}

/// The region to show for `target` after the list was re-read: a region the user set for the same
/// target is kept (clamped into it, since a display may have been resized since), and a different
/// target starts at its full size.
fn region_after_reload(region: [i64; 4], same_target: bool, t: &TargetRow) -> [i64; 4] {
    let full = [0, 0, i64::from(t.width).max(64), i64::from(t.height).max(64)];
    if !same_target {
        return full;
    }
    // A host that cannot report the target's size leaves the region as the user typed it; the
    // recorder clips it to the frame anyway.
    if t.width == 0 || t.height == 0 {
        return region;
    }
    let (span_x, span_y) = (i64::from(t.width).max(64), i64::from(t.height).max(64));
    let x = region[0].clamp(0, (span_x - 64).max(0));
    let y = region[1].clamp(0, (span_y - 64).max(0));
    [x, y, region[2].clamp(64, (span_x - x).max(64)), region[3].clamp(64, (span_y - y).max(64))]
}

fn start(app: &mut SlideApp) {
    if app.screen.chosen_id.is_some() && app.screen.selected.is_none() {
        app.screen.error = Some(crate::tl!("Select the display again: the previously chosen display could not be rediscovered").to_string());
        return;
    }
    let mut p = serde_json::json!({
        "action": "start",
        "fps": app.screen.fps.max(1),
        "cursor": app.screen.cursor,
        "quality": app.screen.quality.clamp(10, 51),
    });
    if let Some(t) = app.screen.selected.and_then(|i| app.screen.targets.get(i)) {
        p["target"] = serde_json::json!(t.id);
        // Ids are only unique within a kind: a display and a window can share one.
        p["targetKind"] = serde_json::json!(t.kind);
    }
    if !app.screen.full {
        let [x, y, width, height] = app.screen.region;
        p["region"] = serde_json::json!({"x": x, "y": y, "width": width, "height": height});
    }
    if let Some((doc_uid, slide_id)) = app.screen.destination {
        p["docUid"] = serde_json::json!(doc_uid);
        p["slideId"] = serde_json::json!(slide_id);
    }
    match app.run("show.screenRecord", p) {
        Ok(_) => app.screen.error = None,
        Err(e) => app.screen.error = Some(e),
    }
}

fn command(app: &mut SlideApp, action: &str) -> bool {
    let mut params = serde_json::json!({"action": action});
    if action == "stop" {
        params["now"] = serde_json::json!(SlideApp::monotonic_secs());
    }
    match app.run("show.screenRecord", params) {
        Ok(_) => {
            app.screen.error = None;
            true
        }
        Err(e) => {
            app.screen.error = Some(e);
            false
        }
    }
}

/// Whether the picker can start a take: the host is ready and either lists a target or chooses the
/// source itself (`implicit`, as on Linux where `scap` lists none).
fn can_record(status: &str, targets: usize, implicit: bool, selected: bool, remembered: bool) -> bool {
    status == "ready" && if remembered { targets > 0 && selected } else { implicit || (targets > 0 && selected) }
}

fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}", (s / 60).min(9999), s % 60)
}

/// The dark widget visuals of the recording window, so its controls stay legible when the rest
/// of the app uses the Light theme.
fn dark_visuals(ctx: &egui::Context, text: Color32) -> egui::Visuals {
    let mut visuals = ctx.style_of(egui::Theme::Dark).visuals.clone();
    visuals.override_text_color = Some(text);
    visuals
}

/// Draw the picker or the live control. Called once per UI pass, after the dialogs.
#[allow(deprecated)] // `Id::new` is the stable way to give a window one identity across passes.
pub fn window(app: &mut SlideApp, ctx: &egui::Context) {
    let recording = app.session.screen.is_recording();
    if !app.screen.open && !recording {
        return;
    }
    let mut open = app.screen.open || recording;
    let dark = Color32::from_rgb(22, 22, 26);
    let text = Color32::from_rgb(228, 228, 232);
    let accent = Color32::from_rgb(178, 42, 42);
    let mut begin = false;
    let mut pause_now = false;
    let mut resume_now = false;
    let mut stop_now = false;
    let mut cancel_now = false;
    let mut permission = false;
    let mut close = false;
    let mut refresh = false;
    // The status bar is not drawn during a slide show: a message it would carry (the path of a
    // take that could not be inserted, for instance) belongs here too, and it has to expire like
    // the status bar's does. `fresh_status` needs `&mut app`, so read it before the closure holds
    // the borrow.
    let status = app.fresh_status().map(str::to_owned);
    egui::Window::new(crate::tl!("Screen Recording"))
        .id(egui::Id::new("deckcraft-screen-recording"))
        .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-28.0, -28.0))
        .collapsible(false)
        .resizable(false)
        .title_bar(false)
        .open(&mut open)
        .frame(
            egui::Frame::window(ctx.style_of(egui::Theme::Dark).as_ref())
                .fill(dark)
                .inner_margin(egui::Margin::same(16))
                .corner_radius(egui::CornerRadius::same(10)),
        )
        .show(ctx, |ui| {
            if !app.screen.compact {
                ui.set_min_width(300.0);
            }
            ui.style_mut().visuals = dark_visuals(ctx, text);
            ui.horizontal(|ui| {
                let dot = if recording { accent } else { Color32::from_gray(120) };
                ui.label(RichText::new("●").color(dot).size(16.0));
                ui.label(RichText::new(crate::tl!("Screen Recording")).strong().size(15.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !recording {
                        let close_button = ui.small_button("✕");
                        if close_button.clicked() {
                            close = true;
                        }
                        close_button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, crate::tl!("Close")));
                        close_button.on_hover_text(crate::tl!("Close the screen recording window"));
                    }
                });
            });
            ui.add_space(6.0);
            if recording {
                if app.screen.compact {
                    // A small status bar: the take keeps running, the window stops taking space.
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("●").color(accent).size(16.0));
                        ui.label(RichText::new(clock(app.session.screen.elapsed_ms())).monospace().size(18.0));
                        if ui.add(egui::Button::new(RichText::new(crate::tl!("Stop")).color(Color32::WHITE)).fill(accent)).clicked() {
                            stop_now = true;
                        }
                        let expand = ui.small_button("▸");
                        expand.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, crate::tl!("Show the recording controls")));
                        if expand.on_hover_text(crate::tl!("Show the recording controls")).clicked() {
                            app.screen.compact = false;
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(clock(app.session.screen.elapsed_ms())).monospace().size(26.0));
                        ui.add_space(8.0);
                        if app.session.screen.is_paused() {
                            if ui.button(crate::tl!("Resume")).clicked() {
                                resume_now = true;
                            }
                        } else if ui.button(crate::tl!("Pause")).clicked() {
                            pause_now = true;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let collapse = ui.small_button("▾");
                            collapse.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, crate::tl!("Collapse to a status bar")));
                            if collapse.on_hover_text(crate::tl!("Collapse to a status bar")).clicked() {
                                app.screen.compact = true;
                            }
                        });
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new(crate::tl!("Stop and insert")).color(Color32::WHITE)).fill(accent)).clicked() {
                            stop_now = true;
                        }
                        if ui.button(crate::tl!("Cancel")).clicked() {
                            cancel_now = true;
                        }
                    });
                    ui.add_space(4.0);
                    let frames = app.session.screen.frames().to_string();
                    ui.label(RichText::new(crate::i18n::fmt(crate::tl!("{n} frames"), &[("n", &frames)])).size(11.0).color(Color32::from_gray(170)));
                }
            } else {
                if app.screen.status == "permissionDenied" {
                    ui.label(RichText::new(crate::tl!("DeckCraft needs permission to record the screen.")).size(12.0));
                    if ui.button(crate::tl!("Grant permission…")).clicked() {
                        permission = true;
                    }
                    ui.add_space(6.0);
                }
                ui.horizontal(|ui| {
                    ui.label(crate::tl!("Record"));
                    if app.screen.targets.is_empty() {
                        // A host that picks its own source has nothing to list but can record: ask
                        // for the choice rather than reporting that there is no screen.
                        let note = if app.screen.implicit { crate::tl!("select a screen when recording") } else { crate::tl!("no screen found") };
                        ui.label(RichText::new(note).color(Color32::from_gray(170)));
                    } else {
                        let current = app
                            .screen
                            .selected
                            .and_then(|i| app.screen.targets.get(i))
                            .map(TargetRow::label)
                            .unwrap_or_else(|| crate::tl!("Select a display").into());
                        egui::ComboBox::from_id_salt("screen-target").selected_text(current).show_ui(ui, |ui| {
                            for (i, t) in app.screen.targets.iter().enumerate() {
                                if ui.selectable_label(app.screen.selected == Some(i), t.label()).clicked() {
                                    app.screen.selected = Some(i);
                                    app.screen.chosen_id = Some(t.id);
                                    app.screen.region = [0, 0, i64::from(t.width).max(64), i64::from(t.height).max(64)];
                                }
                            }
                        });
                    }
                    // The list is read when the picker opens and after Grant permission; a display
                    // plugged in (or a window opened) since then needs a way to appear.
                    if ui.small_button(crate::tl!("Refresh")).on_hover_text(crate::tl!("List displays and windows again")).clicked() {
                        refresh = true;
                    }
                });
                ui.checkbox(&mut app.screen.full, crate::tl!("Full screen"));
                ui.add_enabled_ui(!app.screen.full, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(crate::tl!("Region"));
                        // The region must stay inside the picked target: an origin past its edge
                        // makes the recorder reject every frame.
                        let size = app.screen.selected.and_then(|i| app.screen.targets.get(i)).map(|t| (t.width, t.height)).unwrap_or((0, 0));
                        for (label, i) in [(crate::tl!("X"), 0usize), (crate::tl!("Y"), 1), (crate::tl!("Width"), 2), (crate::tl!("Height"), 3)] {
                            let label_resp = ui.label(label);
                            let mut v = app.screen.region[i];
                            // `x` and `w` are measured across the target's width, `y` and `h`
                            // down its height; the size fields start at the 64 px minimum. A host
                            // that cannot report a target's size (0) leaves the region free — the
                            // recorder clips it to the frame anyway.
                            let along_width = matches!(i, 0 | 2);
                            let known = if along_width { size.0 } else { size.1 };
                            let (lo, hi) = if known == 0 {
                                if i < 2 { (0, 100_000) } else { (64, 100_000) }
                            } else {
                                let span = i64::from(known).max(64);
                                if i < 2 { (0, (span - 64).max(0)) } else { (64, span) }
                            };
                            if ui.add(egui::DragValue::new(&mut v).range(lo..=hi).speed(1.0)).labelled_by(label_resp.id).changed() {
                                app.screen.region[i] = v.clamp(lo, hi);
                                // The origin and the size are clamped together: x + w (or y + h)
                                // may not run past the target, or the recorder clips the region
                                // below 64 px and Start fails.
                                if known != 0 {
                                    let span = i64::from(known).max(64);
                                    let (origin, size) = if along_width { (0, 2) } else { (1, 3) };
                                    app.screen.region[origin] = app.screen.region[origin].clamp(0, (span - 64).max(0));
                                    let room = span - app.screen.region[origin];
                                    app.screen.region[size] = app.screen.region[size].clamp(64, room.max(64));
                                }
                            }
                        }
                    });
                });
                ui.horizontal(|ui| {
                    let label = ui.label(crate::tl!("Frame rate"));
                    ui.add(egui::Slider::new(&mut app.screen.fps, 10..=60).suffix(crate::tl!(" fps"))).labelled_by(label.id);
                });
                ui.horizontal(|ui| {
                    // The capture backend does not draw the pointer yet: a toggle that changes
                    // nothing would promise a pointer the recording never has.
                    ui.add_enabled_ui(false, |ui| {
                        let mut pointer = app.screen.cursor;
                        ui.checkbox(&mut pointer, crate::tl!("Pointer"))
                            .on_disabled_hover_text(crate::tl!("The screen capture backend does not draw the pointer yet"));
                    });
                    ui.add_space(10.0);
                    let qlabel = ui.label(crate::tl!("Quality"));
                    let quality = ui.add(egui::Slider::new(&mut app.screen.quality, 10..=51)).labelled_by(qlabel.id);
                    quality.on_hover_text(crate::tl!("Quality: 10 is the sharpest and largest file, 51 the smallest; lower values are better"));
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(crate::tl!(
                        "The OS capture returns the full desktop image; DeckCraft crops the selected display and region locally."
                    ))
                    .size(11.0)
                    .color(Color32::from_gray(160)),
                );
                ui.add_space(8.0);
                let ready = can_record(
                    &app.screen.status,
                    app.screen.targets.len(),
                    app.screen.implicit,
                    app.screen.selected.is_some(),
                    app.screen.chosen_id.is_some(),
                );
                if ui.add_enabled(ready, egui::Button::new(RichText::new(crate::tl!("Record")).color(Color32::WHITE)).fill(accent)).clicked() {
                    begin = true;
                }
                if !ready && !app.screen.status.is_empty() && app.screen.status != "ready" {
                    let why = if app.screen.status == "permissionDenied" {
                        crate::tl!("permission is needed")
                    } else {
                        crate::tl!("screen capture is unavailable here")
                    };
                    ui.label(RichText::new(why).size(11.0).color(Color32::from_gray(170)));
                }
            }
            if let Some(e) = &app.screen.error {
                ui.add_space(6.0);
                ui.label(RichText::new(e).size(11.0).color(Color32::from_rgb(255, 140, 140)));
            }
            // The status bar is not drawn during a slide show: a message it would carry (the path
            // of a take that could not be inserted, for instance) belongs here too.
            if let Some(status) = status.as_deref()
                && !status.is_empty()
            {
                ui.add_space(6.0);
                ui.label(RichText::new(status).size(11.0).color(Color32::from_rgb(240, 200, 120)));
            }
        });
    if close {
        open = false;
    }
    if refresh {
        reload(app, true);
    }
    if permission {
        command(app, "permission");
        reload(app, false);
    }
    if begin {
        start(app);
    }
    if pause_now {
        command(app, "pause");
    }
    if resume_now {
        command(app, "resume");
    }
    if stop_now {
        let ok = command(app, "stop");
        if ok {
            // The encoder writes the file on its thread; the take is inserted on the tick that
            // receives it (its message says so).
            open = false;
            app.notify("Finishing the screen recording…");
        }
    }
    if cancel_now {
        command(app, "cancel");
        open = false;
    }
    app.screen.open = open || app.session.screen.is_recording();
    if app.session.screen.is_recording() {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::{TargetRow, can_record, region_after_reload, selection_after_reload};

    fn target(id: u64, width: u32, height: u32) -> TargetRow {
        TargetRow { id, kind: "display".into(), title: format!("Display {id}"), width, height }
    }

    /// The recording window draws its widgets in the dark theme even when the app is light; a
    /// text-only override would leave light widget backgrounds under the near-white labels.
    #[test]
    fn the_recording_window_uses_dark_widget_visuals() {
        let ctx = egui::Context::default();
        let text = egui::Color32::from_rgb(228, 228, 232);
        let v = super::dark_visuals(&ctx, text);
        assert!(v.dark_mode, "the controls draw with dark widget visuals");
        assert_ne!(v.widgets.noninteractive.bg_fill, egui::Visuals::light().widgets.noninteractive.bg_fill);
        assert_eq!(v.override_text_color, Some(text));
    }

    /// Refresh and Grant permission re-read the list: a region typed for the target that is still
    /// selected stays, and a target that replaced it starts at its full size.
    #[test]
    fn a_refresh_keeps_the_region_of_the_target_that_is_still_selected() {
        let t = target(1, 1920, 1080);
        let custom = [100, 80, 640, 480];
        assert_eq!(region_after_reload(custom, true, &t), custom, "the typed region survives a refresh");
        // The display shrank: the region is clamped into it instead of being thrown away.
        let small = target(1, 800, 600);
        assert_eq!(region_after_reload(custom, true, &small), [100, 80, 640, 480]);
        let shrunk = target(1, 400, 300);
        assert_eq!(region_after_reload(custom, true, &shrunk), [100, 80, 300, 220], "it is clamped into the smaller display");
        // A different target (the selection moved, or the chosen one is gone) starts at full size.
        let other = target(2, 1280, 720);
        assert_eq!(region_after_reload(custom, false, &other), [0, 0, 1280, 720]);
        // A host that reports no size leaves the region alone.
        let unknown = target(1, 0, 0);
        assert_eq!(region_after_reload(custom, true, &unknown), custom);
    }

    /// A control-channel click is automation, not the window: the pass that carries its queued
    /// events runs with `ui_caller` false, so the picker's own Record path must be refused — a
    /// click cannot start screen capture — while the window's caller reaches the capture path and
    /// fails only on the device.
    #[test]
    fn a_control_click_cannot_start_a_screen_recording_from_the_picker() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &serde_json::json!({})).expect("slide");
        let mut h = crate::test_harness::harness(session, crate::Services::default());
        // What `SlideApp::ui` sets while the control channel's synthetic batch is the live input.
        h.state_mut().session.set_ui_caller(false);
        super::start(h.state_mut());
        let why = h.state().screen.error.clone().unwrap_or_default();
        assert!(why.contains("only available from the DeckCraft window"), "the control click is refused as automation: {why:?}");
        assert!(!h.state().session.screen.is_recording(), "a control click does not record the screen");
        // The window's own click is the window: the gate is not the capture path's only answer.
        h.state_mut().screen.error = None;
        h.state_mut().session.set_ui_caller(true);
        super::start(h.state_mut());
        let mine = h.state().screen.error.clone().unwrap_or_default();
        assert!(!mine.contains("only available from the DeckCraft window"), "the window's own click passes the gate: {mine:?}");
    }

    /// A host that picks its own source lists no targets and still records: the picker must not
    /// disable Record for a missing list (Linux, where `scap` chooses when the recorder is built).
    #[test]
    fn the_picker_starts_without_a_listed_target_when_the_host_picks() {
        assert!(can_record("ready", 0, true, false, false), "a self-picking host needs no target");
        assert!(!can_record("ready", 0, false, false, false), "a host with neither a target nor a choice cannot record");
        assert!(can_record("ready", 1, false, true, false), "a listed target is enough once selected");
        assert!(!can_record("ready", 1, false, false, false), "a listed target with no confirmed selection cannot record");
        assert!(!can_record("ready", 0, true, false, true), "a remembered unresolved target blocks implicit capture");
        assert!(can_record("ready", 1, false, true, true), "a remembered target that returned can record");
        assert!(!can_record("unavailable", 1, true, true, false), "an unsupported host stays unavailable");
        assert!(!can_record("permissionDenied", 0, true, false, false), "so does one without permission");
    }

    /// A failed Refresh clears the visible list but keeps the chosen target id and the fact that
    /// the first listing already happened: the next successful Refresh restores the chosen target
    /// when it returns and otherwise requires a new selection instead of defaulting to the first.
    #[test]
    fn a_failed_refresh_keeps_the_chosen_id_and_does_not_default_again() {
        use deckcraft_screen::{CaptureOptions, CaptureStatus, CaptureTarget, ScreenError, ScreenFrame, ScreenIn, TargetKind};
        use std::sync::{Arc, Mutex};
        struct Host {
            outcome: Arc<Mutex<Result<Vec<CaptureTarget>, ScreenError>>>,
        }
        impl ScreenIn for Host {
            fn status(&mut self) -> CaptureStatus {
                CaptureStatus::Ready
            }
            fn targets(&mut self) -> Result<Vec<CaptureTarget>, ScreenError> {
                self.outcome.lock().unwrap().clone()
            }
            fn start(&mut self, _o: &CaptureOptions) -> Result<(), ScreenError> {
                Ok(())
            }
            fn frame(&mut self) -> Result<Option<ScreenFrame>, ScreenError> {
                Ok(None)
            }
            fn stop(&mut self) {}
        }
        let target = |id: u64| CaptureTarget { id, kind: TargetKind::Display, title: format!("Display {id}"), width: 1920, height: 1080 };
        let outcome = Arc::new(Mutex::new(Ok(vec![target(2), target(1)])));
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.set_screen_host(Some(Box::new(Host { outcome: outcome.clone() })));
        super::reload(&mut app, true);
        assert_eq!(app.screen.selected, Some(0), "the first listing defaults to the first target");
        assert_eq!(app.screen.chosen_id, Some(2));
        // The user selects A (id 1), then an explicit Refresh fails and clears the list.
        app.screen.selected = Some(1);
        app.screen.chosen_id = Some(1);
        *outcome.lock().unwrap() = Err(ScreenError::Unavailable);
        super::reload(&mut app, true);
        assert!(app.screen.targets.is_empty() && app.screen.selected.is_none());
        assert_eq!(app.screen.chosen_id, Some(1), "a failed refresh keeps the chosen id");
        // A returns: the chosen target is restored, not replaced by the automatic default.
        *outcome.lock().unwrap() = Ok(vec![target(2), target(1)]);
        super::reload(&mut app, true);
        assert_eq!(app.screen.selected, Some(1), "the chosen id is restored when it returns");
        // A is gone: the picker must not silently default to the first target.
        *outcome.lock().unwrap() = Ok(vec![target(2)]);
        super::reload(&mut app, true);
        assert_eq!(app.screen.selected, None, "a gone chosen identity requires a new selection");
        assert_eq!(app.screen.chosen_id, Some(1), "the chosen id is remembered until the user picks another");
        assert!(
            !super::can_record(
                &app.screen.status,
                app.screen.targets.len(),
                app.screen.implicit,
                app.screen.selected.is_some(),
                app.screen.chosen_id.is_some()
            ),
            "a remembered unresolved target keeps Record disabled"
        );
        super::start(&mut app);
        assert!(app.screen.error.as_deref().is_some_and(|e| e.contains("Select the display again")), "{:?}", app.screen.error);
        assert!(!app.session.screen.is_recording(), "no take starts without the remembered display");
    }

    /// Refresh keeps a target that is still listed; when the chosen display's identity changed and
    /// its old id is gone, the picker does not substitute another target — the user must pick it.
    #[test]
    fn a_refresh_requires_a_new_selection_when_the_chosen_identity_is_gone() {
        let old = vec![target(1, 160, 120), target(2, 1920, 1080)];
        let rediscovered = vec![target(2, 1920, 1080), target(3, 2560, 1440)];
        assert_eq!(selection_after_reload(Some(2), false, &rediscovered), Some(0), "a still-listed target keeps its selection");
        assert_eq!(selection_after_reload(Some(1), false, &rediscovered), None, "a gone identity needs a new selection");
        assert_eq!(selection_after_reload(None, true, &old), Some(0), "the first listing picks the first target");
        assert_eq!(selection_after_reload(None, false, &old), None, "a lost choice stays unselected across another refresh");
    }
}
