//! A browsed show's window in the slide's shape where the system can't hold it during a resize (#2215).
//!
//! "Browsed by an individual (window)" shows the slide in the presentation's own window. On macOS the
//! desktop app has the system keep the window in the slide's shape at every step of a resize, as a
//! video player does (see [`super::WindowLock`] and [`SlideApp::native_window_lock`]). Where nothing
//! can (Windows, Wayland), the window takes the slide's shape when the show starts and again once a
//! resize ends, never larger than the monitor it is on, and gets the editor's size back when the
//! show ends.

use super::SlideApp;
use egui::Vec2;

/// The smallest slide a browsed show's window shrinks to, in points (its longer side).
const SMALLEST_SIDE: f32 = 320.0;
/// How long the window's size stays put before a resize counts as ended, in seconds.
const SETTLE: f64 = 0.3;
/// Sizes this close count as the same, in points.
const SLACK: f32 = 1.5;

/// The editor's window, put back when the show ends, and where the window is in its fit.
pub(crate) struct WindowFit {
    editor_inner: Vec2,
    maximized: bool,
    /// The slide's width over its height, once the window took it.
    aspect: Option<f64>,
    /// The size the window was given last.
    shaped: Vec2,
    /// The size seen last, and when it changed.
    seen: Vec2,
    changed_at: f64,
}

/// The window's inner size in points. On Wayland a window has no position, so egui leaves
/// `inner_rect` empty; the viewport's own rectangle has the same size and is always there.
fn window_size(ctx: &egui::Context) -> Vec2 {
    ctx.input(|i| i.viewport().inner_rect.map(|r| r.size())).unwrap_or_else(|| ctx.viewport_rect().size())
}

/// The smallest window for a slide of `aspect`.
fn min_size(aspect: f64) -> Vec2 {
    let aspect = aspect as f32;
    if aspect >= 1.0 { Vec2::new(SMALLEST_SIDE, SMALLEST_SIDE / aspect) } else { Vec2::new(SMALLEST_SIDE * aspect, SMALLEST_SIDE) }
}

/// `inner` in the slide's shape: the side the user changed more stays, the other follows it.
pub(crate) fn shaped(inner: Vec2, before: Vec2, aspect: f64) -> Vec2 {
    let aspect = aspect as f32;
    let by_width = Vec2::new(inner.x, inner.x / aspect);
    let by_height = Vec2::new(inner.y * aspect, inner.y);
    let keep_height = (inner.y - before.y).abs() > (inner.x - before.x).abs();
    let size = if keep_height { by_height } else { by_width };
    size.max(min_size(f64::from(aspect))).round()
}

/// `size` scaled down, keeping its shape, so it fits in `room` (the monitor), but not below the
/// smallest slide unless the monitor is smaller still: the monitor wins. Unknown room leaves it as
/// it is.
pub(crate) fn within(size: Vec2, room: Option<Vec2>, aspect: f64) -> Vec2 {
    let Some(room) = room.filter(|r| r.x > 0.0 && r.y > 0.0) else { return size };
    let fit = |size: Vec2| size * (room.x / size.x).min(room.y / size.y).min(1.0);
    fit(size).max(fit(min_size(aspect))).round()
}

/// The window's size when the show starts or the slide's shape changes: the largest slide shape
/// inside the window's size, not below the smallest slide, and inside the monitor.
pub(crate) fn first_fit(inner: Vec2, room: Option<Vec2>, aspect: f64) -> Vec2 {
    let a = aspect as f32;
    let size = Vec2::new(inner.x, inner.x / a).min(Vec2::new(inner.y * a, inner.y)).max(min_size(aspect)).round();
    within(size, room, aspect)
}

/// Run once per window pass, before the window's shell: fit a browsed show's window, or put the
/// editor's window back once its show is over.
pub(crate) fn pass(app: &mut SlideApp, ctx: &egui::Context) {
    let aspect = app.show.as_ref().zip(app.session.active()).and_then(|(show, doc)| {
        let size = doc.doc.slide_size;
        (super::show_fits_window(show.reading, &doc.doc.show.show_type) && size.width > 0.0 && size.height > 0.0).then(|| size.width / size.height)
    });
    let Some(aspect) = aspect.filter(|_| !app.native_window_lock && !cfg!(target_arch = "wasm32")) else {
        restore(app, ctx);
        return;
    };
    let (maximized, whole, room) = ctx.input(|i| {
        let v = i.viewport();
        (v.maximized == Some(true), v.fullscreen == Some(true), v.monitor_size)
    });
    if whole {
        // A full-screen window is the system's to size. Its size is not the editor's either, so
        // the fit starts (and takes the editor's size) only once the window leaves full screen.
        return;
    }
    let inner = window_size(ctx);
    let now = ctx.input(|i| i.time);
    let fit = app.show_window.get_or_insert_with(|| {
        if maximized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        }
        WindowFit { editor_inner: inner, maximized, aspect: None, shaped: inner, seen: inner, changed_at: now }
    });
    if fit.aspect != Some(aspect) {
        // The show starts, or another browsed show with another slide shape replaced it: the window
        // takes the shape inside the size it has.
        let size = first_fit(inner, room, aspect);
        fit.aspect = Some(aspect);
        resize(ctx, fit, size, now, aspect);
        return;
    }
    if (inner - fit.seen).abs().max_elem() > SLACK {
        fit.seen = inner;
        fit.changed_at = now;
    }
    let held = app.mouse_held.as_mut().is_some_and(|held| held());
    let Some(fit) = app.show_window.as_mut() else { return };
    if (inner - fit.shaped).abs().max_elem() <= SLACK {
        return;
    }
    let waited = now - fit.changed_at;
    if held || waited < SETTLE {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64((SETTLE - waited).clamp(0.05, SETTLE)));
        return;
    }
    let size = within(shaped(inner, fit.shaped, aspect), room, aspect);
    resize(ctx, fit, size, now, aspect);
}

fn resize(ctx: &egui::Context, fit: &mut WindowFit, size: Vec2, now: f64, aspect: f64) {
    ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min_size(aspect)));
    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    fit.shaped = size;
    fit.seen = size;
    fit.changed_at = now;
}

/// Put the editor's window back as it was: its minimum size, its size and whether it was maximized.
fn restore(app: &mut SlideApp, ctx: &egui::Context) {
    let Some(fit) = app.show_window.take() else { return };
    ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(crate::EDITOR_MIN_INNER_SIZE));
    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(fit.editor_inner));
    if fit.maximized {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_width_drag_keeps_the_width_and_a_height_drag_the_height() {
        let before = Vec2::new(960.0, 540.0);
        assert_eq!(shaped(Vec2::new(1280.0, 560.0), before, 16.0 / 9.0), Vec2::new(1280.0, 720.0));
        assert_eq!(shaped(Vec2::new(980.0, 720.0), before, 16.0 / 9.0), Vec2::new(1280.0, 720.0));
    }

    #[test]
    fn the_window_never_shrinks_below_the_smallest_slide() {
        let s = shaped(Vec2::new(100.0, 60.0), Vec2::new(960.0, 540.0), 16.0 / 9.0);
        assert_eq!(s, Vec2::new(320.0, 180.0));
        let portrait = shaped(Vec2::new(90.0, 160.0), Vec2::new(540.0, 960.0), 9.0 / 16.0);
        assert_eq!(portrait, Vec2::new(180.0, 320.0));
    }

    #[test]
    fn a_snapped_window_stays_inside_its_monitor() {
        // A width drag on a tall slide asks for a window taller than the monitor.
        let asked = shaped(Vec2::new(900.0, 700.0), Vec2::new(540.0, 700.0), 9.0 / 16.0);
        let room = Vec2::new(1440.0, 900.0);
        assert!(asked.y > room.y);
        let fitted = within(asked, Some(room), 9.0 / 16.0);
        assert!(fitted.x <= room.x && fitted.y <= room.y);
        assert!((fitted.x / fitted.y - asked.x / asked.y).abs() < 0.01, "keeps the slide's shape");
        assert_eq!(within(asked, None, 9.0 / 16.0), asked);
        // On a monitor smaller than the smallest slide, the monitor wins.
        let tiny = within(Vec2::new(320.0, 180.0), Some(Vec2::new(200.0, 150.0)), 16.0 / 9.0);
        assert!(tiny.x <= 200.0 && tiny.y <= 150.0, "{tiny:?}");
    }

    #[test]
    fn the_first_fit_stays_inside_its_monitor() {
        let room = Some(Vec2::new(1440.0, 900.0));
        // An editor larger than the monitor.
        let oversized = first_fit(Vec2::new(2000.0, 1200.0), room, 16.0 / 9.0);
        assert!(oversized.x <= 1440.0 && oversized.y <= 900.0, "{oversized:?}");
        assert!((oversized.x / oversized.y - 16.0 / 9.0).abs() < 0.01, "keeps the slide's shape");
        // A window already in the slide's shape and inside the monitor keeps its size.
        assert_eq!(first_fit(Vec2::new(1280.0, 720.0), room, 16.0 / 9.0), Vec2::new(1280.0, 720.0));
        // A tall slide in an editor on a short monitor.
        let tall = first_fit(Vec2::new(800.0, 600.0), Some(Vec2::new(800.0, 500.0)), 0.25);
        assert!(tall.y <= 500.0 && (tall.x / tall.y - 0.25).abs() < 0.01, "{tall:?}");
    }

    /// A browsed show in a harness whose window does what the show asks only when the test says so.
    fn browsed_show(size: Vec2) -> egui_kittest::Harness<'static, SlideApp> {
        browsed_show_from(size, false)
    }

    fn set_fullscreen(h: &mut egui_kittest::Harness<'static, SlideApp>, on: bool) {
        h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().fullscreen = Some(on);
    }

    fn browsed_show_from(size: Vec2, fullscreen: bool) -> egui_kittest::Harness<'static, SlideApp> {
        let mut session = deckcraft_engine::Session::with_new();
        std::sync::Arc::make_mut(&mut session.active_mut().unwrap().doc).show.show_type = "browsed".into();
        let builder = egui_kittest::Harness::builder().with_size(size).with_step_dt(0.1);
        let mut h = crate::test_harness::harness_with(session, crate::Services::default(), builder, |_| {});
        h.run_steps(2);
        set_fullscreen(&mut h, fullscreen);
        h.state_mut().ui.presenter_view = false;
        h.state_mut().start_show(0, false);
        h.run_steps(2);
        h
    }

    fn shaped_size(h: &egui_kittest::Harness<'static, SlideApp>) -> Vec2 {
        h.state().show_window.as_ref().expect("the window is fitted").shaped
    }

    #[test]
    fn a_second_resize_before_the_first_snap_lands_is_measured_from_that_snap() {
        let mut h = browsed_show(Vec2::new(1000.0, 700.0));
        assert_eq!(shaped_size(&h), Vec2::new(1000.0, 563.0), "the show starts in the slide's shape");
        h.set_size(Vec2::new(1000.0, 563.0));
        h.run_steps(5);
        // A width drag snaps to 1200x675 once it settles; the window has not applied that yet.
        h.set_size(Vec2::new(1200.0, 563.0));
        h.run_steps(5);
        assert_eq!(shaped_size(&h), Vec2::new(1200.0, 675.0));
        // Another width drag from there: against the asked 1200x675 it changed the width only, so
        // the width stays. Measured from the last size seen (1200x563) it would keep the height.
        h.set_size(Vec2::new(1300.0, 675.0));
        h.run_steps(5);
        assert_eq!(shaped_size(&h), Vec2::new(1300.0, 731.0));
    }

    #[test]
    fn a_new_slide_shape_refits_and_reading_view_gives_the_editor_back() {
        let mut h = browsed_show(Vec2::new(1000.0, 700.0));
        h.set_size(Vec2::new(1000.0, 563.0));
        h.run_steps(5);
        h.state_mut().session.execute("design.slideSize", &serde_json::json!({"preset": "standard", "scale": "none"})).unwrap();
        h.run_steps(2);
        let fit = h.state().show_window.as_ref().expect("still fitted");
        assert!(fit.aspect.is_some_and(|a| (a - 4.0 / 3.0).abs() < 0.01), "refits to the new shape");
        assert_eq!(fit.shaped, Vec2::new(751.0, 563.0));
        assert_eq!(fit.editor_inner, Vec2::new(1000.0, 700.0), "the editor's size is kept for the show's end");
        h.state_mut().show.as_mut().unwrap().reading = true;
        h.run_steps(2);
        assert!(h.state().show_window.is_none(), "an ineligible show gives the editor its window back");
    }

    #[test]
    fn a_show_started_in_full_screen_takes_the_editors_size_once_it_leaves_full_screen() {
        let mut h = browsed_show_from(Vec2::new(1440.0, 900.0), true);
        assert!(h.state().show_window.is_none(), "a full-screen window is left alone, its size is not the editor's");
        set_fullscreen(&mut h, false);
        h.set_size(Vec2::new(1000.0, 700.0));
        h.run_steps(2);
        let fit = h.state().show_window.as_ref().expect("fitted once out of full screen");
        assert_eq!(fit.editor_inner, Vec2::new(1000.0, 700.0), "the windowed size is what the show's end gives back");
    }
}
