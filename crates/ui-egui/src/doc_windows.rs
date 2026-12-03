//! One native window per presentation: the main window shows one presentation and every other
//! presentation has a document window of its own, with its own ribbon tab, hidden ribbon, panes, view and dialogs.
//! The window the user works in holds the active presentation.

use crate::SlideApp;
use crate::state::UiState;
use craft::ui::contract::{Props as _, ShowContainer as _};
use craft::ui::runtime::env::WindowKey;
use craft::ui::shell::DocumentWindow;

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

/// The presentations' windows.
#[derive(Default)]
pub struct DocWindows {
    /// The presentation the main window shows.
    main: Option<u64>,
    /// The other presentations' windows, in the order they opened, with their parked state.
    others: Vec<(u64, WindowUi)>,
    /// Presentations whose window comes forward in the next pass.
    raise: Vec<u64>,
    /// The active presentation as the last pass left it.
    last_active: Option<u64>,
    /// The main window had the focus in the last pass.
    main_focused: bool,
    /// A quit going through the presentations' windows.
    quit: Option<Quit>,
}

/// ⌘Q with several windows: each unsaved presentation asks in its own window, brought to the front, one at a time.
/// Cancel stops the quit; once every one is answered the rest close and the app quits.
#[derive(Default)]
struct Quit {
    /// The presentation being asked about.
    asking: Option<u64>,
    /// Its window has its question open.
    asked: bool,
}

impl DocWindows {
    /// Draws every window: the main window's presentation in the root pass, the others in their own windows. Between
    /// passes the app's fields hold the main window's state again, and the active presentation is the one of the
    /// window the user works in.
    pub(crate) fn show(&mut self, app: &mut SlideApp, ui: &mut egui::Ui) {
        self.sync(app);
        let focused_before = app.session.active().map(|doc| doc.uid);
        // The window that gains the focus makes its presentation active; until then a command's choice stands.
        let main_focused = ui.ctx().input(|input| input.viewport().focused == Some(true));
        let mut focused = (main_focused && !self.main_focused).then_some(self.main).flatten();
        self.main_focused = main_focused;
        // A command that made another presentation active (File › New, Open, Window › Next Window) hands it the focus.
        let mut made_active = focused_before.filter(|uid| self.last_active.is_some_and(|last| last != *uid));
        let main = self.main;
        if let Some(uid) = main {
            show_doc(app, uid);
        }
        app.window_ui(ui);
        made_active = made_active.or(changed(app, main));
        for (uid, parked) in &mut self.others {
            let uid = *uid;
            let raise = self.raise.contains(&uid);
            parked.swap(app);
            app.window_key = WindowKey::new(format!("deckcraft.presentation.{uid}"));
            show_doc(app, uid);
            let title = app.session.active().map(|doc| doc.title()).unwrap_or_default();
            let mut window = DocumentWindow::new(title).id_salt(("deckcraft.presentation", uid));
            if raise {
                window = window.raise();
            }
            let output = window.show(ui, |ui, _| app.window_ui(ui)).output;
            if output.focus_gained {
                focused = Some(uid);
            }
            if output.close_requested.is_some() {
                app.close_presentation();
            }
            made_active = made_active.or(changed(app, Some(uid)));
            app.window_key = WindowKey::main();
            parked.swap(app);
        }
        self.raise.clear();
        let active = made_active.or(focused).or(focused_before);
        if let Some(i) = active.and_then(|uid| app.session.documents().iter().position(|doc| doc.uid == uid)) {
            app.session.set_active(i);
        }
        match made_active {
            Some(uid) if Some(uid) == self.main => ui.ctx().send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus),
            Some(uid) => self.raise.push(uid),
            None => {}
        }
        self.last_active = app.session.active().map(|doc| doc.uid);
    }

    /// Matches the windows to the open presentations: a closed one's window goes, a new one gets a window on Home that
    /// keeps the ribbon hidden when the main window hides it. When the main window's presentation closes, the main
    /// window takes the next one's window over.
    fn sync(&mut self, app: &mut SlideApp) {
        let uids: Vec<u64> = app.session.documents().iter().map(|doc| doc.uid).collect();
        self.others.retain(|(uid, _)| uids.contains(uid));
        if self.main.is_none_or(|main| !uids.contains(&main)) {
            self.main = None;
            if !self.others.is_empty() {
                let (uid, mut parked) = self.others.remove(0);
                parked.swap(app);
                self.main = Some(uid);
            } else {
                self.main = uids.first().copied();
            }
        }
        for uid in uids {
            if Some(uid) != self.main && !self.others.iter().any(|(other, _)| *other == uid) {
                self.others.push((uid, WindowUi::fresh(&app.ui)));
                self.raise.push(uid);
            }
        }
    }

    /// Starts a quit through the windows (⌘Q), unless one is running.
    pub(crate) fn start_quit(&mut self) {
        self.quit.get_or_insert_default();
    }

    /// Whether a quit is going through the windows.
    pub(crate) fn quitting(&self) -> bool {
        self.quit.is_some()
    }

    /// Moves a running quit one step, in the app's logic before the windows are drawn: makes the next unsaved
    /// presentation active (its window comes forward when drawn), asks in its window once it is in front, and when its
    /// question ends with the presentation still open (Cancel, a cancelled Save As) stops. With none left unsaved it
    /// closes the rest and asks the main window to close, and the app quits.
    pub(crate) fn step_quit(&mut self, app: &mut SlideApp, ctx: &egui::Context) {
        let Some(quit) = &mut self.quit else { return };
        ctx.request_repaint();
        let open = |app: &SlideApp, uid: u64| app.session.documents().iter().position(|doc| doc.uid == uid);
        if let Some(uid) = quit.asking
            && open(app, uid).is_some()
        {
            if !quit.asked {
                if self.last_active == Some(uid) {
                    quit.asked = true;
                    self.with_window(app, uid, |app| app.start_closing(craft::quit::CloseScope::Close, vec![uid]));
                }
                return;
            }
            // The question ended with the presentation open (Cancel, a cancelled Save As): the quit stops.
            if !self.with_window(app, uid, |app| app.dialogs.closing.is_some()) {
                self.quit = None;
            }
            return;
        }
        // The clean presentations close only once every unsaved one is answered: closing the main window's one earlier
        // moves another presentation into the main window and takes the question's window away under it.
        let next = app.session.documents().iter().position(|doc| doc.is_dirty());
        *quit = Quit { asking: next.map(|i| app.session.documents()[i].uid), asked: false };
        match next {
            Some(i) => app.session.set_active(i),
            None => {
                self.quit = None;
                while !app.session.documents().is_empty() {
                    app.session.close_document(0);
                }
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
            }
        }
    }

    /// The presentation the main window shows.
    pub fn main(&self) -> Option<u64> {
        self.main
    }

    /// The presentations with a window of their own, in the order they opened.
    pub fn others(&self) -> Vec<u64> {
        self.others.iter().map(|(uid, _)| *uid).collect()
    }

    /// Runs `f` with the window state of presentation `uid` live in the app, as its window's pass has it.
    pub fn with_window<R>(&mut self, app: &mut SlideApp, uid: u64, f: impl FnOnce(&mut SlideApp) -> R) -> R {
        let Some((_, parked)) = self.others.iter_mut().find(|(other, _)| *other == uid) else { return f(app) };
        parked.swap(app);
        let result = f(app);
        parked.swap(app);
        result
    }
}

/// Makes `uid` the presentation the window being drawn shows.
fn show_doc(app: &mut SlideApp, uid: u64) {
    if let Some(i) = app.session.documents().iter().position(|doc| doc.uid == uid) {
        app.session.set_shown(i);
    }
}

/// The presentation a window's pass made active, when it is not the one the window shows (`shown`).
fn changed(app: &SlideApp, shown: Option<u64>) -> Option<u64> {
    app.session.active().map(|doc| doc.uid).filter(|uid| Some(*uid) != shown)
}

/// The settings a relaunch restores: the window opens on Home, keeping a hidden ribbon hidden.
pub(crate) fn relaunched(saved: UiState) -> UiState {
    UiState { tab: UiState::default().tab, ..saved }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;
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

    /// A new presentation opens in a window of its own, on Home, with the ribbon hidden when the window it came from
    /// hides it; the main window keeps its own tab.
    #[test]
    fn a_new_presentation_opens_on_home_in_its_own_window_keeping_a_hidden_ribbon() {
        let mut h = two_presentations();
        h.state_mut().ui.tab = "Insert".into();
        h.state_mut().ui.ribbon_collapsed = true;
        h.state_mut().run("file.new", json!({})).expect("new presentation");
        h.run();
        let app = h.state_mut();
        let mut windows = app.doc_windows.take().expect("windows");
        let [new] = windows.others()[..] else { panic!("one other window: {:?}", windows.others()) };
        assert_eq!(app.session.active().map(|doc| doc.uid), Some(new), "the new presentation is active");
        assert_eq!(app.ui.tab, "Insert", "the main window keeps its tab");
        let (tab, collapsed) = windows.with_window(app, new, |app| (app.ui.tab.clone(), app.ui.ribbon_collapsed));
        assert_eq!(tab, "Home", "the new window opens on Home");
        assert!(collapsed, "the new window keeps the ribbon hidden");
        app.doc_windows = Some(windows);
    }

    /// Each window keeps its own tab and hidden ribbon.
    #[test]
    fn each_window_keeps_its_own_tab_and_ribbon() {
        let mut h = two_presentations();
        h.state_mut().run("file.new", json!({})).expect("new presentation");
        h.run();
        let mut windows = take_windows(&mut h);
        let new = windows.others()[0];
        let app = h.state_mut();
        windows.with_window(app, new, |app| {
            app.ui.tab = "Design".into();
            app.ui.ribbon_collapsed = true;
        });
        app.doc_windows = Some(windows);
        h.run();
        let mut windows = take_windows(&mut h);
        let app = h.state_mut();
        assert_eq!((app.ui.tab.as_str(), app.ui.ribbon_collapsed), ("Home", false), "the main window's ribbon is untouched");
        let state = windows.with_window(app, new, |app| (app.ui.tab.clone(), app.ui.ribbon_collapsed));
        assert_eq!(state, ("Design".to_string(), true), "the other window keeps its own");
        app.doc_windows = Some(windows);
    }

    /// Closing the main window's presentation hands the main window the next presentation, with that window's state.
    #[test]
    fn the_main_window_takes_over_the_next_window_when_its_presentation_closes() {
        let mut h = two_presentations();
        let first = h.state_mut().session.active().map(|doc| doc.uid).expect("a presentation");
        h.state_mut().run("file.new", json!({})).expect("new presentation");
        h.run();
        let mut windows = take_windows(&mut h);
        let second = windows.others()[0];
        windows.with_window(h.state_mut(), second, |app| app.ui.tab = "Review".into());
        assert_eq!(windows.main(), Some(first));
        let app = h.state_mut();
        app.doc_windows = Some(windows);
        let i = app.session.documents().iter().position(|doc| doc.uid == first).expect("first");
        app.session.close_document(i);
        h.run();
        let windows = take_windows(&mut h);
        assert_eq!((windows.main(), windows.others()), (Some(second), vec![]));
        assert_eq!(h.state_mut().ui.tab, "Review", "the main window takes the closed-over window's state");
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

    /// The open presentations, those whose window is asking, and those with a window of their own.
    fn quit_state(h: &mut egui_kittest::Harness<'static, SlideApp>) -> (Vec<u64>, Vec<u64>, Vec<u64>) {
        let mut windows = take_windows(h);
        let app = h.state_mut();
        let open: Vec<u64> = app.session.documents().iter().map(|doc| doc.uid).collect();
        let asking = open.iter().copied().filter(|&uid| windows.with_window(app, uid, |app| app.dialogs.closing.is_some())).collect();
        let others = windows.others();
        app.doc_windows = Some(windows);
        (open, asking, others)
    }

    fn press_quit(h: &mut egui_kittest::Harness<'static, SlideApp>) {
        h.state_mut().doc_windows.as_mut().expect("windows").start_quit();
        h.run_steps(4);
    }

    /// Opens one more presentation after the main window's, in a window of its own, edits the ones `dirty` names (0
    /// the main window's, 1 the other) and leaves the other one active.
    fn main_and_other(dirty: [bool; 2]) -> (egui_kittest::Harness<'static, SlideApp>, [u64; 2]) {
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
        assert_eq!(h.state_mut().doc_windows.as_ref().expect("windows").others(), vec![uids[1]], "the second has a window of its own");
        (h, [uids[0], uids[1]])
    }

    /// The owner's bug: ⌘Q with a clean presentation in the main window and an unsaved one in front in its own window
    /// closed the clean one first, which moved the unsaved one into the main window and took its sheet's window away;
    /// the question vanished unanswered and the quit stayed stuck. Now the question stays in its window, nothing
    /// closes until it is answered, and Don't Save quits.
    #[test]
    fn quit_keeps_the_question_in_its_window_until_answered() {
        let (mut h, [a, b]) = main_and_other([false, true]);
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
        let (mut h, [a, b]) = main_and_other([false, true]);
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

    /// The reverse: the main window's presentation is unsaved and the other window's clean.
    #[test]
    fn quit_asks_in_the_main_window_when_its_presentation_is_the_unsaved_one() {
        let (mut h, [a, b]) = main_and_other([true, false]);
        press_quit(&mut h);
        assert_eq!(quit_state(&mut h), (vec![a, b], vec![a], vec![b]), "A asks in the main window");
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
