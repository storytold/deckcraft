use craft::ui::runtime::windows::WindowHost;

use super::{InputTarget, SlideApp, show};

impl SlideApp {
    /// Reads the owners and layout that give a queued window coordinate its meaning.
    pub(crate) fn input_target(&self, ctx: &egui::Context) -> InputTarget {
        let bits = |value: f32| if value.is_finite() { value.to_bits() } else { 0 };
        let scroll = crate::ribbon::scroll_position(self, ctx).x;
        InputTarget {
            documents: self.session.documents().len(),
            active: self.session.active().map(|document| document.uid),
            slide: self.session.active().map(|document| document.selection.slide),
            view: self.ui.view,
            zoom: self.ui.zoom.map(bits),
            canvas: self.canvas_rect().map(|rect| [bits(rect.min.x), bits(rect.min.y), bits(rect.max.x), bits(rect.max.y)]),
            canvas_scale: bits(self.canvas_scale()),
            dialog: crate::dialogs::top_dialog(ctx),
            palette_open: self.palette_open,
            palette_state: self.palette_open.then(|| egui::Id::unique(("palette", &self.palette_state.query, self.palette_state.selected))),
            backstage: self.backstage.as_ref().map(|backstage| egui::Id::unique(("backstage", backstage.page.id()))),
            ribbon_tab: egui::Id::unique(("ribbon-tab", self.ui.tab.as_str())),
            ribbon_collapsed: self.ui.ribbon_collapsed,
            ribbon_scroll: if scroll.is_finite() { scroll.to_bits() } else { 0 },
            show: self.show.as_ref().map(show::Show::input_state),
            opening: self.opening.as_ref().map(|opening| opening.key),
            language: crate::i18n::Lang::from_pref(&self.ui.language).code(),
        }
    }

    /// Records the target at admission, before the window host delivers any injected step.
    pub(crate) fn note_injected(&mut self, ctx: &egui::Context) {
        self.injected_target = Some(self.input_target(ctx));
    }

    /// Withdraws stale steps through the host; no input is copied or replayed on a rerun.
    /// Each pass compares its current owners, including a modal opened by the preceding pass.
    /// The host keeps the rest of the request whose step already ran, so a key whose press
    /// ended the show still gets its release; the control channel fails a waiter only for a
    /// step the host withdrew before it ran.
    pub(crate) fn withdraw_if_retargeted(&mut self, ctx: &egui::Context) {
        let host = WindowHost::of(ctx);
        if host.injected_idle() {
            self.injected_target = None;
            return;
        }
        if self.injected_target.is_some_and(|target| target != self.input_target(ctx)) {
            host.withdraw_injected(host.current());
            self.injected_target = None;
        }
    }
}
