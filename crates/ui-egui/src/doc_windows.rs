//! One native window per presentation, as peers: no window is the main one. Every presentation has a document window
//! of its own, with its own ribbon tab, hidden ribbon, panes, view and dialogs, and with no presentation open a window
//! shows the File view. The root viewport is a hidden host the windows are drawn from (craft-libs#5013). The window the
//! user works in holds the active presentation; closing a window closes its presentation and moves no other one into
//! it.

use crate::SlideApp;
use crate::state::UiState;
use craft::ui::contract::{Props as _, ShowContainer as _};
use craft::ui::runtime::env::WindowKey;
use craft::ui::shell::{DocumentWindow, DocumentWindows, LastWindow};
/// The interface state each window keeps for itself. The app's own fields hold the state of the window being drawn,
/// and the main window's between passes; the other windows' state waits here.
pub(crate) struct WindowUi {
    dialogs: crate::dialogs::DialogState,
    backstage: Option<crate::backstage::Backstage>,
    canvas_view: craft::behavior::CanvasView,
    picture: crate::canvas::picture::SlidePicture,
    canvas_menu: Option<crate::canvas::context_menu::CanvasMenu>,
    sorter: crate::sorter::State,
    selpane: crate::selpane::State,
    smartart_focus: Option<usize>,
    palette_open: bool,
    eyedropper: Option<crate::eyedropper::Armed>,
    ui: WindowUiState,
}

impl Default for WindowUi {
    fn default() -> Self {
        WindowUi {
            dialogs: Default::default(),
            backstage: None,
            // As `SlideApp::new` starts it: the canvas places it in the first pass.
            canvas_view: craft::behavior::CanvasView::new(egui::Rect::NOTHING, craft::behavior::kurbo::Point::ZERO, 1.0),
            picture: Default::default(),
            canvas_menu: None,
            sorter: Default::default(),
            selpane: Default::default(),
            smartart_focus: None,
            palette_open: false,
            eyedropper: None,
            ui: Default::default(),
        }
    }
}

/// The part of [`UiState`] that belongs to one window.
#[derive(Default)]
struct WindowUiState {
    tab: String,
    ribbon_collapsed: bool,
    view: crate::state::ViewMode,
    zoom: Option<f32>,
    pane: Option<String>,
    comment_focus: Option<(usize, usize)>,
    format_tab: String,
}

impl WindowUi {
    /// A new window's state: on Home, with the ribbon hidden when the window it came from hides it.
    fn fresh(from: &UiState) -> Self {
        let defaults = UiState::default();
        let ui = WindowUiState {
            tab: defaults.tab,
            ribbon_collapsed: from.ribbon_collapsed,
            view: defaults.view,
            zoom: defaults.zoom,
            pane: defaults.pane,
            comment_focus: None,
            format_tab: defaults.format_tab,
        };
        WindowUi { ui, ..Default::default() }
    }

    /// Exchanges this state with the app's live fields.
    fn swap(&mut self, app: &mut SlideApp) {
        use std::mem::swap;
        // Destructured in full so a new field can't be left out of the exchange.
        let WindowUi { dialogs, backstage, canvas_view, picture, canvas_menu, sorter, selpane, smartart_focus, palette_open, eyedropper, ui } = self;
        swap(dialogs, &mut app.dialogs);
        swap(backstage, &mut app.backstage);
        swap(canvas_view, &mut app.canvas_view);
        swap(picture, &mut app.picture);
        swap(canvas_menu, &mut app.canvas_menu);
        swap(sorter, &mut app.sorter);
        swap(selpane, &mut app.selpane);
        swap(smartart_focus, &mut app.smartart_focus);
        swap(palette_open, &mut app.palette_open);
        swap(eyedropper, &mut app.eyedropper);
        let WindowUiState { tab, ribbon_collapsed, view, zoom, pane, comment_focus, format_tab } = ui;
        swap(tab, &mut app.ui.tab);
        swap(ribbon_collapsed, &mut app.ui.ribbon_collapsed);
        swap(view, &mut app.ui.view);
        swap(zoom, &mut app.ui.zoom);
        swap(pane, &mut app.ui.pane);
        swap(comment_focus, &mut app.ui.comment_focus);
        swap(format_tab, &mut app.ui.format_tab);
    }
}

/// A window: a presentation's, or the File view's when no presentation is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    Home,
    Doc(u64),
}

impl Key {
    fn window_key(self) -> WindowKey {
        match self {
            Key::Home => WindowKey::main(),
            Key::Doc(uid) => WindowKey::new(format!("deckcraft.presentation.{uid}")),
        }
    }
}

/// The presentations' windows.
#[derive(Default)]
pub struct DocWindows {
    windows: DocumentWindows<Key>,
    /// The window whose state the app's own fields hold, between passes the active one.
    live: Option<Key>,
    /// Every other window's state.
    parked: Vec<(Key, WindowUi)>,
    /// The app's launch state went to the first window.
    started: bool,
    /// The active presentation as the last pass left it.
    last_active: Option<u64>,
    /// The File view's window was closed with no presentation open (macOS: the app keeps running with its menu bar).
    home_closed: bool,
    /// When `home_closed` became true: a reopen that arrives within the grace window is the close's echo, not a Dock click.
    home_closed_at: Option<std::time::Instant>,
    /// A quit going through the presentations' windows.
    quit: Option<Quit>,
}

impl DocWindows {
    /// A reopen (Dock click) that arrives within this long of the File view's window closing is the close's own echo
    /// (macOS delivers the reopen Apple event right after the last window closes), not a click.
    const REOPEN_GRACE: std::time::Duration = std::time::Duration::from_millis(500);

    /// Closes the File view's window: the last one, so the app runs with no window, as macOS allows.
    pub(crate) fn close_home(&mut self) {
        self.home_closed = true;
        self.home_closed_at = Some(std::time::Instant::now());
    }
}

/// ⌘Q: each unsaved presentation asks in its own window, brought to the front, one at a time. Cancel stops the quit;
/// once every one is answered the rest close and the app quits.
#[derive(Default)]
struct Quit {
    /// The presentation being asked about.
    asking: Option<u64>,
    /// Its window has its question open.
    asked: bool,
}

impl DocWindows {
    /// Draws every window from the root pass. Between passes the app's fields hold the active window's state, and the
    /// active presentation is the one of the window the user works in.
    pub(crate) fn show(&mut self, app: &mut SlideApp, ui: &mut egui::Ui) {
        self.sync(app);
        // A command since the last pass made another presentation active (Window › Next Window, ⌘`): its window
        // comes forward. A new presentation's window comes forward as it opens.
        let active_now = app.session.active().map(|doc| doc.uid);
        let last_open = self.last_active.is_some_and(|uid| app.session.documents().iter().any(|doc| doc.uid == uid));
        if last_open
            && active_now != self.last_active
            && let Some(uid) = active_now
        {
            self.windows.bring_forward(&Key::Doc(uid));
        }
        if let Some(key) = self.windows.active().copied() {
            self.make_live(app, key);
        }
        let mut made_active = None;
        for key in self.windows.keys() {
            let Some(id) = self.windows.window_of(&key) else { continue };
            let parked = (self.live != Some(key)).then(|| self.parked.iter().position(|(k, _)| *k == key)).flatten();
            if let Some(i) = parked {
                self.parked[i].1.swap(app);
            }
            set_window(app, ui.ctx(), key);
            if let Key::Doc(uid) = key {
                show_doc(app, uid);
            }
            let title = match key {
                Key::Doc(_) => app.session.active().map(|doc| doc.title()).unwrap_or_default(),
                Key::Home => "DeckCraft".to_owned(),
            };
            let raise = self.windows.take_raise(id);
            let mut window = DocumentWindow::new(title).id_salt(("deckcraft.window", key)).in_list(self.windows.list_mut(), id);
            if raise {
                window = window.raise();
            }
            let output = window.show(ui, |ui, _| app.window_ui(ui)).output;
            if output.close_requested.is_some() {
                match key {
                    Key::Doc(_) => app.close_presentation(),
                    Key::Home => {
                        self.home_closed = true;
                        self.home_closed_at = Some(std::time::Instant::now());
                        if LastWindow::platform() == LastWindow::Quit {
                            ui.ctx().send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
                        }
                    }
                }
            }
            let shown = match key {
                Key::Doc(uid) => Some(uid),
                Key::Home => None,
            };
            made_active = made_active.or(app.session.active().map(|doc| doc.uid).filter(|uid| Some(*uid) != shown));
            if let Some(i) = parked {
                self.parked[i].1.swap(app);
            }
        }
        // A command in a window made another presentation active (Next Window, Open of an open file): its window comes
        // forward. A new presentation's window opens in the next pass.
        let opening = made_active.filter(|uid| !self.windows.bring_forward(&Key::Doc(*uid)));
        let active = self.windows.active().copied();
        if let Some(key) = active {
            self.make_live(app, key);
            set_window(app, ui.ctx(), key);
        }
        let uid = match active {
            _ if opening.is_some() => opening,
            Some(Key::Doc(uid)) => Some(uid),
            _ => None,
        };
        if let Some(i) = uid.and_then(|uid| app.session.documents().iter().position(|doc| doc.uid == uid)) {
            app.session.set_active(i);
        }
        self.last_active = app.session.active().map(|doc| doc.uid);
    }

    /// The hidden root keeps drawing the windows; from the app's `logic`. A click on the Dock icon with no window open
    /// brings back the File view's window, and a presentation opened with none (File › New from the menu bar) asks the
    /// hidden root for the pass that makes its window.
    pub(crate) fn keep_root_running(&mut self, app: &SlideApp, ctx: &egui::Context) {
        if craft::ui::shell::take_reopened(ctx) && self.windows.is_empty() {
            // macOS sends the reopen Apple event in the same breath as the user's close of the last window; only
            // honor a reopen that comes a beat later, as a Dock click does.
            if self.home_closed_at.is_none_or(|at| at.elapsed() >= Self::REOPEN_GRACE) {
                self.home_closed = false;
                self.home_closed_at = None;
            }
        }
        if self.wanted(app) != self.windows.keys() {
            craft::ui::shell::wake_root(ctx);
        }
        self.windows.keep_root_running(ctx);
    }

    /// The windows the open presentations need: one each, or the File view's with none open until it is closed.
    fn wanted(&self, app: &SlideApp) -> Vec<Key> {
        let mut keys: Vec<Key> = app.session.documents().iter().map(|doc| Key::Doc(doc.uid)).collect();
        if keys.is_empty() && !self.home_closed {
            keys.push(Key::Home);
        }
        keys
    }

    /// Matches the windows to the open presentations: a closed one's window goes and no other presentation moves into
    /// it; a new one gets a window on Home that keeps the ribbon hidden when the window it came from hides it. With
    /// none open the File view has a window, until it is closed.
    fn sync(&mut self, app: &SlideApp) {
        if !app.session.documents().is_empty() {
            self.home_closed = false;
            self.home_closed_at = None;
        }
        let keys = self.wanted(app);
        for gone in self.windows.sync(&keys) {
            self.parked.retain(|(key, _)| *key != gone);
            if self.live == Some(gone) {
                self.live = None;
            }
        }
    }

    /// Puts window `key`'s state in the app's fields, parking the state they held.
    fn make_live(&mut self, app: &mut SlideApp, key: Key) {
        if self.live == Some(key) {
            return;
        }
        if !std::mem::replace(&mut self.started, true) {
            self.live = Some(key);
            return;
        }
        let mut state = match self.parked.iter().position(|(k, _)| *k == key) {
            Some(i) => self.parked.remove(i).1,
            None => WindowUi::fresh(&app.ui),
        };
        state.swap(app);
        if let Some(old) = self.live.replace(key) {
            self.parked.push((old, state));
        }
    }

    /// Starts a quit through the windows (⌘Q), unless one is running.
    pub(crate) fn start_quit(&mut self) {
        self.quit.get_or_insert_default();
    }

    /// Whether a quit is going through the windows.
    #[cfg(test)]
    pub(crate) fn quitting(&self) -> bool {
        self.quit.is_some()
    }

    /// Moves a running quit one step, in the app's logic before the windows are drawn: brings the next unsaved
    /// presentation's window to the front, asks in it once it is the active one (the native sheet attaches to the key
    /// window), and when its question ends with the presentation still open (Cancel, a cancelled Save As) stops. With
    /// none left unsaved it closes the rest and the app quits.
    pub(crate) fn step_quit(&mut self, app: &mut SlideApp, ctx: &egui::Context) {
        let Some(quit) = &mut self.quit else { return };
        ctx.request_repaint();
        let open = |app: &SlideApp, uid: u64| app.session.documents().iter().position(|doc| doc.uid == uid);
        if let Some(uid) = quit.asking
            && open(app, uid).is_some()
        {
            if !quit.asked {
                if self.live == Some(Key::Doc(uid)) {
                    quit.asked = true;
                    app.start_closing(craft::quit::CloseScope::Close, vec![uid]);
                }
                return;
            }
            // The question ended with the presentation open (Cancel, a cancelled Save As): the quit stops.
            if !self.with_window(app, uid, |app| app.dialogs.closing.is_some()) {
                self.quit = None;
            }
            return;
        }
        let next = app.session.documents().iter().find(|doc| doc.is_dirty()).map(|doc| doc.uid);
        *quit = Quit { asking: next, asked: false };
        match next {
            Some(uid) => {
                self.windows.bring_forward(&Key::Doc(uid));
            }
            None => {
                self.quit = None;
                self.home_closed = true;
                while !app.session.documents().is_empty() {
                    app.session.close_document(0);
                }
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
            }
        }
    }

    /// The windows, in the order they opened.
    #[cfg(test)]
    pub(crate) fn keys(&self) -> Vec<Key> {
        self.windows.keys()
    }

    /// The window the user works in.
    #[cfg(test)]
    pub(crate) fn active(&self) -> Option<Key> {
        self.windows.active().copied()
    }

    /// Runs `f` with the window state of presentation `uid` live in the app, as its window's pass has it.
    pub fn with_window<R>(&mut self, app: &mut SlideApp, uid: u64, f: impl FnOnce(&mut SlideApp) -> R) -> R {
        let key = Key::Doc(uid);
        let parked = (self.live != Some(key)).then(|| self.parked.iter_mut().find(|(k, _)| *k == key)).flatten();
        let Some((_, parked)) = parked else { return f(app) };
        parked.swap(app);
        let result = f(app);
        parked.swap(app);
        result
    }
}

/// Makes `key` the window being drawn, for the app and for the dialog helpers that have only the context.
fn set_window(app: &mut SlideApp, ctx: &egui::Context, key: Key) {
    app.window_key = key.window_key();
    crate::dialogs::set_window_key(ctx, app.window_key.clone());
}

/// Makes `uid` the presentation the window being drawn shows.
fn show_doc(app: &mut SlideApp, uid: u64) {
    if let Some(i) = app.session.documents().iter().position(|doc| doc.uid == uid) {
        app.session.set_shown(i);
    }
}

/// The settings a relaunch restores: the window opens on Home, keeping a hidden ribbon hidden.
pub(crate) fn relaunched(saved: UiState) -> UiState {
    UiState { tab: UiState::default().tab, ..saved }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;
    use craft::ui::runtime::commands::{CommandRef, FireSource};
    use deckcraft_engine::Session;
    use egui_kittest::kittest::Queryable as _;
    use serde_json::json;

    fn two_presentations() -> egui_kittest::Harness<'static, SlideApp> {
        let mut h = crate::test_harness::harness(Session::with_new(), Services::default());
        h.state_mut().doc_windows = Some(DocWindows::default());
        h.run();
        h
    }

    fn take_windows(h: &mut egui_kittest::Harness<'static, SlideApp>) -> DocWindows {
        h.state_mut().doc_windows.take().expect("windows")
    }

    fn uid(h: &mut egui_kittest::Harness<'static, SlideApp>) -> u64 {
        h.state_mut().session.active().map(|doc| doc.uid).expect("a presentation")
    }

    fn keys(h: &mut egui_kittest::Harness<'static, SlideApp>) -> Vec<Key> {
        h.state_mut().doc_windows.as_ref().expect("windows").keys()
    }

    /// A new presentation opens in a window of its own, on Home, with the ribbon hidden when the window it came from
    /// hides it; the first window keeps its own tab.
    #[test]
    fn a_new_presentation_opens_on_home_in_its_own_window_keeping_a_hidden_ribbon() {
        let mut h = two_presentations();
        let first = uid(&mut h);
        h.state_mut().ui.tab = "Insert".into();
        h.state_mut().ui.ribbon_collapsed = true;
        h.state_mut().run("file.new", json!({})).expect("new presentation");
        h.run();
        let new = uid(&mut h);
        assert_eq!(keys(&mut h), [Key::Doc(first), Key::Doc(new)], "a window each, none of them main");
        let mut windows = take_windows(&mut h);
        assert_eq!(windows.active(), Some(Key::Doc(new)), "the new window is the active one");
        let app = h.state_mut();
        assert_eq!((app.ui.tab.as_str(), app.ui.ribbon_collapsed), ("Home", true), "on Home, keeping the ribbon hidden");
        let tab = windows.with_window(app, first, |app| app.ui.tab.clone());
        assert_eq!(tab, "Insert", "the first window keeps its tab");
        app.doc_windows = Some(windows);
    }

    /// Each window keeps its own tab and hidden ribbon.
    #[test]
    fn each_window_keeps_its_own_tab_and_ribbon() {
        let mut h = two_presentations();
        let first = uid(&mut h);
        h.state_mut().run("file.new", json!({})).expect("new presentation");
        h.run();
        h.state_mut().ui.tab = "Design".into();
        h.state_mut().ui.ribbon_collapsed = true;
        h.state_mut().run("window.next", json!({})).expect("next window");
        h.run();
        assert_eq!(uid(&mut h), first);
        let app = h.state_mut();
        assert_eq!((app.ui.tab.as_str(), app.ui.ribbon_collapsed), ("Home", false), "the first window's ribbon is untouched");
        h.state_mut().run("window.next", json!({})).expect("next window");
        h.run();
        let app = h.state_mut();
        assert_eq!((app.ui.tab.as_str(), app.ui.ribbon_collapsed), ("Design", true), "the second window keeps its own");
    }

    /// Closing a presentation closes its window only: no other presentation moves into it, and the one left keeps its
    /// window and state. With none left the File view shows in a window, and closing that leaves the app running.
    #[test]
    fn closing_a_window_moves_no_presentation_into_another() {
        let mut h = two_presentations();
        let first = uid(&mut h);
        h.state_mut().ui.tab = "Review".into();
        h.state_mut().run("file.new", json!({})).expect("new presentation");
        h.run();
        h.state_mut().run("file.close", json!({})).expect("close the second");
        h.run();
        assert_eq!(keys(&mut h), [Key::Doc(first)], "only the second's window went");
        assert_eq!(h.state_mut().ui.tab, "Review", "the first window keeps its own state");
        h.state_mut().run("file.close", json!({})).expect("close the first");
        h.run_steps(2);
        assert_eq!(keys(&mut h), [Key::Home], "with no presentation the File view has a window");
        assert!(h.state_mut().backstage.is_some(), "showing the File view");
    }

    /// The File view's close button, as its user presses it in the fallback layer, closes the last window.
    #[test]
    fn the_file_views_close_button_closes_the_last_window() {
        let mut h = two_presentations();
        h.state_mut().run("file.close", json!({})).expect("close the presentation");
        h.run_steps(2);
        assert_eq!(keys(&mut h), [Key::Home], "the File view's window");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Close").click();
        h.run_steps(2);
        assert!(keys(&mut h).is_empty(), "no window is left");
    }

    /// File › Close (⌘W) with no presentation open closes the File view's window, the last one: the app stays open
    /// with no window, as macOS allows.
    #[test]
    fn close_with_no_presentation_closes_the_last_window() {
        let mut h = two_presentations();
        h.state_mut().run("file.close", json!({})).expect("close the presentation");
        h.run_steps(2);
        assert_eq!(keys(&mut h), [Key::Home], "the File view's window");
        let ctx = h.ctx.clone();
        assert!(
            craft::ui::runtime::commands::fire(&ctx, CommandRef::from("app.closePresentation"), FireSource::Menu),
            "File › Close is allowed"
        );
        h.run_steps(2);
        assert!(keys(&mut h).is_empty(), "the File view's window goes");
    }

    /// ⌘Q with every window closed quits the app: macOS lets an app run with no window, and quitting still works.
    #[test]
    fn quit_with_every_window_closed_quits() {
        let mut h = two_presentations();
        h.state_mut().run("file.close", json!({})).expect("close the presentation");
        h.run_steps(2);
        let mut windows = take_windows(&mut h);
        windows.home_closed = true;
        h.state_mut().doc_windows = Some(windows);
        h.run_steps(2);
        assert!(keys(&mut h).is_empty(), "every window closed");
        let ctx = h.ctx.clone();
        assert!(craft::quit::on_menu_event(&ctx, craft::quit::QUIT_MENU_ID), "the Quit menu item");
        h.step();
        assert!(
            h.output()
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .is_some_and(|viewport| viewport.commands.contains(&egui::ViewportCommand::Close)),
            "the quit asks the root to close"
        );
        h.input_mut()
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .expect("the root's info")
            .events
            .push(egui::ViewportEvent::Close);
        h.step();
        assert!(h.state().has_left(), "the app quits");
    }

    /// Every window closed, the File view's too: File › New from the menu bar opens a presentation in a window, and a
    /// click on the Dock icon brings back the File view's window.
    #[test]
    fn with_every_window_closed_the_menu_and_the_dock_icon_open_a_window() {
        let mut h = two_presentations();
        h.state_mut().run("file.close", json!({})).expect("close the presentation");
        h.run_steps(2);
        assert_eq!(keys(&mut h), [Key::Home]);
        let mut windows = take_windows(&mut h);
        windows.home_closed = true;
        h.state_mut().doc_windows = Some(windows);
        h.run_steps(2);
        assert!(keys(&mut h).is_empty(), "every window closed");
        let ctx = h.ctx.clone();
        assert!(craft::ui::runtime::commands::fire(&ctx, CommandRef::from("file.new"), FireSource::Menu), "File › New is allowed");
        h.run_steps(2);
        let new = uid(&mut h);
        assert_eq!(keys(&mut h), [Key::Doc(new)], "the new presentation has a window");
        h.state_mut().run("file.close", json!({})).expect("close it");
        h.run_steps(2);
        let mut windows = take_windows(&mut h);
        windows.home_closed = true;
        h.state_mut().doc_windows = Some(windows);
        h.run_steps(2);
        assert!(keys(&mut h).is_empty());
        craft::ui::shell::reopen(&ctx);
        h.run_steps(2);
        assert_eq!(keys(&mut h), [Key::Home], "the Dock icon brings back the File view's window");
    }

    /// A Dock click right after the File view's window closed is the close's own echo (macOS delivers the reopen
    /// Apple event with the close), not a click: the window stays closed. A later click reopens it.
    #[test]
    fn a_reopen_right_after_the_file_view_closed_is_the_close_not_a_dock_click() {
        let mut h = two_presentations();
        h.state_mut().run("file.close", json!({})).expect("close the presentation");
        h.run_steps(2);
        assert_eq!(keys(&mut h), [Key::Home]);
        let ctx = h.ctx.clone();
        let mut windows = take_windows(&mut h);
        windows.home_closed = true;
        windows.home_closed_at = Some(std::time::Instant::now());
        h.state_mut().doc_windows = Some(windows);
        h.run_steps(2);
        assert!(keys(&mut h).is_empty(), "every window closed");
        craft::ui::shell::reopen(&ctx);
        h.run_steps(2);
        assert!(keys(&mut h).is_empty(), "the close's own reopen is ignored, not a Dock click");
        let mut windows = take_windows(&mut h);
        windows.home_closed_at =
            Some(std::time::Instant::now() - DocWindows::REOPEN_GRACE - std::time::Duration::from_millis(1));
        h.state_mut().doc_windows = Some(windows);
        craft::ui::shell::reopen(&ctx);
        h.run_steps(2);
        assert_eq!(keys(&mut h), [Key::Home], "a later Dock click reopens the File view");
    }

    /// ⌘` and ⇧⌘` go to the next and the previous presentation's window, and the choice stands.
    #[test]
    fn next_and_previous_window_cycle_through_the_presentations() {
        let mut h = two_presentations();
        let first = h.state_mut().session.active().map(|doc| doc.uid).expect("a presentation");
        for _ in 0..2 {
            h.state_mut().run("file.new", json!({})).expect("new presentation");
            h.run();
        }
        let uids: Vec<u64> = h.state_mut().session.documents().iter().map(|doc| doc.uid).collect();
        let active = |h: &mut egui_kittest::Harness<'static, SlideApp>, id: &str| {
            h.state_mut().run(id, json!({})).expect(id);
            h.run();
            h.state_mut().session.active().map(|doc| doc.uid)
        };
        assert_eq!(active(&mut h, "window.next"), Some(first), "after the last comes the first");
        assert_eq!(active(&mut h, "window.next"), Some(uids[1]));
        assert_eq!(active(&mut h, "window.previous"), Some(first));
        assert_eq!(active(&mut h, "window.previous"), Some(uids[2]), "before the first comes the last");
    }

    /// The keys themselves: ⌘` runs Next Window and ⇧⌘` Previous Window.
    #[test]
    fn cmd_backtick_from_the_keyboard_cycles_the_windows() {
        let mut h = two_presentations();
        for _ in 0..2 {
            h.state_mut().run("file.new", json!({})).expect("a new presentation");
            h.run();
        }
        let uids: Vec<u64> = h.state_mut().session.documents().iter().map(|doc| doc.uid).collect();
        assert_eq!(uids.len(), 3);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Backtick);
        h.run();
        assert_eq!(h.state_mut().session.active().map(|doc| doc.uid), Some(uids[1]), "⌘` goes to the next window");
        h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Backtick);
        h.run();
        assert_eq!(h.state_mut().session.active().map(|doc| doc.uid), Some(uids[0]), "⇧⌘` goes back");
    }

    /// The open presentations, those whose window is asking, and the active window's.
    fn quit_state(h: &mut egui_kittest::Harness<'static, SlideApp>) -> (Vec<u64>, Vec<u64>, Vec<u64>) {
        let mut windows = take_windows(h);
        let app = h.state_mut();
        let open: Vec<u64> = app.session.documents().iter().map(|doc| doc.uid).collect();
        let asking = open.iter().copied().filter(|&uid| windows.with_window(app, uid, |app| app.dialogs.closing.is_some())).collect();
        let active = match windows.active() {
            Some(Key::Doc(uid)) => vec![uid],
            _ => vec![],
        };
        app.doc_windows = Some(windows);
        (open, asking, active)
    }

    fn press_quit(h: &mut egui_kittest::Harness<'static, SlideApp>) {
        h.state_mut().doc_windows.as_mut().expect("windows").start_quit();
        h.run_steps(4);
    }

    /// Opens a second presentation, A then B, each in its window, edits the ones `dirty` names and leaves B in front.
    fn a_and_b(dirty: [bool; 2]) -> (egui_kittest::Harness<'static, SlideApp>, [u64; 2]) {
        let mut h = two_presentations();
        h.state_mut().run("file.new", json!({})).expect("new presentation");
        h.run();
        let uids: Vec<u64> = h.state_mut().session.documents().iter().map(|doc| doc.uid).collect();
        for (i, edit) in dirty.into_iter().enumerate() {
            if edit {
                h.state_mut().session.set_active(i);
                h.state_mut().run("slide.new", json!({})).expect("an edit");
            }
        }
        h.state_mut().session.set_active(1);
        h.run_steps(2);
        assert_eq!(keys(&mut h), [Key::Doc(uids[0]), Key::Doc(uids[1])], "a window each");
        (h, [uids[0], uids[1]])
    }

    /// The owner's bug: ⌘Q with a clean presentation in one window and an unsaved one in front in another closed the
    /// clean one first, which moved the unsaved one into the other window and took its sheet's window away; the
    /// question vanished unanswered and the quit stayed stuck. Now no presentation moves, the question stays in its
    /// window, nothing closes until it is answered, and Don't Save quits.
    #[test]
    fn quit_keeps_the_question_in_its_window_until_answered() {
        let (mut h, [a, b]) = a_and_b([false, true]);
        press_quit(&mut h);
        assert_eq!(quit_state(&mut h), (vec![a, b], vec![b], vec![b]), "B asks in its own window; A stays open meanwhile");
        h.run_steps(4);
        assert_eq!(quit_state(&mut h), (vec![a, b], vec![b], vec![b]), "the question stays up");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Don't Save").click();
        h.run_steps(4);
        assert!(h.state_mut().session.documents().is_empty(), "every presentation closes");
        assert!(!h.state_mut().doc_windows.as_ref().expect("windows").quitting(), "the app quits");
    }

    /// Cancel stops the quit and leaves both presentations open; the next ⌘Q asks again.
    #[test]
    fn cancel_stops_the_quit_and_the_next_quit_asks_again() {
        let (mut h, [a, b]) = a_and_b([false, true]);
        press_quit(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").click();
        h.run_steps(4);
        assert_eq!(quit_state(&mut h), (vec![a, b], vec![], vec![b]), "Cancel stops the quit");
        assert!(!h.state_mut().doc_windows.as_ref().expect("windows").quitting());
        press_quit(&mut h);
        assert_eq!(quit_state(&mut h), (vec![a, b], vec![b], vec![b]), "a second ⌘Q asks again");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Don't Save").click();
        h.run_steps(4);
        assert!(h.state_mut().session.documents().is_empty() && !h.state_mut().doc_windows.as_ref().expect("windows").quitting());
    }

    /// The reverse: the window behind holds the unsaved presentation; it comes to the front and asks there.
    #[test]
    fn quit_brings_the_unsaved_window_to_the_front_to_ask() {
        let (mut h, [a, b]) = a_and_b([true, false]);
        press_quit(&mut h);
        assert_eq!(quit_state(&mut h), (vec![a, b], vec![a], vec![a]), "A comes to the front and asks in its window");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Don't Save").click();
        h.run_steps(4);
        assert!(h.state_mut().session.documents().is_empty() && !h.state_mut().doc_windows.as_ref().expect("windows").quitting());
    }

    /// ⌘Q with several unsaved windows asks each in its own window in turn; Cancel stops the quit, and once every one
    /// is answered every presentation closes.
    #[test]
    fn quit_asks_each_unsaved_window_in_turn() {
        let mut h = two_presentations();
        for _ in 0..2 {
            h.state_mut().run("file.new", json!({})).expect("new presentation");
            h.run();
        }
        let uids: Vec<u64> = h.state_mut().session.documents().iter().map(|doc| doc.uid).collect();
        for &uid in &uids[1..] {
            let i = h.state_mut().session.documents().iter().position(|doc| doc.uid == uid).expect("open");
            h.state_mut().session.set_active(i);
            h.state_mut().run("slide.new", json!({})).expect("an edit");
        }
        press_quit(&mut h);
        assert_eq!(quit_state(&mut h).1, vec![uids[1]], "the first unsaved one asks");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").click();
        h.run_steps(4);
        assert_eq!(quit_state(&mut h).1, Vec::<u64>::new(), "Cancel stops the quit");
        assert!(!h.state_mut().doc_windows.as_ref().expect("windows").quitting());
        press_quit(&mut h);
        for (k, &uid) in uids[1..].iter().enumerate() {
            assert_eq!(quit_state(&mut h).1, vec![uid], "presentation {k} asks in its window");
            assert!(quit_state(&mut h).0.contains(&uids[0]), "the clean one waits for the answers");
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Don't Save").click();
            h.run_steps(4);
        }
        assert!(h.state_mut().session.documents().is_empty(), "every presentation answered");
        assert!(!h.state_mut().doc_windows.as_ref().expect("windows").quitting(), "the app quits");
    }

    /// A relaunched window opens on Home and keeps a hidden ribbon hidden.
    #[test]
    fn a_relaunch_opens_on_home_keeping_a_hidden_ribbon() {
        let saved = UiState { tab: "Insert".into(), ribbon_collapsed: true, ..UiState::default() };
        let ui = relaunched(saved);
        assert_eq!((ui.tab.as_str(), ui.ribbon_collapsed), ("Home", true));
    }
}
