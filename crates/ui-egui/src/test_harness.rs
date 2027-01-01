use std::sync::Arc;

use crate::{Platform, Services, Session, SlideApp};

/// Builds the production window on its own context with isolated settings and file picks.
pub(crate) fn harness(session: Session, services: Services) -> egui_kittest::Harness<'static, SlideApp> {
    harness_with(session, services, egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0), |_| {})
}

/// A bare window for unit tests that only touch app state, with no eframe frame to render.
pub(crate) fn test_app(session: Session, services: Services) -> SlideApp {
    let ctx = egui::Context::default();
    app(&ctx, session, services, |_| {})
}

/// Builds a window on `ctx` with isolated settings and file picks, after `adjust` customises its
/// platform. The window's runtime, fonts and command registry are installed in that same context.
fn app(ctx: &egui::Context, mut session: Session, services: Services, adjust: impl FnOnce(&mut Platform)) -> SlideApp {
    let host =
        craft::host::Host::builder(craft::host::AppInfo { id: "deckcraft", name: crate::flavor::app_name(), version: crate::flavor::version() })
            .files(Arc::new(craft::host::ScriptedFiles::new()))
            .build();
    let clipboard = craft::platform::clipboard::Clipboard::new(craft::platform::clipboard::MemoryClipboard::default());
    let mut platform = Platform {
        install: craft::ui::runtime::InstallSpec::new(Default::default(), Arc::new(craft::window::system::SystemWindows))
            .app_id("deckcraft")
            .clipboard(clipboard),
        host,
        settings: craft::settings::Location::Memory,
        intake: None,
        audio_out: None,
        services,
        control: None,
        frame: craft::window::policy::Frame::Native,
        at_exit: None,
    };
    adjust(&mut platform);
    // SlideApp::new installs the platform's screen device on its initial session; the supplied
    // session replaces that one, so hand the device to it instead. An existing host on the
    // supplied session stays when the caller supplied no replacement.
    let screen_in = platform.services.screen_in.take();
    let mut app = SlideApp::new(ctx, platform).unwrap_or_else(|error| panic!("test window installation failed: {error}"));
    if screen_in.is_some() {
        session.set_screen_host(screen_in);
    }
    app.session = session;
    let generation = app.catalog.generation().wrapping_add(1);
    app.catalog = super::app::catalog::build(&app.session, generation).unwrap_or_else(|error| panic!("test command catalogue failed: {error}"));
    app
}

/// A kittest harness whose window was built on the harness's own context, so its fonts, runtime
/// and command registry are the ones the passes render with. `prepare` runs before the first pass.
pub(crate) fn state_harness(
    session: Session,
    services: Services,
    builder: egui_kittest::HarnessBuilder<SlideApp>,
    prepare: impl FnOnce(&mut SlideApp),
) -> egui_kittest::Harness<'static, SlideApp> {
    builder.build_eframe(move |cc| {
        let mut app = app(&cc.egui_ctx, session, services, |_| {});
        prepare(&mut app);
        app
    })
}

/// The production window with the trial's own frame body, for trials that wrap the window's pass
/// (inspection records, a discarded first pass). Derefs to the window.
pub(crate) struct Framed {
    app: SlideApp,
    frame: Box<dyn FnMut(&mut SlideApp, &mut egui::Ui)>,
}

impl std::ops::Deref for Framed {
    type Target = SlideApp;
    fn deref(&self) -> &SlideApp {
        &self.app
    }
}

impl std::ops::DerefMut for Framed {
    fn deref_mut(&mut self) -> &mut SlideApp {
        &mut self.app
    }
}

impl eframe::App for Framed {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        SlideApp::raw_input_hook(&mut self.app, ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        (self.frame)(&mut self.app, ui);
    }
}

/// Builds the production window on the harness's own context, running `frame` as each pass.
pub(crate) fn harness_framed(
    session: Session,
    services: Services,
    builder: egui_kittest::HarnessBuilder<Framed>,
    frame: impl FnMut(&mut SlideApp, &mut egui::Ui) + 'static,
) -> egui_kittest::Harness<'static, Framed> {
    builder.build_eframe(move |cc| Framed { app: window(cc, session, services, |_| {}), frame: Box::new(frame) })
}

/// Builds a harness for a test-prepared app, running the production input, logic and UI passes as
/// the window does.
pub(crate) fn harness_ui(
    session: Session,
    services: Services,
    builder: egui_kittest::HarnessBuilder<SlideApp>,
    adjust: impl FnOnce(&mut SlideApp),
) -> egui_kittest::Harness<'static, SlideApp> {
    builder.build_eframe(move |cc| {
        let mut app = window(cc, session, services, |_| {});
        adjust(&mut app);
        app
    })
}

/// Builds on the caller's size and clock, allowing shared file scripts or control services.
pub(crate) fn harness_with(
    session: Session,
    services: Services,
    builder: egui_kittest::HarnessBuilder<SlideApp>,
    adjust: impl FnOnce(&mut Platform),
) -> egui_kittest::Harness<'static, SlideApp> {
    builder.build_eframe(move |cc| window(cc, session, services, adjust))
}

fn window(cc: &mut eframe::CreationContext<'_>, session: Session, services: Services, adjust: impl FnOnce(&mut Platform)) -> SlideApp {
    app(&cc.egui_ctx, session, services, adjust)
}

impl eframe::App for SlideApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        SlideApp::raw_input_hook(self, ctx, raw);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        SlideApp::logic(self, ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        SlideApp::ui(self, ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_injected_screen_host_reaches_the_test_app_session() {
        let app = test_app(Session::with_new(), Services { screen_in: Some(Box::new(deckcraft_screen::NoScreen)), ..Default::default() });
        assert!(app.session.screen.host_installed(), "the injected screen host is installed on the test app's session");
    }

    #[test]
    fn default_services_keep_an_existing_screen_host() {
        let mut session = Session::with_new();
        session.set_screen_host(Some(Box::new(deckcraft_screen::NoScreen)));
        let app = test_app(session, Services::default());
        assert!(app.session.screen.host_installed(), "a supplied session keeps its host when no replacement service was supplied");
    }
}

/// The width in pixels of the widest raster image in a PDF, read from its image dictionaries.
pub(crate) fn widest_pdf_image(pdf: &[u8]) -> Option<u32> {
    const KEY: &[u8] = b"/Width ";
    pdf.windows(KEY.len())
        .enumerate()
        .filter(|(_, part)| *part == KEY)
        .filter_map(|(at, _)| {
            let digits: Vec<u8> = pdf[at + KEY.len()..].iter().copied().take_while(u8::is_ascii_digit).collect();
            std::str::from_utf8(&digits).ok()?.parse::<u32>().ok()
        })
        .max()
}
