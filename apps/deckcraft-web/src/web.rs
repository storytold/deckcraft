//! The browser shell: platform services, the embedding page, and the eframe web runner.

use std::sync::Arc;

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
        let result = eframe::WebRunner::new()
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
                    let files = BrowserFiles::new(move || wake.request_repaint());
                    let files = if app_bridge.is_some() { files.page_saves(crate::host::page_save) } else { files };
                    let host = Host::builder(AppInfo { id: "deckcraft", name: "DeckCraft", version: env!("CARGO_PKG_VERSION") })
                        .files(Arc::new(files))
                        .i18n(deckcraft_ui_egui::i18n::host_i18n())
                        .build();
                    let wake = cc.egui_ctx.clone();
                    let (intake, drops) = FileIntake::new(Wake::new(move || wake.request_repaint()));
                    let platform = Platform {
                        install,
                        host,
                        settings: Location::Memory,
                        intake: Some(intake),
                        audio_out: None,
                        control: Some(ControlChannel::new(crate::api::install(cc.egui_ctx.clone()))),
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
                    Ok(Box::new(WebShell { app, bridge: app_bridge, drops, page_title: String::new() }))
                }),
            )
            .await;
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
    /// The page title last set (`document.title`), so it is written only when it changes.
    page_title: String,
    /// Feeds the files dropped on the canvas into the app's intake once the browser has read them.
    drops: IntakeSender,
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
        self.sync_page_title();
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
        self.sync_page_title();
    }
}

impl WebShell {
    /// eframe's web runner ignores `ViewportCommand::Title`: put the same window title on the
    /// page, which a host embedding it reads to tell which presentation a drop opened (#1058).
    /// After `logic` and after each UI pass, as the window title is, so an edit made in the pass
    /// marks the page title in that same pass.
    fn sync_page_title(&mut self) {
        let title = self.app.window_title();
        if title != self.page_title
            && let Some(doc) = web_sys::window().and_then(|w| w.document())
        {
            doc.set_title(&title);
            self.page_title = title;
        }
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

    async fn exercise_browser_commands() -> Result<(), wasm_bindgen::JsValue> {
        use craft::automation::control::{ControlChannel, result_reply};
        use wasm_bindgen::{JsCast as _, JsValue};
        use wasm_bindgen_futures::JsFuture;

        let global = js_sys::global();
        let name = JsValue::from_str("deckcraft");
        if js_sys::Reflect::has(&global, &name)? {
            return Err(JsValue::from_str("window.deckcraft already exists"));
        }
        let requests = super::super::api::install(egui::Context::default());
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
            let params_js = js_sys::JSON::parse(&params.to_string())?;
            let promise = execute.call2(&api, &JsValue::from_str(command), &params_js)?.dyn_into::<js_sys::Promise>()?;
            // The exported function schedules its request in a microtask. Check the real
            // queue before awaiting the promise so a missing dispatch cannot hang the test.
            JsFuture::from(js_sys::Promise::resolve(&JsValue::UNDEFINED)).await?;
            let request = channel.next_request().ok_or_else(|| JsValue::from_str("execute did not queue a request"))?;
            if request.method != "engine.execute" || request.params != serde_json::json!({"command": command, "params": params}) {
                return Err(JsValue::from_str("unexpected browser control request"));
            }
            let queued_command =
                request.params.get("command").and_then(serde_json::Value::as_str).ok_or_else(|| JsValue::from_str("missing queued command"))?;
            let queued_params = request.params.get("params").ok_or_else(|| JsValue::from_str("missing queued params"))?;
            let result = session.execute(queued_command, queued_params).map_err(|e| e.to_string());
            let reply = result_reply(result);
            let expected = reply.get("result").cloned();
            let error = reply.get("error").and_then(serde_json::Value::as_str).map(str::to_owned);
            if reply.get("ok").and_then(serde_json::Value::as_bool) != Some(succeeds) {
                return Err(JsValue::from_str("unexpected command outcome"));
            }
            request.reply.send(reply).map_err(|_| JsValue::from_str("browser reply receiver dropped"))?;
            match (JsFuture::from(promise).await, succeeds) {
                (Ok(value), true) => {
                    let actual = js_sys::JSON::stringify(&value)?.as_string().and_then(|s| serde_json::from_str(&s).ok());
                    if actual != expected {
                        return Err(JsValue::from_str("browser resolved with a different result"));
                    }
                }
                (Err(value), false) => {
                    let message = value.dyn_ref::<js_sys::Error>().map(|e| String::from(e.message()));
                    if message != error {
                        return Err(JsValue::from_str("browser rejected with a different error"));
                    }
                }
                _ => return Err(JsValue::from_str("unexpected browser promise outcome")),
            }
        }
        if channel.next_request().is_some() {
            return Err(JsValue::from_str("unexpected extra browser request"));
        }
        Ok(())
    }

    // Run in a real browser. Malformed commands must reject without stopping the
    // session, and a later valid command must still resolve.
    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn malformed_commands_return_errors_and_the_session_remains_usable() {
        let result = exercise_browser_commands().await;
        assert!(result.is_ok(), "browser execute smoke failed: {result:?}");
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
