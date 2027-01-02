//! The browser shell: platform services, the embedding page, and the eframe web runner.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use craft::automation::control::ControlChannel;
use craft::host::target::ShellInfo;
use craft::host::{AppInfo, Host, Wake};
use craft::platform::browser_files::BrowserFiles;
use craft::platform::open::{DroppedFile, FileIntake, IntakeSender};
use craft::settings::Location;
use craft::ui::runtime::InstallSpec;
use craft::ui::runtime::env::SystemReader;
use craft::web_host::{Mode, link::role_token};
use craft::window::policy::Frame;
use craft::window::system::SystemWindows;
use deckcraft_ui_egui::{Platform, SlideApp};
use wasm_bindgen::JsCast as _;

const CANVAS_ID: &str = "deckcraft_canvas";
const LOADING_ID: &str = "deckcraft_loading";

const LOGIC_EVENT: &str = "deckcraft:logic";

thread_local! {
    static LOGIC_QUEUED: Cell<bool> = const { Cell::new(false) };
    static LOGIC_RUNNING: Cell<bool> = const { Cell::new(false) };
}

fn hidden() -> bool {
    web_sys::window().and_then(|window| window.document()).is_some_and(|document| document.hidden())
}

/// Actual page/file arrivals wake logic independently of the throttled audience timer.
/// A single microtask coalesces arrivals and cannot reenter a borrowed runner or context.
pub(crate) fn request_logic() {
    if !hidden() || LOGIC_QUEUED.replace(true) {
        return;
    }
    wasm_bindgen_futures::spawn_local(async {
        LOGIC_QUEUED.set(false);
        let Some(window) = web_sys::window() else { return };
        if let Err(error) = web_sys::Event::new(LOGIC_EVENT).and_then(|event| window.dispatch_event(&event)) {
            log::error!("couldn't dispatch browser work: {error:?}");
        }
    });
}

/// Start the browser shell: install logging, locate the canvas, launch the eframe runner,
/// build the sample or blank deck, and replace the loading element when launch finishes.
pub fn start() {
    eframe::WebLogger::init(log::LevelFilter::Info).ok();
    craft::font_catalog::app::start(craft::font_catalog::app::AppFonts { store_poll: None, ..Default::default() });
    wasm_bindgen_futures::spawn_local(async {
        let Some(document) = web_sys::window().and_then(|w| w.document()) else {
            log::error!("no document");
            return;
        };
        let canvas = document.get_element_by_id(CANVAS_ID).and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok());
        // Host modes (`craft-web-host`): `?host=parent`, a same-origin page framing DeckCraft,
        // opens presentations in it and stores what it saves (`host`); `data-host="page"` on the
        // canvas opts a page in that runs DeckCraft in its own document. The presenter popup is
        // never the framed page.
        let hash = web_sys::window().and_then(|window| window.location().hash().ok()).unwrap_or_default();
        let hosted = role_token(&hash).is_none();
        // Connected before the canvas check, so a page that hosts DeckCraft hears of a missing
        // canvas. `Host::connect` reads `data-host` from the element it is given; without a canvas,
        // the document's root stands in (a `?host=parent` page needs no attribute).
        let host_element = canvas.as_ref().map(|c| -> web_sys::Element { c.clone().into() }).or_else(|| document.document_element());
        let bridge = if hosted { host_element.as_ref().and_then(crate::host::Bridge::detect) } else { None };
        let Some(canvas) = canvas else {
            log::error!("missing <canvas id=\"{CANVAS_ID}\">");
            if let Some(bridge) = &bridge {
                bridge.post_failed(&format!("missing <canvas id=\"{CANVAS_ID}\">"));
            }
            return;
        };
        if hosted && bridge.is_none() && query_param("host").as_deref() == Some("parent") {
            log::warn!("?host=parent needs a framing page on the same origin; saves download instead");
        }
        if hosted && bridge.is_none() && query_param("host_origin").is_some() {
            log::warn!("?host_origin= is not supported by this build's host bridge (same-origin parents only); saves download instead");
        }
        let presenter_disabled =
            bridge.is_some() && Mode::detect(&query(), None) == Some(Mode::Parent) && query_param("presenter").as_deref() == Some("false");
        let app_bridge = bridge.clone();
        let hide_about_community_link = query_flag("embedded");
        let mut options = eframe::WebOptions::default();
        if query_has("webgl")
            && let eframe::egui_wgpu::WgpuSetup::CreateNew(create) = &mut options.wgpu_options.wgpu_setup
        {
            create.instance_descriptor.backends = eframe::wgpu::Backends::GL;
        }
        let alive = Arc::new(AtomicBool::new(true));
        let app_alive = alive.clone();
        let runner = eframe::WebRunner::new();
        let result = runner
            .start(
                canvas,
                options,
                Box::new(move |cc| {
                    if let Some(rs) = &cc.wgpu_render_state {
                        log::info!("deckcraft-web {}: wgpu backend {:?}", env!("CARGO_PKG_VERSION"), rs.adapter.get_info().backend);
                    }
                    let shell_info = ShellInfo::default();
                    let repaint = cc.egui_ctx.clone();
                    let install = InstallSpec::new(shell_info, Arc::new(SystemWindows))
                        .system(SystemReader::start(move || repaint.request_repaint()))
                        .app_id(deckcraft_ui_egui::os_window::app_id());
                    if role_token(&hash).is_some() {
                        let presenter = crate::presenter::PopupApp::new(&cc.egui_ctx, install).map_err(std::io::Error::other)?;
                        return Ok(Box::new(presenter) as Box<dyn eframe::App>);
                    }
                    let wake = cc.egui_ctx.clone();
                    let files = BrowserFiles::new(move || {
                        wake.request_repaint();
                        request_logic();
                    });
                    let files = if app_bridge.is_some() { files.page_saves(crate::host::page_save) } else { files };
                    let host = Host::builder(AppInfo { id: "deckcraft", name: "DeckCraft", version: env!("CARGO_PKG_VERSION") })
                        .files(Arc::new(files))
                        .i18n(deckcraft_ui_egui::i18n::host_i18n())
                        .build();
                    let wake = cc.egui_ctx.clone();
                    let (intake, drops) = FileIntake::new(Wake::new(move || {
                        wake.request_repaint();
                        request_logic();
                    }));
                    let (requests, replies) = crate::api::install(cc.egui_ctx.clone());
                    let platform = Platform {
                        install,
                        host,
                        settings: Location::Memory,
                        intake: Some(intake),
                        audio_out: None,
                        control: Some(ControlChannel::new(requests)),
                        frame: Frame::Native,
                        at_exit: None,
                    };
                    if let Some(bridge) = &app_bridge {
                        bridge.listen(cc.egui_ctx.clone());
                    }
                    let mut app = SlideApp::new(&cc.egui_ctx, platform).map_err(|error| std::io::Error::other(error.to_string()))?;
                    app.services.presenter = if presenter_disabled {
                        app.disable_presenter_view();
                        None
                    } else {
                        crate::presenter::opener(&cc.egui_ctx)
                    };
                    if hide_about_community_link {
                        app.hide_about_community_link();
                    }
                    // In host mode the parent sends the presentation to edit; no sample meanwhile.
                    if app_bridge.is_some() {
                        if let Err(e) = app.start_for_host() {
                            log::error!("new presentation: {e}");
                        }
                    } else if !query_has("blank") {
                        if let Err(e) = deckcraft_engine::sample::open_sample(&mut app.session) {
                            log::error!("sample deck: {e}");
                        }
                    } else if let Err(e) = app.run("file.new", serde_json::json!({})) {
                        log::error!("new presentation: {e}");
                    }
                    if query_has("show") {
                        app.start_show(0, false);
                    }
                    if app_bridge.is_some()
                        && let Some(author) = query_param("author")
                    {
                        crate::host::Bridge::set_author(&mut app, &author);
                    }
                    let observing = app_alive.clone();
                    cc.egui_ctx.set_repaint_observer(move |info| {
                        // Observe rather than replace eframe's repaint callback. File/job
                        // completions use this same path. Requests made by the logic pass
                        // itself must not turn into a continuously spinning microtask loop.
                        if observing.load(Ordering::Relaxed) && info.delay.is_zero() && !LOGIC_RUNNING.get() && hidden() {
                            request_logic();
                        }
                    });
                    Ok(Box::new(WebShell { app, bridge: app_bridge, drops, replies, alive: app_alive }))
                }),
            )
            .await;
        let result = result.and_then(|()| {
            // The runner owns this callback and removes it on destroy or panic. No synthetic
            // visibility or input: AppRunner takes real raw input and selects its logic-only path.
            let window = web_sys::window().ok_or_else(|| wasm_bindgen::JsValue::from_str("no window"))?;
            let listening = alive.clone();
            runner.add_event_listener::<web_sys::Event>(window.as_ref(), LOGIC_EVENT, move |_, runner| {
                if listening.load(Ordering::Relaxed) && hidden() {
                    LOGIC_RUNNING.set(true);
                    runner.logic();
                    LOGIC_RUNNING.set(false);
                }
            })
        });
        if result.is_err() {
            alive.store(false, Ordering::Relaxed);
            runner.destroy();
        }
        // Ready only once the runner is up: starting can still fail after the app is made.
        if let Some(bridge) = &bridge {
            match &result {
                Ok(()) => bridge.post_ready(),
                Err(e) => bridge.post_failed(&format!("{e:?}")),
            }
        }
        if let Some(el) = document.get_element_by_id(LOADING_ID) {
            match result {
                Ok(()) => el.remove(),
                Err(e) => {
                    el.set_text_content(None);
                    for text in [format!("DeckCraft failed to start: {e:?}"), "A browser with WebGPU or WebGL2 is required.".to_owned()] {
                        match document.create_element("p") {
                            Ok(paragraph) => {
                                paragraph.set_text_content(Some(&text));
                                if let Err(error) = el.append_child(&paragraph) {
                                    log::error!("couldn't display startup failure: {error:?}");
                                }
                            }
                            Err(error) => log::error!("couldn't display startup failure: {error:?}"),
                        }
                    }
                }
            }
        }
    });
}

fn query() -> String {
    web_sys::window().and_then(|w| w.location().search().ok()).unwrap_or_default()
}

fn query_param(key: &str) -> Option<String> {
    web_sys::UrlSearchParams::new_with_str(&query()).ok()?.get(key)
}

/// Whether the URL has the flag `key` (`?show`, `&blank=1`). A whole parameter, never a substring:
/// `?author=` is free text.
fn query_has(key: &str) -> bool {
    web_sys::UrlSearchParams::new_with_str(&query()).is_ok_and(|q| q.has(key))
}

/// PdfCraft-compatible flag: present values are enabled except exact `0` and lowercase `false`.
fn query_flag(key: &str) -> bool {
    query_flag_in(&query(), key)
}

fn query_flag_in(search: &str, key: &str) -> bool {
    web_sys::UrlSearchParams::new_with_str(search).is_ok_and(|q| {
        let first_value = q.has(key).then(|| q.get(key)).flatten();
        crate::query_flag::first_value_enables(first_value.as_deref())
    })
}

/// Opens the embedding page's files before app logic and reports dirtiness afterwards.
struct WebShell {
    app: SlideApp,
    /// The parent page that keeps the files (`?host=parent`).
    bridge: Option<crate::host::Bridge>,
    /// Feeds the files dropped on the canvas into the app's intake once the browser has read them.
    drops: IntakeSender,
    /// Dropped after the application, waking calls whose reply senders were torn down with it.
    replies: crate::api::Replies,
    /// Invalidates the repaint observer when the runner drops this application.
    alive: Arc<AtomicBool>,
}

impl Drop for WebShell {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

impl eframe::App for WebShell {
    /// Delegate one eframe logic pass to the wrapped application: first the page's save
    /// confirmations and the files it sent are applied, then the app runs, then unsaved changes are
    /// reported to the page.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(bridge) = &self.bridge {
            bridge.sync_saves(&mut self.app, ctx);
            bridge.open_files(&mut self.app);
        }
        self.app.logic(ctx);
        if let Some(bridge) = &self.bridge {
            bridge.report_dirty(&self.app);
        }
        if self.app.show.is_none()
            && let Some(host) = self.app.services.presenter.as_mut()
        {
            host.close();
        }
        self.replies.notify();
    }

    /// Delegate only this pass's input to the app's framework hooks. Browsers read dropped files
    /// only asynchronously: this pass's drops are taken here and reach the app's intake, in drop
    /// order, once read. A file that cannot be read arrives without bytes, which the app reports.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let dropped = std::mem::take(&mut raw.dropped_files);
        if !dropped.is_empty() {
            let drops = self.drops.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let mut files = Vec::with_capacity(dropped.len());
                for file in dropped {
                    let name = file.path().file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                    let bytes = match file.bytes_async().await {
                        Ok(bytes) => Some(bytes.into()),
                        Err(error) => {
                            log::error!("couldn't read dropped file {name}: {error}");
                            None
                        }
                    };
                    files.push(DroppedFile { path: None, name, bytes });
                }
                drops.dropped(files);
            });
        }
        self.app.raw_input_hook(ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.ui(ui);
    }
}

#[cfg(test)]
mod wasm_smoke_tests {
    use deckcraft_engine::Session;

    wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

    /// Remove the test's installed global even when a check returns an error.
    struct InstalledApi;

    impl Drop for InstalledApi {
        fn drop(&mut self) {
            let _ = js_sys::Reflect::delete_property(&js_sys::global(), &wasm_bindgen::JsValue::from_str("deckcraft"));
        }
    }

    async fn exercise_browser_command_errors() -> Result<(), wasm_bindgen::JsValue> {
        use craft::automation::control::{ControlChannel, result_reply};
        use wasm_bindgen::{JsCast as _, JsValue};
        use wasm_bindgen_futures::JsFuture;

        let global = js_sys::global();
        let name = JsValue::from_str("deckcraft");
        if js_sys::Reflect::has(&global, &name)? {
            return Err(JsValue::from_str("window.deckcraft already exists"));
        }
        let (requests, replies) = super::super::api::install(egui::Context::default());
        let _installed = InstalledApi;
        let mut channel = ControlChannel::new(requests);
        let api = js_sys::Reflect::get(&global, &name)?;
        let execute = js_sys::Reflect::get(&api, &JsValue::from_str("execute"))?.dyn_into::<js_sys::Function>()?;
        let mut session = Session::new();
        for (command, params, succeeds) in [
            ("file.new", serde_json::json!({}), true),
            ("font.add", serde_json::json!({"data": "AAAA"}), false),
            ("shape.insert", serde_json::json!({"preset": "not-a-shape"}), false),
            ("shape.insert", serde_json::json!({"preset": "rect", "rect": [0, 0, 10, 10]}), true),
        ] {
            let params = js_sys::JSON::parse(&params.to_string())?;
            let promise = execute.call2(&api, &JsValue::from_str(command), &params)?.dyn_into::<js_sys::Promise>()?;
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED)).await?;
            let request = channel.next_request().ok_or_else(|| JsValue::from_str("execute did not queue a request"))?;
            let command = request.params.get("command").and_then(serde_json::Value::as_str).ok_or_else(|| JsValue::from_str("missing command"))?;
            let params = request.params.get("params").ok_or_else(|| JsValue::from_str("missing params"))?;
            let result = session.execute(command, params).map_err(|error| error.to_string());
            request.reply.send(result_reply(result)).map_err(|_| JsValue::from_str("browser reply receiver dropped"))?;
            replies.notify();
            if JsFuture::from(promise).await.is_ok() != succeeds {
                return Err(JsValue::from_str("malformed command did not reject or the session stopped accepting valid commands"));
            }
        }
        Ok(())
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn malformed_commands_return_errors_and_the_session_remains_usable() {
        let result = exercise_browser_command_errors().await;
        assert!(result.is_ok(), "browser command recovery failed: {result:?}");
    }

    async fn exercise_browser_reply_notification() -> Result<(), wasm_bindgen::JsValue> {
        use std::cell::Cell;
        use std::rc::Rc;

        use craft::automation::control::{ControlChannel, result_reply};
        use wasm_bindgen::{JsCast as _, JsValue, closure::Closure};
        use wasm_bindgen_futures::JsFuture;

        let global = js_sys::global();
        let name = JsValue::from_str("deckcraft");
        if js_sys::Reflect::has(&global, &name)? {
            return Err(JsValue::from_str("window.deckcraft already exists"));
        }
        let (requests, replies) = super::super::api::install(egui::Context::default());
        let _installed = InstalledApi;
        let mut channel = ControlChannel::new(requests);
        let api = js_sys::Reflect::get(&global, &name)?;
        let execute = js_sys::Reflect::get(&api, &JsValue::from_str("execute"))?.dyn_into::<js_sys::Function>()?;
        let params = js_sys::JSON::parse("{}")?;
        let promise = execute.call2(&api, &JsValue::from_str("file.new"), &params)?.dyn_into::<js_sys::Promise>()?;
        // Compare event ordering, not a chosen delay or number of microtasks: the reply
        // must settle before the next timer turn, even when page timers are throttled.
        let timer_fired = Rc::new(Cell::new(false));
        let fired = timer_fired.clone();
        let callback = Closure::once(move || fired.set(true));
        let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
        let timer = window.set_timeout_with_callback_and_timeout_and_arguments_0(callback.as_ref().unchecked_ref(), 0)?;
        let response = async {
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED)).await?;
            let request = channel.next_request().ok_or_else(|| JsValue::from_str("execute did not queue a request"))?;
            let command = request.params.get("command").and_then(serde_json::Value::as_str).ok_or_else(|| JsValue::from_str("missing command"))?;
            let params = request.params.get("params").ok_or_else(|| JsValue::from_str("missing params"))?;
            let result = Session::new().execute(command, params).map_err(|error| error.to_string());
            request.reply.send(result_reply(result)).map_err(|_| JsValue::from_str("browser reply receiver dropped"))?;
            replies.notify();
            JsFuture::from(promise).await
        }
        .await;
        window.clear_timeout_with_handle(timer);
        response?;
        if timer_fired.get() {
            return Err(JsValue::from_str("browser reply depended on a timer turn"));
        }
        Ok(())
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn browser_replies_settle_before_the_next_timer_turn() {
        let result = exercise_browser_reply_notification().await;
        assert!(result.is_ok(), "browser reply notification failed: {result:?}");
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn embedded_flag_matches_pdfcraft_query_semantics() {
        for (search, expected) in [
            ("", false),
            ("?other=1", false),
            ("?embedded", true),
            ("?embedded=", true),
            ("?embedded=0", false),
            ("?embedded=false", false),
            ("?embedded=1", true),
            ("?embedded=FALSE", true),
            ("?Embedded", false),
            ("?embedded=false&embedded=1", false),
            ("?embedded=1&embedded=false", true),
        ] {
            assert_eq!(super::query_flag_in(search, "embedded"), expected, "{search}");
        }
    }
}
