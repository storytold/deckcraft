//! The app's control method table, shared by transports, agents and tests.
//!
//! Engine edits use `engine.execute`, `engine.key` and `engine.text` (also `ui.text`). Window input uses
//! `craft::automation::synthetic`: `ui.drag`, or `ui.click {hold: true}`, `ui.move`, then `ui.release`,
//! form a drag. Input replies wait for the window host to consume its steps.
//! `app.focusWindow` raises the OS window; `ui.focus` targets a named control.
//! Screenshots resolve the app's window names before entering the library's capture queue.
//! See `docs/control-protocol.md` for the methods and reply shapes.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use craft::automation::control::{ControlChannel, ControlRequest, Reply};
use craft::automation::screenshot::{DocumentId, Finished, ScreenshotParams};
use craft::ui::runtime::windows::{WindowAction, WindowHost};
use deckcraft_engine::{Mods, PointerEvent, Selection};
use serde_json::{Value, json};

use crate::SlideApp;

static CAPTURE_SERIAL: AtomicU64 = AtomicU64::new(0);

fn ok(value: Value) -> Reply {
    Reply::from_result(Ok(value))
}

fn err(error: impl std::fmt::Display) -> Reply {
    Reply::from_result(Err(error.to_string()))
}

fn wrap(result: Result<Value, String>) -> Reply {
    Reply::from_result(result)
}

/// Engine and app commands with their default shortcut display text.
pub fn all_commands(app: &SlideApp) -> Value {
    let mut v: Vec<Value> = app.session.commands().into_iter().map(|c| serde_json::to_value(c).unwrap_or_default()).collect();
    for row in crate::app::catalog::UI_COMMANDS {
        let shortcut = app
            .catalog
            .defs()
            .iter()
            .filter(|def| def.command.id == row.id)
            .find_map(|def| def.defaults.first().map(|binding| binding.text(&def.scope)))
            .unwrap_or_default();
        v.push(json!({"id": row.id, "label": row.label, "shortcut": shortcut, "params": row.params, "enabled": true, "ui": true}));
    }
    Value::Array(v)
}

/// The current app state, with dialog and show facts read from their authorities.
pub fn inspect(app: &SlideApp, ctx: &egui::Context) -> Value {
    let r = ctx.content_rect();
    json!({
        "ui": serde_json::to_value(&app.ui).unwrap_or_default(),
        "tool": serde_json::to_value(&app.session.tool.kind).unwrap_or_default(),
        "window": [r.width(), r.height()],
        "canvasRect": app.canvas_rect().map(|c| json!([c.left(), c.top(), c.width(), c.height()])),
        "slideRect": app.slide_rect().map(|c| json!([c.left(), c.top(), c.width(), c.height()])),
        "canvasScale": app.canvas_scale(),
        "dialogs": crate::dialogs::inspect(ctx),
        "palette": app.palette_open,
        "opening": app.opening.as_ref().map(|opening| &opening.path),
        "mediaFrames": media_frames(app),
        "home": app.backstage_open(),
        "backstage": app.backstage.as_ref().map(|b| b.page.id()),
        "showing": app.show.as_ref().map(|s| {
            let (n, aspect) = app.session.active().map(|d| {
                let h = d.doc.slide_size.height.max(1.0) as f32;
                (d.doc.slides.len(), d.doc.slide_size.width as f32 / h)
            }).unwrap_or((0, 16.0 / 9.0));
            let now = ctx.input(|i| i.time);
            // PLAN: assumed Show::showing_value(&self, &egui::Context, usize, f32, egui::Rect, f64) -> Value (show-w4)
            s.showing_value(ctx, n, aspect, ctx.content_rect(), now)
        }),
        "animPreview": app.anim_preview_report().map(|(slide, time, duration)| json!({"slide": slide, "time": time, "duration": duration})),
        "documents": app.session.documents().iter().map(|d| json!({"title": d.title(), "dirty": d.is_dirty(), "path": d.path})).collect::<Vec<_>>(),
        "status": app.status.as_ref().map(|s| s.0.clone()),
        "perf": {"frameMs": app.perf.frame_ms, "renderMs": app.perf.render_ms},
    })
}

fn f(p: &Value, k: &str) -> Option<f32> {
    p.get(k).and_then(Value::as_f64).map(|v| v as f32)
}

/// Dispatch one decoded control request and return an outcome for its caller to reply with.
pub fn handle(app: &mut SlideApp, ctx: &egui::Context, req: &ControlRequest) -> Reply {
    let host = WindowHost::of(ctx);
    let method = req.method.as_str();
    if let Some(result) = crate::dialogs::control(app, ctx, method, &req.params) {
        return wrap(result);
    }
    if let Some(reply) = window_input(app, ctx, &host, method, &req.params) {
        return reply;
    }
    let p = &req.params;
    let s = |k: &str| p.get(k).and_then(Value::as_str);
    match req.method.as_str() {
        "engine.execute" | "ui.menu.invoke" | "command" => run_control_command(app, p),
        "engine.commands" => ok(all_commands(app)),
        "document.inspect" => wrap(app.run("document.inspect", json!({}))),
        "ui.inspect" => ok(inspect(app, ctx)),
        "ui.pointer" => {
            let Some(events) = p.get("events").and_then(Value::as_array) else { return err("missing `events`") };
            let base = p.get("mods").map(mods_from).unwrap_or_default();
            let mut last = Value::Null;
            for e in events {
                let kind = e.get("kind").and_then(Value::as_str).unwrap_or("");
                let Some(kind) = deckcraft_mcp_kind(kind) else { return err(format!("unknown pointer kind `{kind}`")) };
                let (Some(x), Some(y)) = (e.get("x").and_then(Value::as_f64), e.get("y").and_then(Value::as_f64)) else {
                    return err("pointer events need x and y");
                };
                let mods = e.get("mods").map(mods_from).unwrap_or(base);
                let pressure = e.get("pressure").and_then(Value::as_f64).map(|v| v as f32);
                match app.session.pointer(PointerEvent { kind, x, y, mods, tol: (4.0 / app.canvas_scale().max(0.05)) as f64, pressure }) {
                    Ok(v) => last = v,
                    Err(e) => return err(e),
                }
            }
            ok(json!({"result": last, "selection": app.session.active().map(|d| serde_json::to_value(&d.selection).unwrap_or_default())}))
        }
        "engine.key" => {
            let Some(key) = s("key") else { return err("missing `key`") };
            if app.anim_preview_active() && app.show.is_none() && matches!(key.to_ascii_lowercase().as_str(), "escape" | "esc") {
                app.stop_anim_preview();
                return ok(json!({"preview": false}));
            }
            if app.show.as_ref().is_some_and(|show| !show.ended) {
                let params = json!({"key": key});
                if let Some(result) = craft::automation::synthetic::input_method("ui.key", &params, &host, egui::ViewportId::ROOT, &|_, _| None) {
                    return match result {
                        Ok(()) => {
                            app.note_injected(ctx);
                            Reply::AfterInput
                        }
                        Err(error) => err(error),
                    };
                }
            }
            wrap(app.session.key(key, mods_from(p)).map_err(|e| e.to_string()))
        }
        "engine.text" | "ui.text" => {
            let Some(text) = s("text") else { return err("missing `text`") };
            wrap(app.session.type_text(text).map_err(|e| e.to_string()))
        }
        "ui.tool.select" => {
            let Some(name) = s("tool") else { return err("missing `tool`") };
            let Some(kind) = tool_kind(name, s("preset")) else { return err(format!("unknown tool `{name}`")) };
            let mut params = serde_json::to_value(kind).unwrap_or_default();
            if let Some(preset) = s("preset") {
                params["preset"] = json!(preset);
            }
            wrap(app.run("tool.set", params))
        }
        "ui.set" => {
            if let Err(error) = set_state_hooks(app, p).and_then(|()| set_pane_and_mode_state(app, p)) {
                return err(error);
            }
            if let Some(t) = s("tab") {
                app.ui.tab = t.to_string();
                app.ui.ribbon_collapsed = false;
            }
            if let Some(pv) = p.get("pane") {
                app.ui.pane = pv.as_str().map(String::from);
            }
            if let Some(v) = s("view") {
                app.ui.view = match v {
                    "sorter" => crate::ViewMode::Sorter,
                    "outline" => crate::ViewMode::Outline,
                    "notesPage" => crate::ViewMode::NotesPage,
                    _ => crate::ViewMode::Normal,
                };
            }
            if let Some(z) = p.get("zoom") {
                app.ui.zoom = z
                    .as_f64()
                    .map(|v| v as f32)
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .map(|v| v.clamp(*crate::ZOOM_RANGE.start(), *crate::ZOOM_RANGE.end()));
            }
            if let Some(d) = p.get("dark").and_then(Value::as_bool) {
                let _ = app.run("view.dark", json!({"on": d}));
            }
            if let Some(n) = p.get("notes").and_then(Value::as_bool) {
                app.ui.notes = n;
            }
            if let Some(c) = p.get("ribbonCollapsed").and_then(Value::as_bool) {
                app.ui.ribbon_collapsed = c;
            }
            if let Some(ft) = s("formatTab") {
                app.ui.format_tab = ft.to_string();
            }
            ok(serde_json::to_value(&app.ui).unwrap_or_default())
        }
        "ui.accessTree" => {
            if p.as_object().is_none_or(|fields| !fields.is_empty()) {
                return err("ui.accessTree takes no parameters");
            }
            host.keep_access_trees();
            ctx.request_repaint();
            Reply::access_tree()
        }
        "ui.render" => {
            let Some(d) = app.session.active() else { return err("no presentation open") };
            let i = p.get("slide").and_then(Value::as_u64).map(|v| v as usize).unwrap_or(d.selection.slide);
            if i >= d.doc.slides.len() {
                return err(format!("no slide {i}"));
            }
            let (png, w, h) = deckcraft_engine::cmd::file::render_png(
                &d.doc,
                i,
                p.get("scale").and_then(Value::as_f64).unwrap_or(1.0),
                p.get("edit").and_then(Value::as_bool).unwrap_or(false),
            );
            match s("path") {
                Some(path) => match app.host.files().write(Path::new(path), &png, craft::host::WriteIntent::SaveAs) {
                    Ok(_) => ok(json!({"path": path, "width": w, "height": h})),
                    Err(e) => err(e),
                },
                None => ok(json!({"png": deckcraft_engine::cmd::base64_encode(&png), "width": w, "height": h, "slide": i})),
            }
        }
        "ui.resize" => {
            let (Some(w), Some(h)) = (f(p, "width"), f(p, "height")) else { return err("missing width/height") };
            if !host.act(egui::ViewportId::ROOT, WindowAction::SetInnerSize(egui::vec2(w, h))) {
                return err("this platform cannot resize the window");
            }
            ok(Value::Null)
        }
        "app.focusWindow" => {
            if !host.act(egui::ViewportId::ROOT, WindowAction::Focus) {
                return err("this platform cannot focus the window");
            }
            ok(Value::Null)
        }
        "show.start" => wrap(start_show(app, ctx, p)),
        "show.end" => {
            if app.remote_show_end_refused() {
                return err("a recording take is open; save or discard it locally before ending the show");
            }
            if let Some(mut show) = app.show.take() {
                let now = show.take_close_time();
                match crate::show::save_take(app, &mut show, now) {
                    crate::show::TakeSave::Saved => {
                        show.record_view.finish_capture();
                        show.record = false;
                        show.rehearse = false;
                    }
                    crate::show::TakeSave::Discarded => {
                        show.record_view.finish_capture();
                        show.record = false;
                        show.rehearse = false;
                        app.show = Some(show);
                        return err("the recording was discarded: the slides changed during the take");
                    }
                    crate::show::TakeSave::Failed => {
                        show.record_view.captured = true;
                        show.stop_take_capture(now);
                        app.show = Some(show);
                        return err("the recording could not be saved; the take is still open");
                    }
                }
                app.show = Some(show);
            }
            if app.show.is_some() {
                host.inject_key(egui::ViewportId::ROOT, craft::keymap::Key::Escape, craft::keymap::Mods::default(), false);
                app.note_injected(ctx);
                return Reply::AfterInput;
            }
            ok(Value::Null)
        }
        "ui.show.hold" => wrap(hold_show(app, p)),
        "app.open" => wrap(open_request(app, p)),
        "ui.notify" => {
            let Some(text) = s("text") else { return err("missing `text`") };
            match p.get("kind") {
                None => app.notify(text),
                Some(Value::String(kind)) if kind == "toast" => app.notify(text),
                Some(Value::String(kind)) if kind == "status" => app.set_status(text),
                _ => return err("`kind` must be toast or status"),
            }
            ctx.request_repaint();
            ok(Value::Null)
        }
        "ui.eyedropper" => {
            let target = match s("mode") {
                Some("menu") => crate::eyedropper::Target::Menu("control".into()),
                Some("transparent") => crate::eyedropper::Target::TransparentColor,
                _ => return err("`mode` must be menu or transparent"),
            };
            if app.session.active().is_none() {
                return err("the Eyedropper needs an open presentation");
            }
            crate::eyedropper::arm(app, target);
            ok(json!({"armed": true}))
        }
        "ui.animPreview" => {
            let time = match optional_time(p, "time") {
                Ok(time) => time,
                Err(error) => return err(error),
            };
            wrap(app.hold_anim_preview(time))
        }
        "app.reuseSlidesDialog" => {
            if s("path").is_none() {
                return err("missing `path`");
            }
            wrap(app.run("app.reuseSlidesDialog", p.clone()))
        }
        #[cfg(not(target_arch = "wasm32"))]
        "ui.update.offer" => {
            let Some(tag) = s("tag") else { return err("missing `tag`") };
            wrap(crate::updates_ui::offer(app, tag).map(|()| Value::Null))
        }
        "ui.prefs" => wrap(set_prefs(app, p)),
        #[cfg(not(target_arch = "wasm32"))]
        "app.agents" => wrap(crate::agents::command(app, p)),
        #[cfg(target_arch = "wasm32")]
        "app.agents" => err("agents in the open window need the desktop app"),
        "ui.iconSheet" => wrap(icon_sheet(app, ctx, p)),
        "ui.contextMenu" => wrap(open_context_menu(app, ctx, p)),
        "ui.paneState" => wrap(set_pane_state(app, ctx, p)),
        "app.save" | "app.export" => {
            let command = if req.method.as_str() == "app.save" { "file.save" } else { "file.export" };
            let mut params = p.clone();
            normalize_export_format(command, &mut params);
            if let Err(message) = check_serializing_write_paths(app, command, &params) {
                return err(message);
            }
            if let Err(message) = prepare_serializing_request(app, command, &params) {
                return err(message);
            }
            wrap(app.run(command, params))
        }
        "app.quit" => {
            // A description typed into the Alt Text pane is written before the quit saves.
            crate::panels::flush_alt_text(app);
            if p.get("save").and_then(Value::as_bool) == Some(true) {
                // Save-and-quit commits a staged take into its deck before the document snapshots
                // are written; establish write authority for the owning deck before releasing it.
                if let Err(message) = check_quit_staged_take(app) {
                    return err(message);
                }
                // A discarded or failed take stops the quit and reports the reason.
                if app.show.as_ref().is_some_and(|show| show.has_unsaved_take()) {
                    match app.commit_open_take() {
                        crate::show::TakeSave::Saved => {}
                        crate::show::TakeSave::Discarded => {
                            return err("the recording was discarded: the slides changed during the take");
                        }
                        crate::show::TakeSave::Failed => {
                            return err("the recording could not be saved; the take is still open");
                        }
                    }
                }
                if !app.save_all() {
                    return err("not every presentation could be saved");
                }
            }
            // An empty Quit guard records automation's decision to discard without a prompt.
            app.start_closing(craft::quit::CloseScope::Quit, Vec::new());
            app.authorize_quit_discard();
            if !app.quit_allowed() {
                return err("the closing guard has not finished");
            }
            if !host.act(egui::ViewportId::ROOT, WindowAction::Close) {
                return err("this platform cannot close the window");
            }
            ok(Value::Null)
        }
        other => err(format!("unknown method `{other}`")),
    }
}

/// The protocol's flat drag, `{x, y, toX, toY, coordinates?, page?}`, as the library's `{from, to}`: both points take
/// the one space. A request that already names `from` or `to`, or names no end point, is left as sent; a flat one
/// missing a coordinate is refused, as the protocol has always refused it.
fn flat_drag(params: &mut Value) -> Result<(), String> {
    let Some(fields) = params.as_object_mut() else {
        return Ok(());
    };
    if fields.contains_key("from") || fields.contains_key("to") || !(fields.contains_key("toX") || fields.contains_key("toY")) {
        return Ok(());
    }
    if let Some(missing) = ["x", "y", "toX", "toY"].into_iter().find(|key| !fields.contains_key(*key)) {
        return Err(format!("missing `{missing}`"));
    }
    let mut from = serde_json::Map::new();
    for key in ["coordinates", "page"] {
        if let Some(value) = fields.remove(key) {
            from.insert(key.to_owned(), value);
        }
    }
    let mut to = from.clone();
    for (side, x, y) in [(&mut from, "x", "y"), (&mut to, "toX", "toY")] {
        for (flat, key) in [(x, "x"), (y, "y")] {
            if let Some(value) = fields.remove(flat) {
                side.insert(key.to_owned(), value);
            }
        }
    }
    fields.insert("from".to_owned(), Value::Object(from));
    fields.insert("to".to_owned(), Value::Object(to));
    Ok(())
}

/// The input, accessibility, screenshot and window methods, answered for the window the request names.
/// `None` when `method` is not one of them, or no handler answered it.
fn window_input(app: &mut SlideApp, ctx: &egui::Context, host: &WindowHost, method: &str, request: &Value) -> Option<Reply> {
    if !matches!(
        method,
        "ui.click"
            | "ui.move"
            | "ui.drag"
            | "ui.release"
            | "ui.key"
            | "ui.type"
            | "ui.ime"
            | "ui.wheel"
            | "ui.focus"
            | "ui.drop"
            | "ui.capsLock"
            | "ui.find"
            | "ui.screenshot"
            | "ui.window"
    ) {
        return None;
    }
    let (viewport, mut params) = match window_target(app, ctx, request) {
        Ok(target) => target,
        Err(error) => return Some(err(error)),
    };
    // `active` is the protocol's older name for the preedit's converted segment.
    if method == "ui.ime"
        && let Some(active) = params.as_object_mut().and_then(|fields| fields.remove("active"))
    {
        params["cursor"] = active;
    }
    if method == "ui.drag"
        && let Err(error) = flat_drag(&mut params)
    {
        return Some(err(error));
    }
    if method == "ui.screenshot" {
        if app.camera.live_visible() {
            return Some(err("screenshots are unavailable while the camera preview is live"));
        }
        let params = match ScreenshotParams::from_params(&params) {
            Ok(params) => params,
            Err(error) => return Some(err(error)),
        };
        // The image is written passes later, with no agent folders in force: its destination is
        // checked now, against the folders this request runs under.
        if let Some(path) = &params.path
            && let Err(error) = deckcraft_engine::file_access::check_write(path)
        {
            return Some(err(error));
        }
        let Ok(token) = CAPTURE_SERIAL.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1)) else {
            return Some(err("screenshot token space exhausted"));
        };
        return Some(Reply::screenshot(token, params, viewport));
    }
    let map = |page: usize, point: egui::Pos2| {
        if viewport != egui::ViewportId::ROOT || app.show.is_some() || app.backstage.is_some() {
            return None;
        }
        let document = app.session.active()?;
        if document.selection.slide != page || app.canvas_rect().is_none() {
            return None;
        }
        Some(app.canvas_view.to_screen(craft::behavior::kurbo::Point::new(f64::from(point.x), f64::from(point.y))))
    };
    if let Some(result) = craft::automation::synthetic::input_method(method, &params, host, viewport, &map) {
        return Some(match result {
            Ok(()) => {
                app.note_injected(ctx);
                Reply::AfterInput
            }
            Err(error) => err(error),
        });
    }
    if let Some(result) = craft::automation::access::access_method(method, &params, host, viewport) {
        return Some(wrap(result));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(result) = craft::automation::window::window_method(host, viewport, method, &params) {
        return Some(wrap(result));
    }
    None
}

fn mods_from(p: &Value) -> Mods {
    let b = |n: &str| p.get(n).and_then(Value::as_bool).unwrap_or(false);
    Mods { shift: b("shift"), alt: b("alt"), cmd: b("cmd") || b("ctrl") }
}

fn deckcraft_mcp_kind(k: &str) -> Option<deckcraft_engine::PointerKind> {
    use deckcraft_engine::PointerKind::*;
    Some(match k {
        "down" => Down,
        "drag" => Drag,
        "up" => Up,
        "move" => Move,
        "doubleclick" | "dblclick" => DoubleClick,
        "tripleclick" => TripleClick,
        "contextclick" | "rightclick" => ContextClick,
        _ => return None,
    })
}

/// Resolves protocol tool names to the engine's tool representation.
pub fn tool_kind(name: &str, preset: Option<&str>) -> Option<deckcraft_engine::ToolKind> {
    use deckcraft_engine::ToolKind;
    Some(match name {
        "select" | "selection" => ToolKind::Select,
        "textBox" | "text" => ToolKind::TextBox,
        "shape" => ToolKind::Shape { preset: preset.unwrap_or("rect").into() },
        "pen" => ToolKind::Ink { mode: "pen".into(), color: deckcraft_color::Rgba::BLACK, width: 2.0 },
        "highlighter" => ToolKind::Ink { mode: "highlighter".into(), color: deckcraft_color::Rgba::rgb(255, 230, 0), width: 10.0 },
        "eraser" => ToolKind::Ink { mode: "eraser".into(), color: deckcraft_color::Rgba::BLACK, width: 2.0 },
        other if deckcraft_geom::preset::info(other).is_some() => ToolKind::Shape { preset: other.into() },
        other if deckcraft_engine::tools::is_freeform_tool(other) => ToolKind::Shape { preset: other.into() },
        _ => return None,
    })
}

/// The active-document generation, rather than its UID, distinguishes A→B→A.
pub(crate) fn document_id(app: &SlideApp) -> Option<DocumentId> {
    app.session.active().map(|document| DocumentId::new(app.session.active_generation(), document.revision))
}

/// Writes through the installed host while the library owns encoding and reply settlement.
pub(crate) fn finish_captures(app: &SlideApp, channel: &mut ControlChannel, mut finished: Vec<Finished>) {
    if app.camera.live_visible() {
        for item in &mut finished {
            if item.result.is_ok() {
                item.result = Err("screenshot cancelled: camera preview is live".into());
                item.path = None;
            }
        }
    }
    channel.finish_captures(finished, &mut |path, bytes| {
        app.host.files().write(Path::new(path), bytes, craft::host::WriteIntent::SaveAs).map(|_| ()).map_err(|error| error.to_string())
    });
}

fn window_target(app: &SlideApp, ctx: &egui::Context, params: &Value) -> Result<(egui::ViewportId, Value), String> {
    let mut params = params.as_object().cloned().ok_or("parameters must be an object")?;
    let viewport = match params.remove("window") {
        None => egui::ViewportId::ROOT,
        Some(Value::String(name)) => match name.as_str() {
            "docWindow" => app.doc_window.as_ref().and_then(|window| window.viewport),
            "presenter" => app.show.as_ref().and_then(|show| show.presenter_viewport),
            _ => return Err(format!("unknown window `{name}`")),
        }
        .ok_or_else(|| format!("window `{name}` is not open"))?,
        Some(_) => return Err("`window` must be text".into()),
    };
    if !WindowHost::of(ctx).is_open(viewport) {
        return Err("the requested window is closed".into());
    }
    Ok((viewport, Value::Object(params)))
}

fn media_frames(app: &SlideApp) -> Value {
    let Some(document) = app.session.active() else { return json!([]) };
    json!(
        crate::media::slide_media(&document.doc, document.selection.slide)
            .into_iter()
            .filter(|m| m.clip.video)
            .map(|m| json!({"id": m.id.0, "frame": app.media.texture_in(document.uid, m.id).is_some()}))
            .collect::<Vec<_>>()
    )
}

fn optional_time(params: &Value, key: &str) -> Result<Option<f64>, String> {
    match params.get(key) {
        None => Err(format!("missing `{key}`")),
        Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .filter(|time| time.is_finite() && *time >= 0.0)
            .map(Some)
            .ok_or_else(|| format!("`{key}` must be a non-negative number of seconds or null")),
    }
}

fn hold_show(app: &mut SlideApp, params: &Value) -> Result<Value, String> {
    let time = optional_time(params, "t")?;
    let show = app.show.as_mut().ok_or("no show is running")?;
    show.set_hold(time);
    Ok(json!({"t": time}))
}

fn run_control_command(app: &mut SlideApp, p: &Value) -> Reply {
    let Some(id) = p.get("command").or_else(|| p.get("id")).and_then(Value::as_str) else { return err("missing `command`") };
    let mut params = p.get("params").cloned().filter(|v| !v.is_null()).unwrap_or(json!({}));
    normalize_export_format(id, &mut params);
    if camera_preview_command_starts(id, &params) {
        return err("camera preview can only be enabled locally");
    }
    if id == "show.end" && app.remote_show_end_refused() {
        return err("a recording take is open; save or discard it locally before ending the show");
    }
    if matches!(id, "file.close" | "app.closePresentation")
        && let Some(uid) = app.session.active().map(|d| d.uid)
        && show_take_on_document(app, uid)
    {
        return err("a recording take is open; save or discard it locally before closing the presentation");
    }
    if alt_flush_command(id, &params) {
        crate::panels::flush_alt_text(app);
    }
    let owner_uid = app.show.as_ref().map(|show| show.doc_uid).filter(|uid| *uid != 0).or_else(|| app.session.active().map(|d| d.uid));
    let previous_revision = session_revision(app, owner_uid);
    if serializing_command(id, &params) {
        crate::panels::flush_alt_text(app);
        crate::show::record::flush_record_notes(app);
        let top_batch = id == "edit.batch";
        for target in serializing_targets(app, id, &params) {
            if let Some(message) = target.write_error {
                let owns_take = target.settle_take && target.uid.is_some_and(|uid| show_take_on_document(app, uid));
                if !top_batch || owns_take {
                    apply_show_provenance(app, false, owner_uid, previous_revision);
                    return err(message);
                }
                continue;
            }
            // A batch settles its own take inside `run` (after any undo prefix); only direct
            // commands need the preflight settlement here.
            if id != "edit.batch"
                && target.settle_take
                && let Err(message) = settle_before_command(app, &target)
            {
                apply_show_provenance(app, false, owner_uid, previous_revision);
                return err(message);
            }
        }
    }
    let starts_show = show_start_command(id, &params);
    let direct_show = id == "show.start" || id == "view.reading";
    let previous_instance = app.show_instance;
    // app.run drains queued StartShow requests, so queued-show provenance must be set first.
    app.next_show_from_control = starts_show && !direct_show;
    app.queued_start_error = None;
    let mut result = app.run(id, params);
    app.next_show_from_control = false;
    let created = starts_show && direct_show && app.show_instance != previous_instance;
    apply_show_provenance(app, created, owner_uid, previous_revision);
    let drain_error = if let Ok(Value::Object(map)) = &mut result {
        map.remove("drainError").and_then(|value| match value {
            Value::String(message) => Some(message),
            _ => None,
        })
    } else {
        None
    };
    if let Some(message) = drain_error {
        let detail = match &result {
            Ok(value) => value.to_string(),
            Err(error) => error.clone(),
        };
        return err(format!("{message} (command result: {detail})"));
    }
    if let Some(message) = app.queued_start_error.take() {
        let detail = match &result {
            Ok(value) => value.to_string(),
            Err(error) => error.clone(),
        };
        return err(format!("{message} (command result: {detail})"));
    }
    wrap(result)
}

pub(crate) struct SplitUndo {
    pub(crate) uid: u64,
    pub(crate) before: Arc<deckcraft_model::Presentation>,
    pub(crate) selection: Selection,
    pub(crate) vertex_kind: Option<(deckcraft_model::ShapeId, usize, usize, String)>,
    pub(crate) before_len: usize,
    pub(crate) before_undo: Vec<Arc<deckcraft_model::Presentation>>,
    pub(crate) prefix_changed: bool,
}

pub(crate) fn collapse_split_undo(app: &mut SlideApp, state: Option<SplitUndo>) {
    let Some(state) = state else { return };
    if state.prefix_changed {
        if !app.session.truncate_undo_after_doc(state.uid, &state.before) {
            app.session.retain_undo_known(state.uid, &state.before_undo);
            app.session.push_undo_state(state.uid, state.before, state.selection, state.vertex_kind, "Batch Edit");
        }
        return;
    }
    app.session.truncate_undo(state.uid, state.before_len);
    app.session.retain_undo_known(state.uid, &state.before_undo);
    let changed = app.session.documents().iter().find(|d| d.uid == state.uid).is_some_and(|d| !Arc::ptr_eq(&state.before, &d.doc));
    if changed {
        app.session.push_undo_state(state.uid, state.before, state.selection, state.vertex_kind, "Batch Edit");
    }
}

fn apply_show_provenance(app: &mut SlideApp, created: bool, owner_uid: Option<u64>, previous_revision: Option<u64>) {
    let edited = session_revision(app, owner_uid) != previous_revision;
    if (created || edited)
        && let Some(show) = app.show.as_mut()
    {
        show.agent_started = true;
    }
}

pub(crate) fn command_has_undo(command: &Value) -> bool {
    match command.get("id").and_then(Value::as_str) {
        Some("edit.undo" | "edit.redo") => true,
        Some("edit.batch") => command.get("params").and_then(batch_commands).is_some_and(|commands| commands.iter().any(command_has_undo)),
        _ => false,
    }
}

fn preview_command_changes_capture(params: &Value) -> bool {
    params.get("on").and_then(Value::as_bool) != Some(false) || params.get("device").is_some_and(|device| !device.is_null())
}

fn export_write_paths(params: &Value, path: &str, slides: usize) -> Vec<String> {
    let pth = std::path::Path::new(path);
    let ext = pth.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let format = params.get("format").and_then(Value::as_str).map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| ext.clone());
    let image = matches!(format.as_str(), "png" | "jpeg" | "jpg");
    let all = params.get("all").and_then(Value::as_bool).unwrap_or(false);
    let slide = params.get("slide").and_then(Value::as_u64);
    if !image || !all || slide.is_some() {
        return vec![path.to_string()];
    }
    if slides <= 1 {
        return vec![path.to_string()];
    }
    let stem = pth.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Slide".into());
    let ext = pth.extension().map(|s| s.to_string_lossy().to_string()).unwrap_or(format);
    (0..slides).map(|k| pth.with_file_name(format!("{stem}{}.{ext}", k + 1)).to_string_lossy().to_string()).collect()
}

fn export_is_image(params: &Value) -> bool {
    let path = params.get("path").and_then(Value::as_str).unwrap_or("");
    let ext = std::path::Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let format = params.get("format").and_then(Value::as_str).map(|s| s.to_ascii_lowercase()).unwrap_or(ext);
    matches!(format.as_str(), "png" | "jpeg" | "jpg")
}

fn resolved_save_target(
    page_save: bool,
    explicit: Option<&str>,
    format: Option<&str>,
    doc_path: Option<&str>,
    title: Option<&str>,
) -> Option<(String, Option<String>)> {
    if let Some(path) = explicit {
        return Some((path.to_string(), format.map(str::to_string)));
    }
    if page_save && let Some(title) = title {
        let (name, format, _) = crate::app::files::save_target(doc_path, title);
        return Some((name, Some(format.to_string())));
    }
    doc_path.map(|path| (path.to_string(), format.map(str::to_string)))
}

fn normalize_export_format(id: &str, params: &mut Value) {
    if id == "file.export"
        && let Some(Value::String(format)) = params.get_mut("format")
    {
        *format = format.to_ascii_lowercase();
    }
    if id == "edit.batch"
        && let Some(commands) = params.get_mut("commands").and_then(Value::as_array_mut)
    {
        for command in commands {
            let Some(id) = command.get("id").and_then(Value::as_str).map(str::to_owned) else { continue };
            if let Some(params) = command.get_mut("params") {
                normalize_export_format(&id, params);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct WriteCheck {
    page_route: bool,
    require_destination: bool,
}

fn command_write_error(
    app: &SlideApp,
    id: &str,
    params: &Value,
    slides: usize,
    uid: Option<u64>,
    fallback_path: Option<&str>,
    check: WriteCheck,
) -> Option<String> {
    if id == "file.export" {
        let Some(path) = params.get("path").and_then(Value::as_str) else { return Some("missing `path`".into()) };
        let format = params
            .get("format")
            .and_then(Value::as_str)
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| deckcraft_engine::cmd::file::writable_format_for_path(path).unwrap_or("").to_string());
        if !matches!(format.as_str(), "png" | "jpeg" | "jpg" | "pdf" | "gif" | "pptx" | "potx" | "ppsx" | "deckcraft" | "outline" | "txt" | "rtf") {
            return Some(format!("unknown format `{format}`"));
        }
        if params.get("transparentBackground").and_then(Value::as_bool).unwrap_or(false) && format != "png" {
            return Some(format!("a transparent background is for PNG export, not {format}"));
        }
        if format == "pdf"
            && let Err(error) = deckcraft_engine::cmd::file::pdf_options(params, slides)
        {
            return Some(error.to_string());
        }
        if format == "gif" {
            let mut gp = params.clone();
            if let Some(text) = params.get("slides").and_then(Value::as_str) {
                match deckcraft_engine::cmd::file::parse_slide_range(text, slides) {
                    Ok(list) => gp["slides"] = json!(list),
                    Err(error) => return Some(error.to_string()),
                }
            }
            if let Err(error) = deckcraft_engine::gif_export::GifOptions::from_params(&gp) {
                return Some(error.to_string());
            }
        }
        for out in export_write_paths(params, path, slides) {
            if let Err(error) = deckcraft_engine::file_access::check_write(&out) {
                return Some(error);
            }
        }
    } else if matches!(id, "file.save" | "file.saveAs" | "file.saveTemplate") {
        let doc = app.session.documents().iter().find(|d| Some(d.uid) == uid);
        let title = if id == "file.save" { doc.map(|d| d.title()) } else { None };
        let Some((path, format)) = resolved_save_target(
            check.page_route && app.host.files().saves_to_page(),
            params.get("path").and_then(Value::as_str),
            params.get("format").and_then(Value::as_str),
            if id == "file.save" { fallback_path.or_else(|| doc.and_then(|d| d.path.as_deref())) } else { None },
            title.as_deref(),
        ) else {
            if check.require_destination && uid.is_some_and(|uid| show_take_on_document(app, uid)) {
                return Some("a recording take needs a save destination before it can settle".into());
            }
            return None;
        };
        if let Err(error) = deckcraft_engine::file_access::check_write(&path) {
            return Some(error);
        }
        if let Err(error) = deckcraft_engine::cmd::file::check_save_target(&path, format.as_deref()) {
            return Some(error);
        }
    }
    None
}

pub(crate) fn show_take_on_document(app: &SlideApp, uid: u64) -> bool {
    app.show.as_ref().is_some_and(|show| {
        let owner = show.doc_uid;
        let active = app.session.active().map(|d| d.uid);
        (owner != 0 && owner == uid || owner == 0 && active == Some(uid)) && (show.capture_active() || show.has_unsaved_take())
    })
}

fn prepare_serializing_request(app: &mut SlideApp, command: &str, params: &Value) -> Result<(), String> {
    crate::panels::flush_alt_text(app);
    crate::show::record::flush_record_notes(app);
    let uid = app.session.active().map(|doc| doc.uid);
    check_save_staged_take(app, command, params)?;
    if !(command == "file.export" && export_is_image(params)) {
        app.commit_take_before_save(uid)?;
    }
    Ok(())
}

fn check_save_staged_take(app: &SlideApp, command: &str, params: &Value) -> Result<(), String> {
    if command != "file.save" {
        return Ok(());
    }
    check_pending_take_save(
        app,
        app.session.active().map(|doc| doc.uid),
        params.get("path").and_then(Value::as_str),
        false,
        params.get("format").and_then(Value::as_str),
    )
}

fn staged_take_owner(app: &SlideApp) -> Option<u64> {
    app.show
        .as_ref()
        .filter(|show| show.has_unsaved_take())
        .and_then(|show| (show.doc_uid != 0).then_some(show.doc_uid).or_else(|| app.session.active().map(|d| d.uid)))
}

fn check_quit_staged_take(app: &SlideApp) -> Result<(), String> {
    let Some(owner) = staged_take_owner(app) else {
        return Ok(());
    };
    check_document_save_path(app, owner)?;
    if app.document_save_pending(owner) {
        return Err("A save of this presentation is still waiting".into());
    }
    Ok(())
}

pub(crate) fn check_document_save_path(app: &SlideApp, uid: u64) -> Result<(), String> {
    let Some(doc) = app.session.documents().iter().find(|d| d.uid == uid) else { return Ok(()) };
    let (name, _format, refused) = crate::app::files::save_target(doc.path.as_deref(), &doc.title());
    if let Some(original) = refused
        && !app.host.files().saves_to_page()
    {
        let ext = std::path::Path::new(&name).extension().unwrap_or_default().to_string_lossy();
        return Err(format!("DeckCraft can't save {original} in its file type; choose a name to save a copy as .{ext}"));
    }
    if show_take_on_document(app, uid) && app.save_needs_picker(uid) {
        return Err("Finish or discard the recording before Save As".into());
    }
    if let Some(error) = command_write_error(
        app,
        "file.save",
        &json!({}),
        doc.doc.slides.len(),
        Some(uid),
        doc.path.as_deref(),
        WriteCheck { page_route: app.host.files().saves_to_page(), require_destination: false },
    ) {
        return Err(error);
    }
    Ok(())
}

fn check_serializing_write_paths(app: &SlideApp, id: &str, params: &Value) -> Result<(), String> {
    check_serializing_write_paths_inner(app, id, params, true)
}

fn check_serializing_write_paths_inner(app: &SlideApp, id: &str, params: &Value, top_level: bool) -> Result<(), String> {
    let active = app.session.active();
    let slides = active.map(|d| d.doc.slides.len()).unwrap_or(1);
    let uid = active.map(|d| d.uid);
    let fallback_path = active.and_then(|d| d.path.as_deref());
    if let Some(error) = command_write_error(
        app,
        id,
        params,
        slides,
        uid,
        fallback_path,
        WriteCheck { page_route: top_level && id == "file.save", require_destination: true },
    ) {
        return Err(error);
    }
    if id == "edit.batch"
        && let Some(commands) = batch_commands(params)
    {
        for command in commands {
            let id = command.get("id").and_then(Value::as_str).unwrap_or("");
            let params = command.get("params").cloned().unwrap_or_else(|| json!({}));
            check_serializing_write_paths_inner(app, id, &params, false)?;
        }
    }
    Ok(())
}

pub(crate) struct BatchSplit {
    pub(crate) prefix: Vec<Value>,
    pub(crate) rest: Vec<Value>,
    pub(crate) duplicate_wrapper: bool,
}

/// Split a (possibly nested) batch at its first take-settling command, keeping earlier
/// commands in the undo prefix and the settling command with its successors in the rest.
pub(crate) fn split_at_settlement(commands: &[Value]) -> Option<BatchSplit> {
    for (i, command) in commands.iter().enumerate() {
        let id = command.get("id").and_then(Value::as_str).unwrap_or("");
        let params = command.get("params").cloned().unwrap_or_else(|| json!({}));
        if id == "edit.batch" {
            if let Some(nested) = batch_commands(&params)
                && valid_batch_commands(nested)
                && let Some(inner) = split_at_settlement(nested)
            {
                let duplicate_wrapper = !inner.prefix.is_empty();
                let mut prefix = commands[..i].to_vec();
                if !inner.prefix.is_empty() {
                    let mut nested_params = params.clone();
                    nested_params.as_object_mut()?.insert("commands".into(), json!(inner.prefix));
                    prefix.push(json!({"id": "edit.batch", "params": nested_params}));
                }
                let mut rest = Vec::new();
                if !inner.rest.is_empty() {
                    let mut nested_params = params.clone();
                    nested_params.as_object_mut()?.insert("commands".into(), json!(inner.rest));
                    rest.push(json!({"id": "edit.batch", "params": nested_params}));
                }
                rest.extend_from_slice(&commands[i + 1..]);
                return Some(BatchSplit { prefix, rest, duplicate_wrapper });
            }
            continue;
        }
        if settling_command(id, &params) {
            return Some(BatchSplit { prefix: commands[..i].to_vec(), rest: commands[i..].to_vec(), duplicate_wrapper: false });
        }
    }
    None
}

fn settling_command(id: &str, params: &Value) -> bool {
    if matches!(id, "file.save" | "file.saveAs" | "file.saveTemplate") {
        return true;
    }
    if id == "file.export" {
        return !export_is_image(params);
    }
    id == "edit.batch"
        && batch_commands(params).is_some_and(|commands| {
            commands.iter().any(|command| {
                let id = command.get("id").and_then(Value::as_str).unwrap_or("");
                let params = command.get("params").cloned().unwrap_or_else(|| json!({}));
                settling_command(id, &params)
            })
        })
}

fn settle_before_command(app: &mut SlideApp, target: &PreflightTarget) -> Result<(), String> {
    check_pending_take_save(app, target.uid, target.path.as_deref(), target.is_export, target.format.as_deref())?;
    app.commit_take_before_save(target.uid)
}

pub(crate) fn check_pending_take_save(
    app: &SlideApp,
    target: Option<u64>,
    path: Option<&str>,
    is_export: bool,
    format: Option<&str>,
) -> Result<(), String> {
    let Some(owner) = staged_take_owner(app) else { return Ok(()) };
    if target == Some(owner) && app.document_save_pending(owner) {
        return Err("A save of this presentation is still waiting".into());
    }
    if target != Some(owner) {
        return Ok(());
    }
    // A staged take may only settle when the destination can actually receive the requested
    // format; otherwise the engine rejects the save/export after the take is committed.
    let resolved = path.or_else(|| app.session.documents().iter().find(|d| d.uid == owner).and_then(|d| d.path.as_deref()));
    if is_export {
        // Validate the export destination and format before committing the take, so a refused
        // export does not close the Record session.
        let known = ["png", "jpeg", "jpg", "pptx", "potx", "ppsx", "deckcraft", "outline", "txt", "rtf", "pdf", "gif"];
        let fmt = format.map(str::to_ascii_lowercase).or_else(|| resolved.and_then(|p| deckcraft_engine::cmd::file::writable_format_for_path(p).map(str::to_string)));
        if let Some(f) = &fmt
            && !known.contains(&f.as_str())
        {
            return Err("Finish or discard the recording before Save As".into());
        }
        return Ok(());
    }
    if let Some(p) = resolved
        && deckcraft_engine::cmd::file::check_save_target(p, format).is_err()
    {
        return Err("Finish or discard the recording before Save As".into());
    }
    // Pathless saves keep the inherited-path guard.
    if path.is_none()
        && let Some(doc) = app.session.documents().iter().find(|d| d.uid == owner)
        && let Some(p) = doc.path.as_deref()
        && deckcraft_engine::cmd::file::check_save_target(p, format).is_err()
    {
        return Err("Finish or discard the recording before Save As".into());
    }
    Ok(())
}

fn alt_flush_command(id: &str, params: &Value) -> bool {
    if matches!(id, "edit.cut" | "edit.delete" | "edit.duplicate" | "shape.move") {
        return true;
    }
    id == "edit.batch"
        && batch_commands(params).is_some_and(|commands| {
            commands.iter().any(|command| {
                let id = command.get("id").and_then(Value::as_str).unwrap_or("");
                let params = command.get("params").cloned().unwrap_or_else(|| json!({}));
                alt_flush_command(id, &params)
            })
        })
}

fn serializing_command(id: &str, params: &Value) -> bool {
    if matches!(id, "file.save" | "file.export" | "file.saveAs" | "file.saveTemplate" | "file.close") {
        return true;
    }
    id == "edit.batch"
        && batch_commands(params).is_some_and(|commands| {
            commands.iter().any(|command| {
                let id = command.get("id").and_then(Value::as_str).unwrap_or("");
                let params = command.get("params").cloned().unwrap_or_else(|| json!({}));
                serializing_command(id, &params)
            })
        })
}

struct PreflightTarget {
    uid: Option<u64>,
    write_error: Option<String>,
    settle_take: bool,
    format: Option<String>,
    path: Option<String>,
    is_export: bool,
}

pub(crate) fn valid_batch_commands(commands: &[Value]) -> bool {
    commands.len() <= 10_000 && commands.iter().all(|command| command.get("id").and_then(Value::as_str).is_some())
}

/// The identity of the simulated document as the engine's undo history sees it: the pointer
/// identity of the document `Arc`, or a fresh token for the new document an edit would produce.
/// The engine compares document identity (`Arc::ptr_eq`) to decide whether a batch adds an undo
/// entry, which a reduced slide/selection snapshot cannot answer (a notes edit leaves both equal).
#[derive(Clone, Copy, PartialEq, Eq)]
enum DocId {
    Real(usize),
    Fresh(u64),
}

/// One entry of the simulated document history. Pre-request entries point into the document's
/// real undo/redo stacks and are read only if an undo or redo reaches them; entries the
/// simulation creates (the settled take, the open drag, or the state an undo/redo pushes) carry a
/// snapshot and the document identity it restores.
#[derive(Clone)]
enum SimEntry {
    Real { redo: bool, index: usize },
    Snap { snap: SlideSnap, doc_id: DocId, doc: Arc<deckcraft_model::Presentation>, cost: usize },
}

#[derive(Clone)]
struct SlideSim {
    ids: Vec<u32>,
    current: usize,
    selected: Vec<u32>,
    next_id: u32,
    shapes: Vec<usize>,
    masters: Vec<usize>,
    /// Where the document is saved: a save in this batch moves it, and a later save writes
    /// there instead of to the path the document had.
    path: Option<String>,
    /// The document identity the simulated edits have reached.
    doc_id: DocId,
    /// Counter for `DocId::Fresh` tokens; never reset when a restored state is applied.
    fresh_docs: u64,
    /// The document as the simulation's edits leave it: a shallow copy sharing untouched slides,
    /// so the engine's `undo_cost` and notes comparison can be evaluated exactly.
    doc: Arc<deckcraft_model::Presentation>,
    /// The document's undo stack limit and byte budget (0 = `UNDO_BYTE_BUDGET`).
    limit: usize,
    byte_limit: usize,
    /// The document's undo stack (oldest first) as this batch's undo/redo simulation leaves it.
    undo: Vec<SimEntry>,
    /// The document's redo stack.
    redo: Vec<SimEntry>,
    /// The clipboard's slides as the simulation has tracked them through earlier batch commands.
    /// `None` means no batch command has replaced it yet, so the session clipboard is used.
    clipboard_slides: Option<Vec<deckcraft_model::Slide>>,
}

/// What an undo restores: the slide state the preflight simulation tracks.
#[derive(Clone, PartialEq, Eq)]
struct SlideSnap {
    ids: Vec<u32>,
    current: usize,
    selected: Vec<u32>,
    next_id: u32,
    shapes: Vec<usize>,
    masters: Vec<usize>,
}

impl SlideSim {
    fn from_doc(doc: &deckcraft_model::Presentation, selection: &Selection) -> SlideSim {
        let ids: Vec<u32> = doc.slides.iter().map(|s| s.id.0).collect();
        let current = selection.slide.min(ids.len().saturating_sub(1));
        let selected: Vec<u32> = selection.slides.iter().map(|s| s.0).filter(|id| ids.contains(id)).collect();
        let shapes = (0..doc.slides.len()).map(|i| slide_shape_count(doc, i)).collect();
        let masters = doc.slides.iter().map(|s| doc.masters.iter().position(|m| m.layout(s.layout).is_some()).unwrap_or(0)).collect();
        SlideSim {
            ids,
            current,
            selected,
            next_id: doc.next_id,
            shapes,
            masters,
            path: None,
            doc_id: DocId::Fresh(0),
            fresh_docs: 0,
            doc: Arc::new(doc.clone()),
            limit: 500,
            byte_limit: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            clipboard_slides: None,
        }
    }

    fn from_history(doc: &Arc<deckcraft_model::Presentation>, selection: &Selection, history: &deckcraft_engine::History) -> SlideSim {
        let mut sim = SlideSim::from_doc(doc, selection);
        sim.doc = Arc::clone(doc);
        sim.doc_id = DocId::Real(Arc::as_ptr(doc) as usize);
        sim.limit = history.limit;
        sim.byte_limit = history.byte_limit;
        sim.undo = (0..history.undo.len()).map(|index| SimEntry::Real { redo: false, index }).collect();
        sim.redo = (0..history.redo.len()).map(|index| SimEntry::Real { redo: true, index }).collect();
        sim
    }

    /// An edit replaces the document `Arc` with a new one.
    fn touch_doc(&mut self) {
        self.fresh_docs += 1;
        self.doc_id = DocId::Fresh(self.fresh_docs);
    }

    /// An engine `s.edit`: clones the outer presentation and marks a new document identity,
    /// leaving the untouched slides shared.
    fn edit_doc(&mut self) {
        self.doc = Arc::new((*self.doc).clone());
        self.touch_doc();
    }

    /// An engine slide edit clones the touched slide's `Arc` (shapes Arc sharing semantics).
    fn clone_slide(&mut self, index: usize) {
        if let Some(slide) = self.doc.slides.get(index).cloned() {
            let copy = Arc::new((*slide).clone());
            Arc::make_mut(&mut self.doc).slides[index] = copy;
        }
    }

    fn snap(&self) -> SlideSnap {
        SlideSnap {
            ids: self.ids.clone(),
            current: self.current,
            selected: self.selected.clone(),
            next_id: self.next_id,
            shapes: self.shapes.clone(),
            masters: self.masters.clone(),
        }
    }

    fn restore(&mut self, snap: SlideSnap) {
        self.ids = snap.ids;
        self.current = snap.current;
        self.selected = snap.selected;
        self.next_id = snap.next_id;
        self.shapes = snap.shapes;
        self.masters = snap.masters;
    }
}

fn sim_alloc(sim: &mut SlideSim) -> Option<u32> {
    let next = sim.next_id.max(1).checked_add(1)?;
    sim.next_id = next;
    Some(next)
}

/// Apply an inner `edit.undo` (`redo == false`) or `edit.redo` the way the engine's `restore`
/// does: pop the source stack, push the current document onto the opposite stack, then restore
/// the popped entry's state and document identity. Inner batch commands do not create history
/// entries, so only the document's existing stacks and any settled-take entry are consumed.
fn sim_history_step(app: &SlideApp, uid: u64, sim: &mut SlideSim, redo: bool) {
    let (restored, doc_id, restored_doc) = match if redo { sim.redo.last() } else { sim.undo.last() } {
        None => return,
        Some(SimEntry::Snap { snap, doc_id, doc, .. }) => (snap.clone(), *doc_id, Arc::clone(doc)),
        Some(SimEntry::Real { redo: from_redo, index }) => {
            let Some(doc) = app.session.documents().iter().find(|d| d.uid == uid) else { return };
            let stack = if *from_redo { &doc.history.redo } else { &doc.history.undo };
            let Some(entry) = stack.get(*index) else { return };
            (SlideSim::from_doc(&entry.doc, &entry.selection).snap(), DocId::Real(Arc::as_ptr(&entry.doc) as usize), Arc::clone(&entry.doc))
        }
    };
    // The engine's `restore` pushes the current state onto the opposite stack directly, without
    // the limit or byte-budget eviction of `push_undo`.
    let current = SimEntry::Snap { snap: sim.snap(), doc_id: sim.doc_id, doc: Arc::clone(&sim.doc), cost: 0 };
    if redo {
        sim.redo.pop();
        sim.undo.push(current);
    } else {
        sim.undo.pop();
        sim.redo.push(current);
    }
    sim.restore(restored);
    sim.doc_id = doc_id;
    sim.doc = restored_doc;
}

/// A staged take on `uid` commits before the batch commands after its settlement boundary. The
/// take has commands for every staged rehearsal or recording. Before its batch runs,
/// `run_take_commands` finalizes an open pointer drag that changed the document into its own undo
/// entry; the take's own batch then pushes the pre-take document and leaves a new document live.
fn sim_settle_take(app: &SlideApp, uid: Option<u64>, sims: &mut std::collections::HashMap<u64, SlideSim>) {
    let Some(uid) = uid else { return };
    let Some(show) = app.show.as_ref() else { return };
    if staged_take_owner(app) != Some(uid) || show.capture_active() || !(show.rehearse || show.record) {
        return;
    }
    // The slides the take's own batch replaces: every slide carrying saved timing, ink,
    // narration or laser, plus the `show.setup` presentation edit.
    let touched = show.take_touched_slides();
    let interaction = app
        .session
        .documents()
        .iter()
        .find(|d| d.uid == uid)
        .and_then(|d| d.interaction.as_ref().filter(|i| !Arc::ptr_eq(&i.doc, &d.doc)).map(|i| (i.doc.clone(), i.selection.clone())));
    let Some(sim) = sims.get_mut(&uid) else { return };
    if let Some((interaction_doc, interaction_selection)) = interaction {
        let pre_drag = SlideSim::from_doc(&interaction_doc, &interaction_selection);
        let cost = deckcraft_engine::undo_cost(&interaction_doc, &sim.doc);
        let entry = SimEntry::Snap { snap: pre_drag.snap(), doc_id: DocId::Real(Arc::as_ptr(&interaction_doc) as usize), doc: interaction_doc, cost };
        push_sim_undo(app, uid, sim, entry);
    }
    let entry_doc = Arc::clone(&sim.doc);
    let snap = sim.snap();
    let doc_id = sim.doc_id;
    sim.edit_doc();
    for i in touched {
        sim.clone_slide(i);
    }
    let cost = deckcraft_engine::undo_cost(&entry_doc, &sim.doc);
    push_sim_undo(app, uid, sim, SimEntry::Snap { snap, doc_id, doc: entry_doc, cost });
}

/// The estimated engine memory cost of one simulated history entry: real entries use the engine's
/// recorded cost map, simulated snapshots carry the `undo_cost` measured when they were pushed.
fn sim_entry_cost(app: &SlideApp, uid: u64, sim: &SlideSim, entry: &SimEntry) -> usize {
    match entry {
        SimEntry::Snap { cost, .. } => *cost,
        SimEntry::Real { redo, index } => {
            let Some(doc) = app.session.documents().iter().find(|d| d.uid == uid) else { return 0 };
            let entry = if *redo { doc.history.redo.get(*index) } else { doc.history.undo.get(*index) };
            let Some(entry) = entry else { return 0 };
            doc.history.costs.get(&(Arc::as_ptr(&entry.doc) as usize)).copied().unwrap_or_else(|| deckcraft_engine::undo_cost(&entry.doc, &sim.doc))
        }
    }
}

/// Push one simulated undo entry with the engine's `push_undo` retention rules: clear redo, cap
/// the stack at `history.limit.max(1)`, then drop the oldest steps while the engine's byte budget
/// (`history.byte_limit`, or `UNDO_BYTE_BUDGET`) is exceeded, always keeping the newest step.
fn push_sim_undo(app: &SlideApp, uid: u64, sim: &mut SlideSim, entry: SimEntry) {
    sim.undo.push(entry);
    sim.redo.clear();
    if sim.undo.len() > sim.limit.max(1) {
        sim.undo.remove(0);
    }
    let budget = if sim.byte_limit == 0 { deckcraft_engine::UNDO_BYTE_BUDGET } else { sim.byte_limit };
    let costs: Vec<usize> = sim.undo.iter().map(|entry| sim_entry_cost(app, uid, sim, entry)).collect();
    let mut total: usize = costs.iter().sum();
    let mut drop = 0;
    while total > budget && drop + 1 < sim.undo.len() {
        total -= costs[drop];
        drop += 1;
    }
    if drop > 0 {
        sim.undo.drain(..drop);
    }
}

fn slide_shape_count(doc: &deckcraft_model::Presentation, index: usize) -> usize {
    let mut count = 0;
    if let Some(slide) = doc.slides.get(index) {
        for shape in &slide.shapes {
            deckcraft_model::walk(std::slice::from_ref(shape), &mut |_, _| count += 1);
        }
    }
    count
}

/// Document uids whose take must be settled before this command (including batch commands)
/// writes or closes them; `window.next` entries advance the simulated active document.
fn serializing_targets(app: &SlideApp, id: &str, params: &Value) -> Vec<PreflightTarget> {
    let uids: Vec<u64> = app.session.documents().iter().map(|d| d.uid).collect();
    let mut sims: std::collections::HashMap<u64, SlideSim> = app
        .session
        .documents()
        .iter()
        .map(|d| {
            let mut sim = SlideSim::from_history(&d.doc, &d.selection, &d.history);
            // The document's own path: a save in this batch may move it.
            sim.path = d.path.clone();
            // Track the clipboard as earlier batch commands may replace it.
            sim.clipboard_slides = Some(app.session.clipboard.slides.clone());
            (d.uid, sim)
        })
        .collect();
    let mut active = app.session.active_index().unwrap_or(0);
    let mut out = Vec::new();
    collect_serializing_targets(app, id, params, &uids, &mut sims, &mut active, &mut out, false);
    out
}

#[allow(clippy::too_many_arguments)]
fn collect_serializing_targets(
    app: &SlideApp,
    id: &str,
    params: &Value,
    uids: &[u64],
    sims: &mut std::collections::HashMap<u64, SlideSim>,
    active: &mut usize,
    out: &mut Vec<PreflightTarget>,
    in_batch: bool,
) {
    if id == "window.next" {
        if in_batch || uids.is_empty() {
            return;
        }
        let next = params.get("index").and_then(Value::as_u64).map(|i| i as usize).unwrap_or_else(|| (*active + 1) % uids.len());
        *active = next.min(uids.len() - 1);
        return;
    }
    if matches!(id, "slide.go" | "slide.next" | "slide.previous" | "slide.first" | "slide.last")
        && let Some(uid) = uids.get(*active)
        && let Some(sim) = sims.get_mut(uid)
        && !sim.ids.is_empty()
    {
        let last = sim.ids.len() - 1;
        let moved = match id {
            "slide.go" => {
                if let Some(index) = params.get("index").and_then(Value::as_u64) {
                    if (index as usize) <= last {
                        sim.current = index as usize;
                        true
                    } else {
                        false
                    }
                } else if let Some(sid) = params.get("id").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok())
                    && let Some(pos) = sim.ids.iter().position(|id| *id == sid)
                {
                    sim.current = pos;
                    true
                } else {
                    false
                }
            }
            "slide.next" => {
                sim.current = (sim.current + 1).min(last);
                true
            }
            "slide.previous" => {
                sim.current = sim.current.saturating_sub(1);
                true
            }
            "slide.first" => {
                sim.current = 0;
                true
            }
            "slide.last" => {
                sim.current = last;
                true
            }
            _ => false,
        };
        if moved {
            sim.selected = vec![sim.ids[sim.current]];
        }
        return;
    }
    // An undo prefix runs before the take settles, so the slide count the export options are
    // checked against is the undone document's, not the current one's. Inner batch commands do
    // not push undo entries, so undo/redo reverses the document's own history (or the settled
    // take's entry), matching the engine's `restore`.
    if matches!(id, "edit.undo" | "edit.redo")
        && let Some(uid) = uids.get(*active)
        && let Some(sim) = sims.get_mut(uid)
    {
        sim_history_step(app, *uid, sim, id == "edit.redo");
        return;
    }
    if id == "slide.new"
        && let Some(uid) = uids.get(*active)
        && let Some(sim) = sims.get_mut(uid)
    {
        simulate_slide_new(app, params, *uid, sim);
        return;
    }
    if id == "slide.delete"
        && let Some(uid) = uids.get(*active)
        && let Some(sim) = sims.get_mut(uid)
    {
        let before = sim.snap();
        simulate_slide_delete(sim, params);
        if sim.snap() != before {
            sim.edit_doc();
        }
        return;
    }
    if id == "slide.duplicate"
        && let Some(uid) = uids.get(*active)
        && let Some(sim) = sims.get_mut(uid)
    {
        let before = sim.snap();
        simulate_slide_duplicate(sim, params);
        if sim.snap() != before {
            sim.edit_doc();
        }
        return;
    }
    if id == "slide.notes"
        && let Some(uid) = uids.get(*active)
        && let Some(sim) = sims.get_mut(uid)
    {
        // The engine compares the replacement against the slide's notes at this point in the
        // batch (including formatted `body` input) and returns before `s.edit` on a coalesced
        // no-op; an invalid body or index is rejected and changes nothing.
        let index = params.get("index").and_then(Value::as_u64).map(|i| i as usize).unwrap_or(sim.current);
        let coalesce = params.get("coalesce").and_then(Value::as_bool).unwrap_or(false);
        let text = params.get("text").and_then(Value::as_str).unwrap_or("");
        let parsed = match params.get("body") {
            Some(body) => match serde_json::from_value::<deckcraft_model::TextBody>(body.clone()) {
                Ok(body) => Some(body),
                Err(_) => return,
            },
            None => None,
        };
        let Some(existing) = sim.doc.slides.get(index).map(|slide| slide.notes.clone()) else { return };
        let replacement = parsed.unwrap_or_else(|| {
            let mut notes = existing.clone();
            deckcraft_model::edit::replace_text(&mut notes, text);
            notes
        });
        if coalesce && existing == replacement {
            return;
        }
        sim.edit_doc();
        if let Some(slide) = Arc::make_mut(&mut sim.doc).slides.get_mut(index) {
            let mut copy = (**slide).clone();
            copy.notes = replacement;
            if !copy.notes.is_empty() {
                copy.has_notes_slide = true;
            }
            *slide = Arc::new(copy);
        }
        return;
    }
    if matches!(id, "file.save" | "file.export" | "file.saveAs" | "file.saveTemplate" | "file.close") && !(in_batch && id == "file.close") {
        let uid = uids.get(*active).copied();
        let slides = uid.and_then(|uid| sims.get(&uid).map(|sim| sim.ids.len())).unwrap_or(1);
        // The path a save in this batch already wrote: a later save writes there too.
        let simulated = uid.and_then(|uid| sims.get(&uid)).and_then(|sim| sim.path.clone());
        let fallback_path = simulated
            .as_deref()
            .or_else(|| uid.and_then(|uid| app.session.documents().iter().find(|d| d.uid == uid)).and_then(|d| d.path.as_deref()));
        let settle_take = !(id == "file.export" && export_is_image(params));
        let write_error = command_write_error(
            app,
            id,
            params,
            slides,
            uid,
            fallback_path,
            WriteCheck { page_route: !in_batch && id == "file.save", require_destination: true },
        );
        let resolved = write_error.is_none();
        out.push(PreflightTarget {
            uid,
            write_error,
            settle_take,
            format: params.get("format").and_then(Value::as_str).map(str::to_owned),
            path: params.get("path").and_then(Value::as_str).map(str::to_owned),
            is_export: id == "file.export",
        });
        // A save that resolved a destination moves the document there.
        if resolved
            && matches!(id, "file.save" | "file.saveAs" | "file.saveTemplate")
            && let Some(uid) = uid
        {
            let doc = app.session.documents().iter().find(|d| d.uid == uid);
            let title = if id == "file.save" { doc.map(|d| d.title()) } else { None };
            let target = resolved_save_target(
                !in_batch && id == "file.save" && app.host.files().saves_to_page(),
                params.get("path").and_then(Value::as_str),
                params.get("format").and_then(Value::as_str),
                if id == "file.save" { fallback_path } else { None },
                title.as_deref(),
            );
            if let Some((path, _)) = target
                && let Some(sim) = sims.get_mut(&uid)
            {
                sim.path = Some(path);
            }
        }
    }
    if id == "edit.batch"
        && let Some(commands) = batch_commands(params)
        && valid_batch_commands(commands)
    {
        if in_batch {
            collect_batch_commands(app, commands, uids, sims, active, out);
        } else {
            collect_top_batch(app, id, params, commands, uids, sims, active, out);
        }
        return;
    }
    if id == "edit.copy"
        && let Some(uid) = uids.get(*active)
        && let Some(sim) = sims.get_mut(uid)
    {
        // `edit.copy` replaces the clipboard; a later `edit.paste` must use that result rather
        // than the clipboard the batch started with. The scope follows the engine's `copy`:
        // slides are copied when they are asked for, and also when slides are selected and
        // neither shapes nor text are; otherwise the copy carries shapes (or text), so no
        // slides are pasted.
        let scope_slides = params.get("scope").and_then(Value::as_str) == Some("slides");
        let selection = app.session.documents().iter().find(|d| d.uid == *uid).map(|d| &d.selection);
        let implicit_slides = selection.is_some_and(|sel| sel.shapes.is_empty() && sel.text.is_none()) && !sim.selected.is_empty();
        if scope_slides || implicit_slides {
            // The engine copies the selected slides, or the current one when the scope asks for
            // slides and none are selected.
            let ids: Vec<u32> = if sim.selected.is_empty() { sim.ids.get(sim.current).copied().into_iter().collect() } else { sim.selected.clone() };
            let slides: Vec<deckcraft_model::Slide> = ids.iter().filter_map(|id| sim.doc.slide(deckcraft_model::SlideId(*id)).cloned()).collect();
            sim.clipboard_slides = Some(slides);
        } else {
            sim.clipboard_slides = Some(Vec::new());
        }
        return;
    }
    // Any other undoable engine command replaces the document (`s.edit`), even when the
    // simulator does not model its edit: mark the document identity and the touched slide so
    // the undo stack (and its byte cost) still matches what the run path will produce.
    if let Some(uid) = uids.get(*active)
        && let Some(sim) = sims.get_mut(uid)
    {
        mark_unmodeled_command(app, id, params, sim, *uid);
    }
}

/// Mark an engine command the simulator does not model when it is undoable: `s.edit` replaces
/// the presentation and the touched slide's `Arc`, so the undo stack sees a document change.
fn mark_unmodeled_command(app: &SlideApp, id: &str, params: &Value, sim: &mut SlideSim, uid: u64) {
    if id == "edit.batch" || !deckcraft_engine::cmd::command_specs().iter().any(|spec| spec.id == id && spec.undoable) {
        return;
    }
    // A slide paste changes the document's slide list: simulate the structural paste so export
    // options validated after it (a PDF export naming a slide) see the pasted slides.
    let paste_like = id == "edit.paste"
        || (id == "edit.pasteSpecial"
            && matches!(
                params.get("as").and_then(Value::as_str).unwrap_or("destinationTheme"),
                "destinationTheme" | "useDestinationTheme" | "keepSource" | "keepSourceFormatting"
            ));
    if paste_like && simulate_pasted_slides(app, params, uid, sim) {
        return;
    }
    // A command the engine rejects leaves the document alone, so it must not add a history entry
    // either: the run path's stack and the simulated one stay the same.
    if !app.session.command_changes_document(id, params) {
        return;
    }
    // A shape the engine inserts takes an id from the document's allocator, so the simulated
    // allocator advances with it: a later slide id must be the one the engine hands out.
    if id == "shape.insert" {
        sim.next_id = sim.next_id.saturating_add(1);
    }
    sim.edit_doc();
    if id == "design.slideSize" {
        for index in 0..sim.doc.slides.len() {
            sim.clone_slide(index);
        }
    } else if !sim.doc.slides.is_empty() {
        let index = sim.current.min(sim.doc.slides.len() - 1);
        sim.clone_slide(index);
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_batch_commands(
    app: &SlideApp,
    commands: &[Value],
    uids: &[u64],
    sims: &mut std::collections::HashMap<u64, SlideSim>,
    active: &mut usize,
    out: &mut Vec<PreflightTarget>,
) {
    for command in commands {
        let id = command.get("id").and_then(Value::as_str).unwrap_or("");
        let params = command.get("params").cloned().unwrap_or_else(|| json!({}));
        collect_serializing_targets(app, id, &params, uids, sims, active, out, true);
    }
}

/// Walk a top-level batch in the order `SlideApp::run` executes it around a staged take: an
/// undo/redo prefix runs as its own batch first (leaving one undo entry), the take then settles
/// into an undo entry, and the rest of the batch follows. Without an undo prefix the take settles
/// before the whole batch.
#[allow(clippy::too_many_arguments)]
fn collect_top_batch(
    app: &SlideApp,
    id: &str,
    params: &Value,
    commands: &[Value],
    uids: &[u64],
    sims: &mut std::collections::HashMap<u64, SlideSim>,
    active: &mut usize,
    out: &mut Vec<PreflightTarget>,
) {
    let settles = settling_command(id, params);
    let split = (settles && app.show.as_ref().is_some_and(|show| show.has_unsaved_take()))
        .then(|| split_at_settlement(commands))
        .flatten()
        .filter(|split| !split.prefix.is_empty() && split.prefix.iter().any(command_has_undo));
    if let Some(split) = split {
        let uid = uids.get(*active).copied();
        let before = uid.and_then(|uid| sims.get(&uid)).map(|sim| (sim.snap(), sim.doc_id, Arc::clone(&sim.doc)));
        collect_batch_commands(app, &split.prefix, uids, sims, active, out);
        if let (Some(uid), Some((before_snap, before_id, before_doc))) = (uid, before)
            && let Some(sim) = sims.get_mut(&uid)
            && sim.doc_id != before_id
        {
            // The prefix runs as its own outer batch before the take settles; the engine compares
            // document identity (`Arc::ptr_eq`), not the reduced slide state.
            let cost = deckcraft_engine::undo_cost(&before_doc, &sim.doc);
            let entry = SimEntry::Snap { snap: before_snap, doc_id: before_id, doc: before_doc, cost };
            push_sim_undo(app, uid, sim, entry);
        }
        sim_settle_take(app, uid, sims);
        collect_batch_commands(app, &split.rest, uids, sims, active, out);
        return;
    }
    let uid = uids.get(*active).copied();
    if settles {
        sim_settle_take(app, uid, sims);
    }
    collect_batch_commands(app, commands, uids, sims, active, out);
}

fn simulate_slide_delete(sim: &mut SlideSim, params: &Value) {
    let targets: Vec<u32> = if let Some(ids) = params.get("ids").and_then(Value::as_array) {
        let mut out = Vec::new();
        for id in ids.iter().filter_map(Value::as_u64).filter_map(|v| u32::try_from(v).ok()) {
            if sim.ids.contains(&id) && !out.contains(&id) {
                out.push(id);
            }
        }
        out
    } else if params.get("index").is_some_and(|v| !v.is_null()) {
        // Match the engine: an absent/null index falls back to the selection, but a present
        // invalid index (negative, non-integer, out of range) deletes nothing.
        params.get("index").and_then(Value::as_i64).and_then(|i| if i >= 0 { sim.ids.get(i as usize).copied() } else { None }).into_iter().collect()
    } else if !sim.selected.is_empty() {
        let mut out = Vec::new();
        for id in &sim.selected {
            if sim.ids.contains(id) && !out.contains(id) {
                out.push(*id);
            }
        }
        out
    } else {
        sim.ids.get(sim.current).copied().into_iter().collect()
    };
    if targets.is_empty() {
        return;
    }
    let first = targets.iter().filter_map(|id| sim.ids.iter().position(|x| x == id)).min().unwrap_or(0);
    let mut kept_ids = Vec::new();
    let mut kept_shapes = Vec::new();
    let mut kept_masters = Vec::new();
    for (i, id) in sim.ids.iter().copied().enumerate() {
        if !targets.contains(&id) {
            kept_ids.push(id);
            kept_shapes.push(sim.shapes.get(i).copied().unwrap_or(0));
            kept_masters.push(sim.masters.get(i).copied().unwrap_or(0));
        }
    }
    let doc = Arc::make_mut(&mut sim.doc);
    doc.slides.retain(|slide| kept_ids.contains(&slide.id.0));
    sim.ids = kept_ids;
    sim.shapes = kept_shapes;
    sim.masters = kept_masters;
    sim.current = first.min(sim.ids.len().saturating_sub(1));
    sim.selected = sim.ids.get(sim.current).copied().into_iter().collect();
}

/// Model the engine's `slide.new`: the resolved layout is instantiated like
/// `defaults::new_slide`, giving the slide and each of its non-footer placeholders a fresh id.
fn simulate_slide_new(app: &SlideApp, params: &Value, uid: u64, sim: &mut SlideSim) {
    let mut work = sim.clone();
    let master = work
        .masters
        .get(work.current)
        .copied()
        .or_else(|| {
            app.session.documents().iter().find(|d| d.uid == uid).and_then(|d| {
                let current = d.selection.slide;
                d.doc.slides.get(current).and_then(|s| d.doc.masters.iter().position(|m| m.layout(s.layout).is_some()))
            })
        })
        .unwrap_or(0);
    let Some(layout) = resolve_slide_new_layout(&work, params, master) else { return };
    let layout_master = work.doc.masters.iter().position(|m| m.layout(layout).is_some()).unwrap_or(master);
    let layout_shapes: Vec<deckcraft_model::Shape> = work.doc.layout(layout).map(|(_, l)| l.shapes.clone()).unwrap_or_default();
    let Some(next_id) = sim_alloc(&mut work) else { return };
    let mut shapes = Vec::new();
    for ls in &layout_shapes {
        let Some(ph) = ls.ph.clone() else { continue };
        if ph.kind.is_footer_kind() {
            continue;
        }
        let Some(sid) = sim_alloc(&mut work) else { return };
        shapes.push(deckcraft_model::Shape {
            id: deckcraft_model::ShapeId(sid),
            name: ls.name.clone(),
            xfrm: None,
            kind: deckcraft_model::ShapeKind::Shape,
            ph: Some(ph),
            text: Some(deckcraft_model::TextBody::default()),
            ..Default::default()
        });
    }
    let shape_count = shapes.len();
    let at = params
        .get("at")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(if work.ids.is_empty() { 0 } else { work.current + 1 })
        .min(work.ids.len());
    work.ids.insert(at, next_id);
    work.shapes.insert(at, shape_count);
    work.masters.insert(at, layout_master);
    work.current = at;
    work.selected = vec![next_id];
    work.edit_doc();
    let slide = deckcraft_model::Slide { id: deckcraft_model::SlideId(next_id), layout, shapes, ..Default::default() };
    Arc::make_mut(&mut work.doc).slides.insert(at, Arc::new(slide));
    *sim = work;
}

/// The layout the engine's `slide.new` resolves: the requested one, or the current slide's
/// layout (a title slide falls back to the title-and-content layout, like the engine).
fn resolve_slide_new_layout(sim: &SlideSim, params: &Value, master: usize) -> Option<deckcraft_model::LayoutId> {
    match params.get("layout") {
        None | Some(Value::Null) => {
            let cur = sim.doc.slides.get(sim.current).map(|s| s.layout);
            let is_title = cur.and_then(|l| sim.doc.layout(l)).is_some_and(|(_, l)| l.kind == deckcraft_model::LayoutType::Title);
            match cur {
                Some(l) if !is_title => Some(l),
                _ => Some(
                    deckcraft_model::defaults::layout_of_kind(&sim.doc, deckcraft_model::LayoutType::TitleAndContent).or(cur).unwrap_or_default(),
                ),
            }
        }
        Some(layout) => deckcraft_engine::cmd::slide::find_layout(&sim.doc, layout, master),
    }
}

/// Whether the command is a clipboard slide paste, applying the structural paste to the
/// simulated document and selection so later export options see the pasted slides.
fn simulate_pasted_slides(app: &SlideApp, params: &Value, uid: u64, sim: &mut SlideSim) -> bool {
    if !params.get("text").and_then(Value::as_str).is_none_or(|t| t == app.session.clipboard.plain) {
        return false;
    }
    if app.session.documents().iter().find(|d| d.uid == uid).is_some_and(|d| d.selection.text.is_some()) {
        return false;
    }
    // The engine pastes the session clipboard: the simulation's own clipboard holds what the
    // batch's earlier copies put there, and the session's holds what it copied before.
    let slides = sim.clipboard_slides.clone().unwrap_or_else(|| app.session.clipboard.slides.clone());
    if slides.is_empty() {
        return false;
    }
    simulate_slide_paste(sim, &slides);
    true
}

/// Apply a clipboard slide paste to the simulated document and selection: the engine's
/// `edit.paste` copies each clipboard slide after the current one, giving the slide and every
/// shape in it fresh ids and moving the selection to the copies.
fn simulate_slide_paste(sim: &mut SlideSim, slides: &[deckcraft_model::Slide]) {
    let mut work = sim.clone();
    let at = (work.current + 1).min(work.ids.len());
    let mut new_ids = Vec::new();
    for (k, copy) in slides.iter().enumerate() {
        let Some(slide_id) = sim_alloc(&mut work) else { return };
        let mut slide = copy.clone();
        slide.id = deckcraft_model::SlideId(slide_id);
        slide.instance = deckcraft_model::Slide::fresh_instance();
        let mut shape_count = 0usize;
        deckcraft_model::walk(&slide.shapes, &mut |_, _| shape_count += 1);
        let mut ids = Vec::with_capacity(shape_count);
        for _ in 0..shape_count {
            let Some(id) = sim_alloc(&mut work) else { return };
            ids.push(id);
        }
        let mut ids = ids.into_iter().map(deckcraft_model::ShapeId);
        reassign_shape_ids(&mut slide.shapes, &mut ids, 0);
        if work.doc.layout(slide.layout).is_none() {
            slide.layout = work.doc.masters.first().and_then(|m| m.layouts.first()).map(|l| l.id).unwrap_or_default();
        }
        let master = work.doc.masters.iter().position(|m| m.layout(slide.layout).is_some()).unwrap_or(0);
        let index = (at + k).min(work.doc.slides.len());
        Arc::make_mut(&mut work.doc).slides.insert(index, Arc::new(slide));
        work.ids.insert(index, slide_id);
        work.shapes.insert(index, shape_count);
        work.masters.insert(index, master);
        new_ids.push(slide_id);
    }
    if new_ids.is_empty() {
        return;
    }
    work.current = (at + new_ids.len()).saturating_sub(1).min(work.ids.len().saturating_sub(1));
    work.selected = new_ids;
    work.edit_doc();
    *sim = work;
}

/// Give every shape in `shapes` (groups included, depth-first like the engine's `reid`) the next
/// id from `ids`.
fn reassign_shape_ids(shapes: &mut [deckcraft_model::Shape], ids: &mut impl Iterator<Item = deckcraft_model::ShapeId>, depth: usize) {
    if depth > 64 {
        return;
    }
    for shape in shapes {
        if let Some(id) = ids.next() {
            shape.id = id;
        }
        if let Some(children) = shape.children_mut() {
            reassign_shape_ids(children, ids, depth + 1);
        }
    }
}

fn simulate_slide_duplicate(sim: &mut SlideSim, params: &Value) {
    let indices: Vec<usize> = match params.get("index") {
        None | Some(Value::Null) => {
            let mut v: Vec<usize> = sim.selected.iter().filter_map(|id| sim.ids.iter().position(|x| x == id)).collect();
            if v.is_empty() {
                v.push(sim.current);
            }
            v.sort_unstable();
            v
        }
        Some(index) => match index.as_u64().map(|i| i as usize) {
            Some(i) if i < sim.ids.len() => vec![i],
            _ => return,
        },
    };
    let last = *indices.last().unwrap_or(&0);
    let mut new_ids = Vec::new();
    for (k, i) in indices.iter().enumerate() {
        if *i >= sim.ids.len() {
            continue;
        }
        let shape_count = sim.shapes.get(*i).copied().unwrap_or(0);
        let master = sim.masters.get(*i).copied().unwrap_or(0);
        let Some(next_id) = sim_alloc(sim) else { return };
        for _ in 0..shape_count {
            if sim_alloc(sim).is_none() {
                return;
            }
        }
        let at = (last + 1 + k).min(sim.ids.len());
        if let Some(source) = sim.doc.slides.get(*i).cloned() {
            let mut copy = (*source).clone();
            copy.id = deckcraft_model::SlideId(next_id);
            Arc::make_mut(&mut sim.doc).slides.insert(at, Arc::new(copy));
        }
        sim.ids.insert(at, next_id);
        sim.shapes.insert(at, shape_count);
        sim.masters.insert(at, master);
        new_ids.push(next_id);
    }
    sim.current = (last + new_ids.len()).min(sim.ids.len().saturating_sub(1));
    sim.selected = new_ids;
}

fn session_revision(app: &SlideApp, uid: Option<u64>) -> Option<u64> {
    uid.and_then(|uid| app.session.documents().iter().find(|d| d.uid == uid).map(|d| d.revision))
}

fn camera_preview_command_starts(id: &str, params: &Value) -> bool {
    if id == "cameo.preview" {
        return preview_command_changes_capture(params);
    }
    id == "edit.batch" && batch_commands(params).is_some_and(|commands| commands.iter().any(batch_preview_changes_capture))
}

fn batch_preview_changes_capture(command: &Value) -> bool {
    match command.get("id").and_then(Value::as_str) {
        // Missing params means `{}` at execution: a toggle, which may start capture.
        Some("cameo.preview") => command.get("params").is_none_or(preview_command_changes_capture),
        Some("edit.batch") => {
            command.get("params").and_then(batch_commands).is_some_and(|commands| commands.iter().any(batch_preview_changes_capture))
        }
        _ => false,
    }
}

pub(crate) fn batch_commands(params: &Value) -> Option<&Vec<Value>> {
    params.get("commands").and_then(Value::as_array)
}

fn show_start_command(id: &str, params: &Value) -> bool {
    const STARTS: &[&str] = &["show.start", "show.fromStart", "show.fromCurrent", "show.record", "show.preview", "view.reading"];
    if STARTS.contains(&id) {
        return true;
    }
    id == "edit.batch" && batch_commands(params).is_some_and(|commands| commands.iter().any(batch_starts_show))
}

fn batch_starts_show(command: &Value) -> bool {
    const STARTS: &[&str] = &["show.start", "show.fromStart", "show.fromCurrent", "show.record", "show.preview", "view.reading"];
    match command.get("id").and_then(Value::as_str) {
        Some(id) if STARTS.contains(&id) => true,
        Some("edit.batch") => command.get("params").and_then(batch_commands).is_some_and(|commands| commands.iter().any(batch_starts_show)),
        _ => false,
    }
}

fn start_show(app: &mut SlideApp, ctx: &egui::Context, params: &Value) -> Result<Value, String> {
    let flag = |key: &str| match params.get(key) {
        None => Ok(false),
        Some(value) => value.as_bool().ok_or_else(|| format!("`{key}` must be true or false")),
    };
    let (rehearse, transition_preview, presenter, record, preview) =
        (flag("rehearse")?, flag("transitionPreview")?, flag("presenter")?, flag("record")?, flag("preview")?);
    let preview = preview || transition_preview;
    if preview && (rehearse || presenter) {
        return Err("`preview` cannot be combined with `rehearse` or `presenter`".into());
    }
    if (record || preview) && app.audio_recording() {
        return Err("stop or cancel the audio recording first: it owns the microphone".into());
    }

    if app.show.as_ref().is_some_and(|show| show.has_unsaved_take()) {
        return Err("finish or discard the current recording take before starting another show".into());
    }
    let reading = flag("reading")? || preview;
    let from = app.show_from(params)?;
    if app.session.active().is_none() {
        return Err("no presentation open".into());
    }
    let previous_instance = app.show_instance;
    let custom = match params.get("custom") {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.as_str().ok_or("`custom` must be text")?).filter(|name| !name.is_empty()),
    };
    if let Some(name) = custom {
        if presenter || preview {
            return Err("`presenter` and `transitionPreview` do not apply to a custom show".into());
        }
        if app.session.active().and_then(|document| deckcraft_anim::ShowState::play_custom(&document.doc, name)).is_none() {
            return Err(format!("custom show `{name}` has no playable slides"));
        }
        app.start_custom_show(name, reading);
    } else {
        let from = from
            .unwrap_or_else(|| if preview { app.session.active().map_or(0, |document| document.selection.slide) } else { app.show_start_index() });
        let presenter = if presenter { crate::show::PresenterStart::Forced } else { crate::show::PresenterStart::Setting };
        app.start_show_with(from, reading, presenter);
    }
    if let Some(show) = app.show.as_mut() {
        if app.show_instance != previous_instance {
            show.agent_started = true;
        }
        show.rehearse |= rehearse;
        show.record = record && !preview;
        show.recording_preview = preview;
        // A control-started take stays idle until the local user presses Record.
        if (show.rehearse || show.record)
            && let Some(document) = app.session.active()
        {
            show.refresh_take_slides(&document.doc);
        }
        if transition_preview && let Some(document) = app.session.active() {
            show.start_transition_preview(&document.doc, ctx.input(|input| input.time));
        }
    }
    Ok(Value::Null)
}

fn open_request(app: &mut SlideApp, params: &Value) -> Result<Value, String> {
    if params.get("paths").is_some() || params.get("source").is_some() {
        if params.get("source").and_then(Value::as_str) != Some("os") {
            return Err("`source` must be \"os\" when `paths` is given".into());
        }
        let paths: Vec<String> = params
            .get("paths")
            .and_then(Value::as_array)
            .and_then(|paths| paths.iter().map(|path| path.as_str().map(str::to_owned)).collect())
            .ok_or("`paths` must be a list of strings")?;
        return Ok(json!({"failed": app.open_from_control(&paths).into_iter()
            .map(|(path, error)| json!({"path": path, "error": error})).collect::<Vec<_>>()}));
    }
    let path = params.get("path").and_then(Value::as_str).ok_or("missing `path`")?;
    let background = match params.get("background") {
        None => false,
        Some(value) => value.as_bool().ok_or("`background` must be true or false")?,
    };
    if background {
        app.open_path_in_background(path);
        Ok(json!({"opening": app.opening.as_ref().map(|opening| &opening.path)}))
    } else {
        app.open_path(path).map(|()| Value::Null)
    }
}

fn set_prefs(app: &mut SlideApp, params: &Value) -> Result<Value, String> {
    let name = params.get("units").and_then(Value::as_str).ok_or("missing `units`")?;
    let units = match name {
        "in" => deckcraft_geom::Unit::Inches,
        "cm" => deckcraft_geom::Unit::Centimeters,
        _ => return Err(format!("unknown units `{name}` (use `in` or `cm`)")),
    };
    let mut draft = crate::dialogs::preferences::of(app);
    draft.units = units;
    crate::dialogs::preferences::write(app, &draft);
    Ok(json!({"units": name}))
}

fn icon_sheet(app: &mut SlideApp, ctx: &egui::Context, params: &Value) -> Result<Value, String> {
    let open = match params.get("open") {
        None => true,
        Some(value) => value.as_bool().ok_or("`open` must be true or false")?,
    };
    let filter = match params.get("filter") {
        None => "",
        Some(value) => value.as_str().ok_or("`filter` must be text")?,
    };
    app.icon_sheet = open.then(|| filter.to_owned());
    ctx.request_repaint();
    Ok(json!({"open": open, "icons": crate::icon_sheet::matching(filter).count()}))
}

fn open_context_menu(app: &mut SlideApp, ctx: &egui::Context, params: &Value) -> Result<Value, String> {
    let part = params.get("part").and_then(Value::as_str).ok_or("missing `part`")?;
    let key = params.get("key").and_then(Value::as_u64).ok_or("missing `key`")?;
    let document = app.session.active().ok_or("no presentation open")?;
    let index = usize::try_from(key).map_err(|_| "`key` is too large")?;
    let has_section = document.doc.sections.get(index).is_some_and(|section| !section.slides.is_empty());
    let (view, pane) = match part {
        "thumbs" if index < document.doc.slides.len() => (crate::ViewMode::Normal, None),
        "thumbs-section" if has_section => (crate::ViewMode::Normal, None),
        "sorter-section" if has_section => (crate::ViewMode::Sorter, None),
        "animation" if document.current_slide().is_some_and(|slide| index < slide.animations.len()) => (crate::ViewMode::Normal, Some("animation")),
        "selection" if crate::panels::selpane::rows(document.shapes(), &Default::default()).iter().any(|row| u64::from(row.id) == key) => {
            (crate::ViewMode::Normal, Some("selection"))
        }
        "thumbs" | "thumbs-section" | "sorter-section" | "animation" | "selection" => return Err(format!("`{part}` has no item {key}")),
        // Notes resolve flagged words after their spelling job finishes.
        "notes-word" => (crate::ViewMode::Normal, None),
        _ => return Err(format!("unknown part `{part}`")),
    };
    app.ui.view = view;
    if let Some(pane) = pane {
        app.ui.pane = Some(pane.into());
    }
    if part == "notes-word" {
        app.ui.notes = true;
    }
    app.pane_menu = Some((part.to_owned(), key));
    ctx.request_repaint();
    Ok(json!({"queued": true}))
}

fn set_pane_state(app: &mut SlideApp, ctx: &egui::Context, params: &Value) -> Result<Value, String> {
    let part = params.get("part").and_then(Value::as_str).ok_or("missing `part`")?;
    let (fold, rename) = (params.get("fold"), params.get("rename"));
    if fold.is_none() && rename.is_none() {
        return Err("give `fold` or `rename`".into());
    }
    let fold: Option<Vec<usize>> = fold
        .map(|value| {
            value
                .as_array()
                .and_then(|items| items.iter().map(|item| item.as_u64().and_then(|n| usize::try_from(n).ok())).collect())
                .ok_or("`fold` must be a list of non-negative indices")
        })
        .transpose()?;
    let rename: Option<Option<usize>> = rename
        .map(|value| match value {
            Value::Null => Ok(None),
            value => value.as_u64().and_then(|n| usize::try_from(n).ok()).map(Some).ok_or("`rename` must be a non-negative index or null"),
        })
        .transpose()?;
    let document = app.session.active().ok_or("no presentation open")?;
    let uid = document.uid;
    match part {
        "selection" => {
            let rows = crate::panels::selpane::rows(document.shapes(), &Default::default());
            let find = |id: usize| rows.iter().find(|row| usize::try_from(row.id) == Ok(id));
            let folds = fold
                .map(|ids| {
                    ids.into_iter()
                        .map(|id| find(id).filter(|row| row.group).map(|row| row.id).ok_or_else(|| format!("{id} is not a group")))
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?;
            let rename = match rename {
                Some(Some(id)) => Some(Some(find(id).map(|row| row.id).ok_or_else(|| format!("no object {id}"))?)),
                Some(None) => Some(None),
                None => None,
            };
            app.selpane.bind(uid);
            if let Some(folds) = folds {
                app.selpane.collapsed = folds.into_iter().collect();
            }
            if let Some(rename) = rename {
                let collection = crate::panels::selpane::list_id(uid);
                match rename {
                    Some(id) => craft::ui::contract::request_rename(ctx, collection, &id),
                    None => {
                        // PLAN: assumed craft::ui::contract::cancel_rename<K: Clone + Send + Sync + 'static>(&egui::Context, egui::Id) (panels-w2)
                        craft::ui::contract::cancel_rename::<u32>(ctx, collection);
                    }
                }
            }
        }
        "sorter" => {
            let sections = &document.doc.sections;
            let folds = fold
                .map(|indices| {
                    indices
                        .into_iter()
                        .map(|index| {
                            sections
                                .get(index)
                                .and_then(|section| section.slides.first())
                                .map(|slide| (uid, slide.0))
                                .ok_or_else(|| format!("no section {index} with slides"))
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?;
            let rename = rename
                .map(|index| index.map(|index| sections.get(index).map(|_| index).ok_or_else(|| format!("no section {index}"))).transpose())
                .transpose()?;
            if let Some(folds) = folds {
                app.sorter.collapsed = folds.into_iter().collect();
            }
            if let Some(rename) = rename {
                app.sorter.renaming = rename;
            }
        }
        _ => return Err(format!("unknown part `{part}`")),
    }
    ctx.request_repaint();
    Ok(json!({"part": part}))
}

fn set_pane_and_mode_state(app: &mut SlideApp, params: &Value) -> Result<(), String> {
    if let Some(value) = params.get("sorterZoom") {
        let zoom = value.as_f64().map(|value| value as f32).ok_or("`sorterZoom` must be a number")?;
        let mut candidate = app.ui.clone();
        candidate.sorter_zoom = zoom;
        if candidate.sanitized().sorter_zoom != zoom {
            return Err("`sorterZoom` is outside the supported range".into());
        }
        app.ui.sorter_zoom = zoom;
    }
    if let Some(value) = params.get("presenterView") {
        let on = value.as_bool().ok_or("`presenterView` must be true or false")?;
        app.run("show.presenter", json!({"on": on}))?;
    }
    if let Some(value) = params.get("handoutPerPage") {
        app.run("view.handoutPerPage", json!({"n": value}))?;
    }
    if let Some(value) = params.get("commentFocus") {
        if value.is_null() {
            app.ui.comment_focus = None;
        } else {
            let (slide, index) = value
                .as_array()
                .filter(|pair| pair.len() == 2)
                .and_then(|pair| Some((usize::try_from(pair[0].as_u64()?).ok()?, usize::try_from(pair[1].as_u64()?).ok()?)))
                .ok_or("`commentFocus` must be [slide, index] or null")?;
            let comments = app.session.active().and_then(|document| document.doc.slides.get(slide)).map_or(0, |slide| slide.comments.len());
            if index >= comments {
                return Err(format!("slide {slide} has no comment {index}"));
            }
            crate::panels::comments::focus_comment(app, slide, index);
        }
    }
    Ok(())
}

#[derive(Default)]
struct BackstageEdit {
    page: Option<crate::backstage::Page>,
    query: Option<String>,
    export: Option<crate::backstage::ExportTask>,
    file_type: Option<&'static str>,
    print_layout: Option<&'static str>,
    print_range: Option<String>,
}

fn backstage_edit(value: &Value) -> Result<BackstageEdit, String> {
    use crate::backstage::{ExportTask, Page, SAVE_TYPES};
    let fields = value.as_object().ok_or("`backstage` must be an object")?;
    let mut edit = BackstageEdit::default();
    for (key, value) in fields {
        let text = value.as_str().ok_or_else(|| format!("`backstage.{key}` must be text"))?;
        match key.as_str() {
            "page" => edit.page = Some(Page::parse(text).ok_or_else(|| format!("unknown File tab page `{text}`"))?),
            "query" => edit.query = Some(text.to_owned()),
            "printRange" => edit.print_range = Some(text.to_owned()),
            "exportTask" => {
                edit.export = Some(match text {
                    "pdf" => ExportTask::Pdf,
                    "handouts" => ExportTask::Handouts,
                    "fileType" => ExportTask::FileType,
                    _ => return Err(format!("unknown export task `{text}`")),
                })
            }
            "fileType" => {
                edit.file_type =
                    Some(SAVE_TYPES.iter().find(|row| row.0 == text).map(|row| row.0).ok_or_else(|| format!("unknown file type `{text}`"))?)
            }
            "printLayout" => {
                // PLAN: assumed backstage::print::LAYOUTS: [(&str, &str); 8], visible within the crate (shell-w8)
                edit.print_layout = Some(
                    crate::backstage::print::LAYOUTS
                        .iter()
                        .find(|row| row.0 == text)
                        .map(|row| row.0)
                        .ok_or_else(|| format!("unknown print layout `{text}`"))?,
                );
            }
            _ => return Err(format!("unknown `backstage` key `{key}`")),
        }
    }
    Ok(edit)
}

fn set_state_hooks(app: &mut SlideApp, params: &Value) -> Result<(), String> {
    let mut pane_sizes = app.ui.clone();
    for (key, size) in
        [("paneWidth", &mut pane_sizes.pane_width), ("thumbsWidth", &mut pane_sizes.thumbs_width), ("notesHeight", &mut pane_sizes.notes_height)]
    {
        if let Some(value) = params.get(key) {
            *size = value
                .as_f64()
                .filter(|value| value.is_finite())
                .map(|value| value.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32)
                .ok_or_else(|| format!("`{key}` must be a finite number"))?;
        }
    }
    let pane_sizes = pane_sizes.sanitized();
    let recent: Option<Vec<String>> = params
        .get("recent")
        .map(|value| {
            value
                .as_array()
                .and_then(|paths| paths.iter().map(|path| path.as_str().map(str::to_owned)).collect())
                .ok_or_else(|| "`recent` must be a list of paths".to_owned())
        })
        .transpose()?;
    let palette = params
        .get("palette")
        .map(|value| {
            let fields = value.as_object().ok_or("`palette` must be an object")?;
            let query = fields.get("query").and_then(Value::as_str).ok_or("missing `palette.query`")?.to_owned();
            let selected = match fields.get("selected") {
                None => Some(0),
                Some(Value::Null) => None,
                Some(value) => {
                    Some(value.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or("`palette.selected` must be a non-negative index or null")?)
                }
            };
            Ok::<_, String>((query, selected))
        })
        .transpose()?;
    let caret_blink = params.get("caretBlink").map(|value| value.as_bool().ok_or("`caretBlink` must be a boolean")).transpose()?;
    let backstage = params.get("backstage").map(backstage_edit).transpose()?;
    if backstage.as_ref().is_some_and(|edit| edit.page.is_none()) && app.backstage.is_none() {
        return Err("the File tab is not open; pass `backstage.page`".into());
    }
    if params.get("paneWidth").is_some() {
        app.ui.pane_width = pane_sizes.pane_width;
    }
    if params.get("thumbsWidth").is_some() {
        app.ui.thumbs_width = pane_sizes.thumbs_width;
    }
    if params.get("notesHeight").is_some() {
        app.ui.notes_height = pane_sizes.notes_height;
    }
    if let Some(on) = caret_blink {
        app.caret_blink = Some(on);
    }
    if let Some(paths) = recent {
        app.recent_checked.clear();
        app.ui.recent = paths;
    }
    if let Some((query, selected)) = palette {
        app.palette_state.query = query;
        app.palette_state.selected = selected;
        app.palette_open = true;
    }
    if let Some(edit) = backstage {
        if let Some(page) = edit.page {
            app.open_backstage(page);
        }
        if let Some(backstage) = app.backstage.as_mut() {
            if let Some(query) = edit.query {
                backstage.query = query;
            }
            if let Some(export) = edit.export {
                backstage.export = export;
            }
            if let Some(file_type) = edit.file_type {
                backstage.file_type = file_type;
            }
            if let Some(layout) = edit.print_layout {
                backstage.print_layout = layout;
            }
            if let Some(range) = edit.print_range {
                backstage.print_range = range;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::sync::{Arc, mpsc};

    use craft::automation::control::{ControlChannel, ControlRequest};
    use craft::host::ScriptedFiles;
    use egui_kittest::kittest::Queryable;

    use super::*;
    use crate::test_harness::harness_with;

    struct RerunOnce(bool);

    impl egui::Plugin for RerunOnce {
        fn debug_name(&self) -> &'static str {
            "control boundary rerun"
        }

        fn on_begin_pass(&mut self, ui: &mut egui::Ui) {
            if std::mem::take(&mut self.0) {
                ui.ctx().request_discard("exercise control admission in two passes of one frame");
            }
        }
    }

    fn call(
        harness: &mut egui_kittest::Harness<'static, SlideApp>,
        sender: &mpsc::Sender<ControlRequest>,
        method: &str,
        params: Value,
    ) -> Result<Value, Box<dyn Error>> {
        let (request, reply) = ControlRequest::new(method, params);
        sender.send(request).map_err(|_| "control channel closed")?;
        harness.run_steps(2);
        Ok(reply.try_recv()?)
    }

    #[test]
    fn control_methods_reach_their_app_calls() -> Result<(), Box<dyn Error>> {
        let mut session = deckcraft_engine::Session::with_new();
        let title = session.active().ok_or("new presentation")?.doc.slides[0].shapes[0].id;
        let encoded = session.execute("file.saveBytes", &json!({}))?;
        let bytes = deckcraft_engine::cmd::base64_decode(encoded["data"].as_str().ok_or("saved bytes")?).ok_or("invalid saved bytes")?;
        let path = "/background.deckcraft";
        let files = Arc::new(ScriptedFiles::new().with_file(path, bytes));
        let (sender, receiver) = mpsc::channel();
        let channel = ControlChannel::new(receiver);
        let mut harness = harness_with(
            session,
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| {
                platform.control = Some(channel);
                platform.host = platform.host.clone().with_files(files);
            },
        );
        let reply = call(&mut harness, &sender, "engine.execute", json!({"command": "text.edit", "params": {"id": title.0}}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        let text = "Protocol boundary";
        harness.ctx.add_plugin(RerunOnce(true));
        let reply = call(&mut harness, &sender, "engine.text", json!({"text": text}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        let before = harness
            .state()
            .session
            .active()
            .and_then(|document| document.shape(title))
            .and_then(|shape| shape.text.as_ref())
            .ok_or("edited title")?
            .text();
        assert_eq!(before, text);
        let reply = call(&mut harness, &sender, "engine.key", json!({"key": "Backspace"}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        let after = harness
            .state()
            .session
            .active()
            .and_then(|document| document.shape(title))
            .and_then(|shape| shape.text.as_ref())
            .ok_or("edited title")?
            .text();
        assert!(after.len() < before.len(), "the engine received the editing key");
        let reply = call(&mut harness, &sender, "ui.text", json!({"text": "!!"}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        let typed = harness
            .state()
            .session
            .active()
            .and_then(|document| document.shape(title))
            .and_then(|shape| shape.text.as_ref())
            .ok_or("edited title")?
            .text();
        assert!(typed.len() > after.len(), "the protocol's ui.text types through the engine as engine.text does");

        let recent = vec!["/quarterly.deckcraft", "/annual.deckcraft"];
        let reply = call(&mut harness, &sender, "ui.set", json!({"recent": recent}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(harness.state().ui.recent, recent);
        let notice = "A notice from the control channel";
        let reply = call(&mut harness, &sender, "ui.notify", json!({"text": notice}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(harness.query_by_label(notice).is_some(), "the posted notice is visible");

        let all = call(&mut harness, &sender, "ui.iconSheet", json!({}))?;
        let filtered = call(&mut harness, &sender, "ui.iconSheet", json!({"filter": "Arrow"}))?;
        assert_eq!(all["ok"], true, "{all}");
        assert_eq!(filtered["ok"], true, "{filtered}");
        assert!(filtered["result"]["icons"].as_u64().ok_or("filtered count")? < all["result"]["icons"].as_u64().ok_or("all count")?);
        let reply = call(&mut harness, &sender, "ui.iconSheet", json!({"open": "yes"}))?;
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(harness.state().icon_sheet.is_some(), "a refused close keeps the sheet open");
        let reply = call(&mut harness, &sender, "ui.iconSheet", json!({"open": false}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(harness.state().icon_sheet.is_none());

        #[cfg(not(target_arch = "wasm32"))]
        {
            let reply = call(&mut harness, &sender, "app.open", json!({"path": path, "background": true}))?;
            assert_eq!(reply["ok"], true, "{reply}");
            assert_eq!(reply["result"]["opening"], path, "the request entered background opening");
        }
        for (method, params) in [("show.start", json!({"from": -1})), ("ui.screenshot", json!({"window": "nope"})), ("unknown.method", json!({}))] {
            let reply = call(&mut harness, &sender, method, params)?;
            assert_eq!(reply["ok"], false, "{method}: {reply}");
            assert!(reply["error"].as_str().is_some_and(|error| !error.is_empty()), "{reply}");
        }
        assert!(harness.state().show.is_none(), "an invalid start never launches a show");
        Ok(())
    }

    /// A control client that opens a file the way the operating system does starts a show that
    /// is the agent's: it must not open the local camera or the microphone without a local
    /// action.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_control_open_of_a_show_starts_an_agent_show() -> Result<(), Box<dyn Error>> {
        let session = deckcraft_engine::Session::with_new();
        let doc = session.doc().map_err(|error| error.to_string())?;
        let bytes = deckcraft_engine::cmd::file::save_bytes(&doc.doc, "pptx")?;
        let path = "/control-show.ppsx";
        let files = Arc::new(ScriptedFiles::new().with_file(path, bytes));
        let (sender, receiver) = mpsc::channel();
        let channel = ControlChannel::new(receiver);
        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            move |platform| {
                platform.control = Some(channel);
                platform.host = platform.host.with_files(files);
            },
        );
        harness.run_steps(3);
        let reply = call(&mut harness, &sender, "app.open", json!({"source": "os", "paths": [path]}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["result"]["failed"].as_array().map(Vec::len), Some(0), "the show opened: {reply}");
        let show = harness.state().show.as_ref().ok_or("the show started")?;
        assert!(show.agent_started, "a control client's show is the agent's, not the person's");
        Ok(())
    }

    /// A screenshot needs passes to settle before it is issued: an idle window keeps asking for them until it is.
    #[test]
    fn a_screenshot_keeps_an_idle_window_painting_until_it_is_issued() -> Result<(), Box<dyn Error>> {
        let (sender, receiver) = mpsc::channel();
        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| platform.control = Some(ControlChannel::new(receiver)),
        );
        let idle = |harness: &mut egui_kittest::Harness<'static, SlideApp>| {
            (0..600).any(|_| {
                harness.run_steps(1);
                !harness.ctx.has_requested_repaint()
            })
        };
        assert!(idle(&mut harness), "the window goes idle before the request");
        let (request, _reply) = ControlRequest::new("ui.screenshot", json!({}));
        sender.send(request).map_err(|_| "control channel closed")?;
        let unissued =
            |harness: &egui_kittest::Harness<'static, SlideApp>| harness.state().control.as_ref().is_some_and(|c| c.captures.any_unissued());
        harness.run_steps(1);
        assert!(unissued(&harness), "the request is admitted and settling");
        for _ in 0..600 {
            if !unissued(&harness) {
                break;
            }
            assert!(harness.ctx.has_requested_repaint(), "a settling screenshot asks for the next pass");
            std::thread::sleep(std::time::Duration::from_millis(2));
            harness.run_steps(1);
        }
        assert!(!unissued(&harness), "the capture was issued");
        Ok(())
    }

    /// A key whose press changes the show (blanks it, ends it) still gets its own release and answers ok, as a user's
    /// key does; only input queued behind it for the earlier state is withdrawn.
    #[test]
    fn a_key_that_changes_the_show_completes_and_the_next_one_applies() -> Result<(), Box<dyn Error>> {
        let (sender, receiver) = mpsc::channel();
        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| platform.control = Some(ControlChannel::new(receiver)),
        );
        harness.state_mut().start_show(0, false);
        harness.run_steps(3);
        let input = |harness: &mut egui_kittest::Harness<'static, SlideApp>, method: &str, params: Value| -> Result<Value, Box<dyn Error>> {
            let (request, reply) = ControlRequest::new(method, params);
            sender.send(request).map_err(|_| "control channel closed")?;
            for _ in 0..30 {
                harness.run_steps(1);
                if let Ok(answer) = reply.try_recv() {
                    return Ok(answer);
                }
            }
            Err(format!("{method} was not answered").into())
        };
        let show = |harness: &egui_kittest::Harness<'static, SlideApp>| harness.state().show.as_ref().map(crate::show::Show::input_state);
        let before = show(&harness).ok_or("the show runs")?;
        let reply = input(&mut harness, "ui.key", json!({"key": "B"}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        let blanked = show(&harness).ok_or("the show still runs")?;
        assert!(blanked.blank.is_some() && before.blank.is_none(), "the key blanked the show");
        let reply = input(&mut harness, "ui.key", json!({"key": "B"}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(show(&harness).is_some_and(|state| state.blank.is_none()), "the next key applied to the blanked show");
        let reply = input(&mut harness, "show.end", json!({}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(show(&harness).is_none_or(|state| state.ended), "Escape ended the show");
        Ok(())
    }

    /// Alt+F opens the File view on Home and Down walks the side menu from there, as a user's keys do: the next page
    /// shows and has the focus.
    #[test]
    fn file_view_keys_walk_on_from_the_shown_page() -> Result<(), Box<dyn Error>> {
        let (sender, receiver) = mpsc::channel();
        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| platform.control = Some(ControlChannel::new(receiver)),
        );
        harness.run_steps(3);
        let input = |harness: &mut egui_kittest::Harness<'static, SlideApp>, params: Value| -> Result<Value, Box<dyn Error>> {
            let (request, reply) = ControlRequest::new("ui.key", params);
            sender.send(request).map_err(|_| "control channel closed")?;
            for _ in 0..30 {
                harness.run_steps(1);
                if let Ok(answer) = reply.try_recv() {
                    return Ok(answer);
                }
            }
            Err("ui.key was not answered".into())
        };
        let reply = input(&mut harness, json!({"key": "F", "alt": true}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        let reply = input(&mut harness, json!({"key": "Down"}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        harness.run_steps(3);
        let page = harness.state().backstage.as_ref().map(|backstage| backstage.page);
        assert_eq!(page, Some(crate::backstage::Page::New), "Down moves on from Home");
        let new = harness.get_by_role_and_label(egui::accesskit::Role::Button, crate::backstage::Page::New.label());
        assert!(new.is_focused(), "the page Down reached has the focus");
        Ok(())
    }

    /// Sends its request as the first pass of the next frame begins, and runs that frame twice: the request arrives
    /// after the frame took its requests, and the transport's wake went to the first pass.
    struct ArriveInRerunFrame(Option<(mpsc::Sender<ControlRequest>, ControlRequest)>);

    impl egui::Plugin for ArriveInRerunFrame {
        fn debug_name(&self) -> &'static str {
            "control request arriving in a rerun frame"
        }

        fn on_begin_pass(&mut self, ui: &mut egui::Ui) {
            if let Some((sender, request)) = self.0.take() {
                let _ = sender.send(request);
                ui.ctx().request_discard("a request arriving in a frame that runs twice");
            }
        }
    }

    /// A request that arrives after the frame took its requests, in a frame that runs twice, is answered by a window at
    /// rest: eframe runs a frame only for a wake at most one pass old, so the frame that left the request waiting asks
    /// for the next one itself.
    #[test]
    fn a_request_arriving_in_a_frame_that_runs_twice_is_answered() -> Result<(), Box<dyn Error>> {
        let (sender, receiver) = mpsc::channel();
        let mut session = deckcraft_engine::Session::with_new();
        deckcraft_engine::sample::open_sample(&mut session)?;
        let mut harness = harness_with(
            session,
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| platform.control = Some(ControlChannel::new(receiver)),
        );
        harness.run_steps(30);
        let wakes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = wakes.clone();
        harness.ctx.set_request_repaint_callback(move |info| {
            if let Ok(mut wakes) = sink.lock() {
                wakes.push(info.current_cumulative_pass_nr);
            }
        });
        let (request, reply) = ControlRequest::new("ui.inspect", json!({}));
        harness.ctx.add_plugin(ArriveInRerunFrame(Some((sender.clone(), request))));
        // The frames eframe runs: the one the transport's wake started, then one for each wake it keeps.
        for _ in 0..30 {
            harness.step();
            if let Ok(answer) = reply.try_recv() {
                assert_eq!(answer["ok"], true, "{answer}");
                return Ok(());
            }
            let now = harness.ctx.cumulative_pass_nr();
            if !wakes.lock().map_err(|_| "wakes")?.drain(..).any(|nr| now <= nr + 1) {
                break;
            }
        }
        Err("the request was left waiting with no frame to take it".into())
    }

    /// A pass shows the command states of every request taken before it: a diagram inserted in the same frame as the
    /// switch to its tab leaves Change Colors enabled there, and a labelled click opens its colour menu.
    #[test]
    fn requests_run_before_the_frame_takes_its_command_states() -> Result<(), Box<dyn Error>> {
        let (sender, receiver) = mpsc::channel();
        let mut session = deckcraft_engine::Session::with_new();
        deckcraft_engine::sample::open_sample(&mut session)?;
        let mut harness = harness_with(
            session,
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| platform.control = Some(ControlChannel::new(receiver)),
        );
        harness.run_steps(3);
        let input = |harness: &mut egui_kittest::Harness<'static, SlideApp>, method: &str, params: Value| -> Result<Value, Box<dyn Error>> {
            let (request, reply) = ControlRequest::new(method, params);
            sender.send(request).map_err(|_| "control channel closed")?;
            for _ in 0..30 {
                harness.run_steps(1);
                if let Ok(answer) = reply.try_recv() {
                    return Ok(answer);
                }
            }
            Err(format!("{method} was not answered").into())
        };
        // Both requests are in the channel when the frame starts, so both are taken before its passes.
        let smartart = json!({"command": "insert.smartArt", "params": {"kind": "process", "items": ["Plan", "Shoot", "Edit"]}});
        let (insert, inserted) = ControlRequest::new("engine.execute", smartart);
        let (tab, shown) = ControlRequest::new("ui.set", json!({"tab": "SmartArt Design"}));
        sender.send(insert).map_err(|_| "control channel closed")?;
        sender.send(tab).map_err(|_| "control channel closed")?;
        harness.run_steps(1);
        for reply in [inserted.try_recv()?, shown.try_recv()?] {
            assert_eq!(reply["ok"], true, "{reply}");
        }
        let reply = input(&mut harness, "ui.click", json!({"label": "Change Colors"}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        harness.run_steps(3);
        assert!(harness.query_by_label("Colorful").is_some(), "the colour menu is open");
        Ok(())
    }

    /// The protocol's flat `ui.drag {x, y, toX, toY}` still drags, as the library's `{from, to}` does: scripts written
    /// for it keep working.
    #[test]
    fn a_flat_drag_is_taken_as_from_and_to() -> Result<(), Box<dyn Error>> {
        let (sender, receiver) = mpsc::channel();
        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| platform.control = Some(ControlChannel::new(receiver)),
        );
        harness.run_steps(3);
        let mut drag = |params: Value| -> Result<Value, Box<dyn Error>> {
            let (request, reply) = ControlRequest::new("ui.drag", params);
            sender.send(request).map_err(|_| "control channel closed")?;
            for _ in 0..60 {
                harness.run_steps(1);
                if let Ok(answer) = reply.try_recv() {
                    return Ok(answer);
                }
            }
            Err("ui.drag was not answered".into())
        };
        let flat = drag(json!({"x": 300, "y": 300, "toX": 700, "toY": 350, "steps": 4}))?;
        assert_eq!(flat["ok"], true, "the flat form drags: {flat}");
        let split = drag(json!({"from": {"x": 300, "y": 450}, "to": {"x": 700, "y": 500}, "steps": 4}))?;
        assert_eq!(split["ok"], true, "the library's form drags: {split}");
        let missing = drag(json!({"x": 300, "y": 300, "toX": 700}))?;
        assert_ne!(missing["ok"], true, "a flat drag without its end's y is refused: {missing}");
        assert!(missing.to_string().contains("toY"), "the refusal names the missing coordinate: {missing}");
        Ok(())
    }

    /// A request from a client's own thread is answered by the UI thread's frame: the connection thread only
    /// forwards it and asks for a repaint, so it never touches a running pass's state.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_split_batch_with_undo_keeps_the_same_single_undo_step() {
        let setup = || {
            let mut session = deckcraft_engine::Session::with_new();
            session.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 80, 40]})).expect("shape");
            crate::test_harness::test_app(session, crate::Services::default())
        };
        let save_path = std::env::temp_dir().join(format!("deckcraft-split-batch-{}.deckcraft", std::process::id()));
        let batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "edit.undo"},
            {"id": "file.save", "params": {"path": save_path.to_string_lossy()}},
            {"id": "slide.new", "params": {}}
        ]}});
        let mut plain = setup();
        let _ = run_control_command(&mut plain, &batch);
        let mut split = setup();
        let doc = split.session.active().expect("deck").doc.clone();
        let uid = split.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        split.show = Some(show);
        let _ = run_control_command(&mut split, &batch);
        assert_eq!(split.session.active().expect("deck").doc.slides.len(), 2, "the batch ran");
        assert_eq!(
            split.session.active().expect("deck").history.undo.len(),
            plain.session.active().expect("deck").history.undo.len(),
            "a split batch must not add an undo step over a non-split batch"
        );
        assert_eq!(plain.session.active().expect("deck").history.undo.len(), 1, "the batch is one undo step");

        let mut empty = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        let doc = empty.session.active().expect("deck").doc.clone();
        let uid = empty.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        empty.show = Some(show);
        let _ = run_control_command(&mut empty, &batch);
        assert_eq!(empty.session.active().expect("deck").doc.slides.len(), 2, "the prefix's failed undo still lets the batch run");
        assert_eq!(empty.session.active().expect("deck").history.undo.len(), 1, "the batch leaves one undo step");
        empty.session.execute("edit.undo", &json!({})).expect("undo");
        assert_eq!(empty.session.active().expect("deck").doc.slides.len(), 1, "one undo restores the pre-batch presentation");
        let _ = std::fs::remove_file(save_path);
    }

    /// A batch that undoes a slide deletion before exporting validates the export's slide range
    /// against the undone document: the preflight simulator now applies the undo prefix instead
    /// of reading the pre-undo slide count.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_export_after_an_undo_prefix_validates_the_restored_slide_count() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.execute("slide.new", &json!({})).expect("second slide");
        app.session.execute("slide.delete", &json!({"index": 1})).expect("delete");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 1);
        let doc = app.session.active().expect("deck").doc.clone();
        let uid = app.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        app.show = Some(show);
        let pdf = std::env::temp_dir().join(format!("deckcraft-undo-export-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&pdf);
        let batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "edit.undo"},
            {"id": "file.export", "params": {"path": pdf.to_string_lossy(), "format": "pdf", "slides": "2"}}
        ]}});
        let Reply::Done(reply) = run_control_command(&mut app, &batch) else { panic!("expected a direct reply") };
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(pdf.exists(), "the export ran after the undo restored the second slide: {reply}");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 2, "the undo restored the slide");
        let _ = std::fs::remove_file(pdf);
    }

    /// A coalesced whole-notes write equal to the slide's existing notes is a no-op in the
    /// engine, so the simulator must not add a prefix history entry that makes two undos restore
    /// a one-slide deck and refuse the later two-slide export.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_coalesced_notes_body_noop_keeps_the_simulated_history_matching_execution() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.execute("slide.new", &json!({})).expect("second slide");
        app.session.execute("slide.delete", &json!({"index": 1})).expect("delete");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 1);
        let doc = app.session.active().expect("deck").doc.clone();
        let uid = app.session.active().expect("deck").uid;
        let notes = serde_json::to_value(&doc.slides[0].notes).expect("notes body");
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        app.show = Some(show);
        let save_path = std::env::temp_dir().join(format!("deckcraft-notes-noop-save-{}.deckcraft", std::process::id()));
        let pdf = std::env::temp_dir().join(format!("deckcraft-notes-noop-export-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&save_path);
        let _ = std::fs::remove_file(&pdf);
        let batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "edit.undo"},
            {"id": "edit.redo"},
            {"id": "slide.notes", "params": {"index": 0, "body": notes, "coalesce": true}},
            {"id": "file.save", "params": {"path": save_path.to_string_lossy()}},
            {"id": "edit.undo"},
            {"id": "edit.undo"},
            {"id": "file.export", "params": {"path": pdf.to_string_lossy(), "format": "pdf", "slides": "2"}}
        ]}});
        let Reply::Done(reply) = run_control_command(&mut app, &batch) else { panic!("expected a direct reply") };
        assert_eq!(reply["ok"], true, "the no-op notes write adds no history entry: {reply}");
        assert!(pdf.exists(), "the export of slide 2 ran: {reply}");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 2);
        let _ = std::fs::remove_file(save_path);
        let _ = std::fs::remove_file(pdf);
    }

    /// An unmodeled document-replacing prefix command (`shape.insert`) still records the prefix's
    /// undo entry, so the simulator's slide count after two undos matches execution.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_unmodeled_prefix_edit_keeps_the_simulated_history_matching_execution() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.execute("slide.new", &json!({})).expect("second slide");
        let doc = app.session.active().expect("deck").doc.clone();
        let uid = app.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        app.show = Some(show);
        let save_path = std::env::temp_dir().join(format!("deckcraft-prefix-shape-save-{}.deckcraft", std::process::id()));
        let pdf = std::env::temp_dir().join(format!("deckcraft-prefix-shape-export-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&save_path);
        let _ = std::fs::remove_file(&pdf);
        let batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "edit.undo"},
            {"id": "edit.redo"},
            {"id": "shape.insert", "params": {"preset": "rect"}},
            {"id": "file.save", "params": {"path": save_path.to_string_lossy()}},
            {"id": "edit.undo"},
            {"id": "edit.undo"},
            {"id": "file.export", "params": {"path": pdf.to_string_lossy(), "format": "pdf", "slides": "2"}}
        ]}});
        let Reply::Done(reply) = run_control_command(&mut app, &batch) else { panic!("expected a direct reply") };
        assert_eq!(reply["ok"], true, "shape.insert in the prefix adds its history entry: {reply}");
        assert!(pdf.exists(), "the export of slide 2 ran: {reply}");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 2);
        let _ = std::fs::remove_file(save_path);
        let _ = std::fs::remove_file(pdf);
    }

    /// Settlement obeys the engine's undo step limit: the oldest step is evicted when the stack
    /// is full, so the simulator's undos reach the same slide count execution does.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn settlement_evicts_oldest_history_at_the_engine_limit_before_undos() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.execute("slide.new", &json!({})).expect("second slide");
        app.session.execute("slide.rename", &json!({"index": 0, "name": "one"})).expect("rename");
        app.session.execute("slide.rename", &json!({"index": 0, "name": "two"})).expect("rename");
        app.session.active_mut().expect("deck").history.limit = 3;
        assert_eq!(app.session.active().expect("deck").history.undo.len(), 3);
        let doc = app.session.active().expect("deck").doc.clone();
        let uid = app.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        app.show = Some(show);
        let save_path = std::env::temp_dir().join(format!("deckcraft-limit-save-{}.deckcraft", std::process::id()));
        let pdf = std::env::temp_dir().join(format!("deckcraft-limit-export-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&save_path);
        let _ = std::fs::remove_file(&pdf);
        let batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "file.save", "params": {"path": save_path.to_string_lossy()}},
            {"id": "edit.undo"},
            {"id": "edit.undo"},
            {"id": "edit.undo"},
            {"id": "edit.undo"},
            {"id": "file.export", "params": {"path": pdf.to_string_lossy(), "format": "pdf", "slides": "2"}}
        ]}});
        let Reply::Done(reply) = run_control_command(&mut app, &batch) else { panic!("expected a direct reply") };
        assert_eq!(reply["ok"], true, "the evicted oldest step is not restored by the undos: {reply}");
        assert!(pdf.exists(), "the export of slide 2 ran: {reply}");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 2);
        let _ = std::fs::remove_file(save_path);
        let _ = std::fs::remove_file(pdf);
    }

    /// A batch whose saveAs path establishes the destination accepts a following pathless save
    /// without treating it as a picker request that would refuse the staged take's settlement.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_batch_save_as_destination_carries_to_a_later_pathless_save() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        let doc = app.session.active().expect("deck").doc.clone();
        let uid = app.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        app.show = Some(show);
        let save_path = std::env::temp_dir().join(format!("deckcraft-batch-saveas-{}.deckcraft", std::process::id()));
        let _ = std::fs::remove_file(&save_path);
        let batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "file.saveAs", "params": {"path": save_path.to_string_lossy()}},
            {"id": "file.save", "params": {}}
        ]}});
        let Reply::Done(reply) = run_control_command(&mut app, &batch) else { panic!("expected a direct reply") };
        assert_eq!(reply["ok"], true, "the saveAs path is the later save's destination: {reply}");
        assert!(save_path.exists(), "the saves ran: {reply}");
        let _ = std::fs::remove_file(&save_path);
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        let doc = app.session.active().expect("deck").doc.clone();
        let uid = app.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        app.show = Some(show);
        let batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "file.save", "params": {}},
            {"id": "file.saveAs", "params": {"path": save_path.to_string_lossy()}}
        ]}});
        let Reply::Done(reply) = run_control_command(&mut app, &batch) else { panic!("expected a direct reply") };
        assert_eq!(reply["ok"], false, "a pathless save before any destination still refuses the take: {reply}");
    }

    /// A redo in the same batch as an undo returns to the earlier document before the export is
    /// validated: ignoring the redo would admit an export whose slide range the settled deck lacks.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_export_after_undo_and_redo_validates_the_redone_slide_count() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.execute("slide.new", &json!({})).expect("second slide");
        app.session.execute("slide.delete", &json!({"index": 1})).expect("delete");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 1);
        let doc = app.session.active().expect("deck").doc.clone();
        let uid = app.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        app.show = Some(show);
        let pdf = std::env::temp_dir().join(format!("deckcraft-redo-export-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&pdf);
        let batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "edit.undo"},
            {"id": "edit.redo"},
            {"id": "file.export", "params": {"path": pdf.to_string_lossy(), "format": "pdf", "slides": "2"}}
        ]}});
        let Reply::Done(reply) = run_control_command(&mut app, &batch) else { panic!("expected a direct reply") };
        assert_eq!(reply["ok"], false, "the export of slide 2 is refused after the redo: {reply}");
        assert!(!pdf.exists(), "the refused export wrote no PDF");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 1, "nothing ran");
        assert!(app.show.as_ref().is_some_and(|show| show.has_unsaved_take()), "the take stays staged");
    }

    /// Inner batch commands do not push undo entries: `slide.new` then `edit.undo` reverses the
    /// document's earlier deletion, so the export of the restored second slide is admitted.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_batch_local_slide_edit_is_not_an_undo_entry() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.execute("slide.new", &json!({})).expect("second slide");
        app.session.execute("slide.delete", &json!({"index": 1})).expect("delete");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 1);
        let doc = app.session.active().expect("deck").doc.clone();
        let uid = app.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        app.show = Some(show);
        let pdf = std::env::temp_dir().join(format!("deckcraft-inner-edit-export-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&pdf);
        let batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "slide.new", "params": {}},
            {"id": "edit.undo"},
            {"id": "file.export", "params": {"path": pdf.to_string_lossy(), "format": "pdf", "slides": "2"}}
        ]}});
        let Reply::Done(reply) = run_control_command(&mut app, &batch) else { panic!("expected a direct reply") };
        assert_eq!(reply["ok"], true, "the undo restores the earlier two-slide document: {reply}");
        assert!(pdf.exists(), "the export of slide 2 ran: {reply}");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 2, "the earlier two-slide document is restored");
        let _ = std::fs::remove_file(pdf);
    }

    /// Settling the staged take pushes one undo entry holding the pre-settlement document, so an
    /// undo after the save consumes that entry and the export still sees both slides.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_export_after_a_settling_save_and_undo_accounts_for_the_settlement_entry() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.execute("slide.new", &json!({})).expect("second slide");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 2);
        let doc = app.session.active().expect("deck").doc.clone();
        let uid = app.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        app.show = Some(show);
        let save_path = std::env::temp_dir().join(format!("deckcraft-settled-save-{}.deckcraft", std::process::id()));
        let pdf = std::env::temp_dir().join(format!("deckcraft-settled-export-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&save_path);
        let _ = std::fs::remove_file(&pdf);
        let batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "file.save", "params": {"path": save_path.to_string_lossy()}},
            {"id": "edit.undo"},
            {"id": "file.export", "params": {"path": pdf.to_string_lossy(), "format": "pdf", "slides": "2"}}
        ]}});
        let Reply::Done(reply) = run_control_command(&mut app, &batch) else { panic!("expected a direct reply") };
        assert_eq!(reply["ok"], true, "the undo after the save consumes the settlement entry: {reply}");
        assert!(save_path.exists(), "the save ran: {reply}");
        assert!(pdf.exists(), "the export of slide 2 ran: {reply}");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 2, "the undo restored the two-slide document");
        let _ = std::fs::remove_file(save_path);
        let _ = std::fs::remove_file(pdf);
    }

    /// An open pointer drag that changed the document is finalized into its own undo entry before
    /// the take settles, so two undos after the settlement still leave both slides for the export.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_open_drag_adds_its_undo_entry_before_the_take_settlement() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.execute("slide.new", &json!({})).expect("second slide");
        let pre_drag = app.session.active().expect("deck").doc.clone();
        let selection = app.session.active().expect("deck").selection.clone();
        {
            let state = app.session.active_mut().expect("deck");
            state.doc = Arc::new((*pre_drag).clone());
            state.interaction = Some(deckcraft_engine::Interaction { label: "Drag".into(), doc: pre_drag, selection, vertex_kind: None });
        }
        let doc = app.session.active().expect("deck").doc.clone();
        let uid = app.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        app.show = Some(show);
        let save_path = std::env::temp_dir().join(format!("deckcraft-open-drag-save-{}.deckcraft", std::process::id()));
        let pdf = std::env::temp_dir().join(format!("deckcraft-open-drag-export-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&save_path);
        let _ = std::fs::remove_file(&pdf);
        let batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "file.save", "params": {"path": save_path.to_string_lossy()}},
            {"id": "edit.undo"},
            {"id": "edit.undo"},
            {"id": "file.export", "params": {"path": pdf.to_string_lossy(), "format": "pdf", "slides": "2"}}
        ]}});
        let Reply::Done(reply) = run_control_command(&mut app, &batch) else { panic!("expected a direct reply") };
        assert_eq!(reply["ok"], true, "the drag's undo entry keeps both slides through the undos: {reply}");
        assert!(save_path.exists(), "the save ran: {reply}");
        assert!(pdf.exists(), "the export of slide 2 ran: {reply}");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 2, "the drag entry and settlement entry were undone");
        let _ = std::fs::remove_file(save_path);
        let _ = std::fs::remove_file(pdf);
    }

    /// A prefix that undoes a notes edit leaves the reduced slide state unchanged but the document
    /// identity different, so the engine still records the prefix's undo entry before the take
    /// settles; the later undos and the export then match execution.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_undo_prefix_after_a_notes_edit_keeps_the_engines_history_boundary() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.execute("slide.new", &json!({})).expect("second slide");
        app.session.execute("slide.notes", &json!({"index": 1, "text": "speaker note"})).expect("notes");
        let doc = app.session.active().expect("deck").doc.clone();
        let uid = app.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        app.show = Some(show);
        let save_path = std::env::temp_dir().join(format!("deckcraft-notes-prefix-save-{}.deckcraft", std::process::id()));
        let pdf = std::env::temp_dir().join(format!("deckcraft-notes-prefix-export-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&save_path);
        let _ = std::fs::remove_file(&pdf);
        let batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "edit.undo"},
            {"id": "file.save", "params": {"path": save_path.to_string_lossy()}},
            {"id": "edit.undo"},
            {"id": "edit.undo"},
            {"id": "file.export", "params": {"path": pdf.to_string_lossy(), "format": "pdf", "slides": "2"}}
        ]}});
        let Reply::Done(reply) = run_control_command(&mut app, &batch) else { panic!("expected a direct reply") };
        assert_eq!(reply["ok"], true, "the notes-edit prefix adds its history entry: {reply}");
        assert!(save_path.exists(), "the save ran: {reply}");
        assert!(pdf.exists(), "the export of slide 2 ran: {reply}");
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 2, "two undos leave the two-slide document");
        let _ = std::fs::remove_file(save_path);
        let _ = std::fs::remove_file(pdf);
    }

    /// The Quick Access Toolbar and other direct callers share the split: a batch that undoes an
    /// edit before saving must not let its own undo revert the newly committed take.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_direct_batch_runs_its_undo_before_the_take_settles() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        let rect = app.session.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 80, 40]})).expect("shape")["id"]
            .as_u64()
            .expect("id") as u32;
        let doc = app.session.active().expect("deck").doc.clone();
        let uid = app.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        app.show = Some(show);
        let save_path = std::env::temp_dir().join(format!("deckcraft-direct-split-{}.deckcraft", std::process::id()));
        let batch = json!({"commands": [
            {"id": "edit.undo"},
            {"id": "file.save", "params": {"path": save_path.to_string_lossy()}},
            {"id": "slide.new", "params": {}}
        ]});
        let reply = app.run("edit.batch", batch).expect("batch");
        assert_eq!(reply["ran"], 3, "{reply}");
        assert!(reply["failed"].as_array().is_some_and(Vec::is_empty), "{reply}");
        // The undo ran before the take committed: the saved deck has no rect and carries the
        // committed take timing instead of the undo reverting the take commit.
        let bytes = std::fs::read(&save_path).expect("saved deck");
        let saved = deckcraft_engine::cmd::file::loaded_file("saved.deckcraft", &bytes).expect("load saved").doc;
        assert_eq!(saved.slides.len(), 1, "the save ran before slide.new");
        assert!(!saved.slides[0].shapes.iter().any(|s| s.id.0 == rect), "the batch undo removed the rect before saving");
        assert_eq!(
            saved.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms),
            Some(1000),
            "the take committed after the undo and before the save"
        );
        let live = app.session.active().expect("deck").doc.clone();
        assert_eq!(live.slides.len(), 2, "the suffix after the save still ran");
        assert_eq!(live.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms), Some(1000));
        let _ = std::fs::remove_file(save_path);
    }

    #[test]
    fn a_nested_batch_with_undo_runs_before_take_settlement() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 80, 40]})).expect("shape");
        let doc = app.session.active().expect("deck").doc.clone();
        let uid = app.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        app.show = Some(show);
        let save_path = std::env::temp_dir().join(format!("deckcraft-nested-split-{}.deckcraft", std::process::id()));
        let batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "edit.batch", "params": {"commands": [
                {"id": "edit.undo"},
                {"id": "file.save", "params": {"path": save_path.to_string_lossy()}},
                {"id": "slide.new", "params": {}}
            ]}}
        ]}});
        let Reply::Done(reply) = run_control_command(&mut app, &batch) else { panic!("expected a direct reply") };
        assert_eq!(reply["result"]["ran"], 1, "one outer command counts once after the nested split: {reply}");
        assert_eq!(
            app.session.active().expect("deck").doc.slides[0].transition.as_ref().and_then(|t| t.advance_after_ms),
            Some(1000),
            "the nested undo runs before the take settles"
        );
        assert_eq!(app.session.active().expect("deck").doc.slides.len(), 2, "the suffix after the nested save also runs");

        let mut invalid = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        invalid.session.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 80, 40]})).expect("shape");
        let doc = invalid.session.active().expect("deck").doc.clone();
        let uid = invalid.session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        show.last_now = 1.0;
        invalid.show = Some(show);
        let invalid_batch = json!({"command": "edit.batch", "params": {"commands": [
            {"id": "edit.batch", "params": {"commands": [
                {"id": "edit.undo"},
                {},
                {"id": "file.save", "params": {"path": save_path.to_string_lossy()}}
            ]}}
        ]}});
        let Reply::Done(reply) = run_control_command(&mut invalid, &invalid_batch) else { panic!("expected a direct reply") };
        assert_eq!(reply["ok"], true, "the outer batch reports the failed nested entry: {reply}");
        assert!(invalid.show.is_some(), "an invalid nested batch does not settle the take");
        assert_eq!(invalid.session.active().expect("deck").doc.slides.len(), 1, "nothing in the invalid nested batch ran");
        let _ = std::fs::remove_file(save_path);
    }

    #[test]
    fn remote_show_end_does_not_settle_a_staged_take() -> Result<(), Box<dyn Error>> {
        let (sender, receiver) = mpsc::channel();
        let channel = ControlChannel::new(receiver);
        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| platform.control = Some(channel),
        );
        harness.run_steps(2);
        let doc = harness.state().session.active().expect("deck").doc.clone();
        let uid = harness.state().session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        harness.state_mut().show = Some(show);
        let reply = call(&mut harness, &sender, "show.end", json!({}))?;
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(harness.state().show.is_some(), "the staged take stays open");
        let reply = call(&mut harness, &sender, "engine.execute", json!({"command": "show.end"}))?;
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(harness.state().show.is_some(), "the command alias also keeps the staged take open");
        Ok(())
    }

    #[test]
    fn export_format_is_normalized_for_execution() {
        let mut params = json!({"format": "PPTX"});
        normalize_export_format("file.export", &mut params);
        assert_eq!(params["format"], "pptx");
    }

    #[test]
    fn refused_save_format_does_not_settle_a_staged_take() -> Result<(), Box<dyn Error>> {
        let (sender, receiver) = mpsc::channel();
        let channel = ControlChannel::new(receiver);
        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| platform.control = Some(channel),
        );
        harness.run_steps(2);
        let doc = harness.state().session.active().expect("deck").doc.clone();
        let uid = harness.state().session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        harness.state_mut().show = Some(show);
        let path = std::env::temp_dir().join(format!("deckcraft-refused-save-{}.pptx", std::process::id()));
        let reply = call(
            &mut harness,
            &sender,
            "engine.execute",
            json!({"command": "file.save", "params": {"path": path.to_string_lossy(), "format": "deckcraft"}}),
        )?;
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(harness.state().show.is_some(), "a refused save leaves the take staged");
        assert!(!path.exists(), "no file was written");
        let png = std::env::temp_dir().join(format!("deckcraft-refused-image-{}.png", std::process::id()));
        let reply = call(&mut harness, &sender, "engine.execute", json!({"command": "file.save", "params": {"path": png.to_string_lossy()}}))?;
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(harness.state().show.is_some(), "an image save target is refused before settlement");
        assert!(!png.exists(), "no image file was written");
        Ok(())
    }

    #[test]
    fn page_save_preflight_validates_the_suggested_extension() {
        assert_eq!(
            resolved_save_target(true, None, None, Some("deck.pptm"), Some("Deck")),
            Some(("Deck.pptx".to_string(), Some("pptx".to_string())))
        );
        assert_eq!(
            resolved_save_target(true, None, None, Some("deck.deckcraft"), Some("Deck")),
            Some(("deck.deckcraft".to_string(), Some("deckcraft".to_string())))
        );
        assert_eq!(
            resolved_save_target(false, None, None, Some("deck.pptm"), Some("Deck")),
            Some(("deck.pptm".to_string(), None)),
            "only host-routed saves convert an unwritable extension"
        );
        assert!(deckcraft_engine::cmd::file::check_save_target("deck.pptm", None).is_err());
    }

    #[test]
    fn desktop_save_copy_target_is_refused_before_take_settlement() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        let uid = app.session.active().expect("deck").uid;
        app.session.active_mut().expect("deck").path = Some("/tmp/deck.pptm".into());
        assert!(check_document_save_path(&app, uid).is_err(), "a refused original has no authorized destination to settle a take for");
    }

    #[test]
    fn image_export_does_not_settle_a_staged_take() -> Result<(), Box<dyn Error>> {
        let (sender, receiver) = mpsc::channel();
        let channel = ControlChannel::new(receiver);
        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| platform.control = Some(channel),
        );
        harness.run_steps(2);
        let doc = harness.state().session.active().expect("deck").doc.clone();
        let uid = harness.state().session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        harness.state_mut().show = Some(show);
        let path = std::env::temp_dir().join(format!("deckcraft-image-export-{}.png", std::process::id()));
        let reply = call(
            &mut harness,
            &sender,
            "engine.execute",
            json!({"command": "file.export", "params": {"path": path.to_string_lossy(), "format": "png"}}),
        )?;
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(harness.state().show.is_some(), "an image export never commits/releases the take");
        let path2 = std::env::temp_dir().join(format!("deckcraft-image-export-app-{}.png", std::process::id()));
        let reply = call(&mut harness, &sender, "app.export", json!({"path": path2.to_string_lossy(), "format": "png"}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(harness.state().show.is_some(), "app.export image also leaves the take staged");
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(path2);
        Ok(())
    }

    #[test]
    fn direct_close_does_not_settle_a_staged_take() -> Result<(), Box<dyn Error>> {
        let (sender, receiver) = mpsc::channel();
        let channel = ControlChannel::new(receiver);
        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| platform.control = Some(channel),
        );
        harness.run_steps(2);
        let doc = harness.state().session.active().expect("deck").doc.clone();
        let uid = harness.state().session.active().expect("deck").uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        harness.state_mut().show = Some(show);
        let reply = call(&mut harness, &sender, "engine.execute", json!({"command": "file.close"}))?;
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(harness.state().show.is_some(), "the staged take stays open");
        assert!(harness.state().session.active().is_some(), "the presentation stays open");
        Ok(())
    }

    #[test]
    fn pending_save_blocks_quit_without_closing_the_staged_take() -> Result<(), Box<dyn Error>> {
        let files = std::sync::Arc::new(craft::host::ScriptedFiles::held().in_browser());
        let (sender, receiver) = mpsc::channel();
        let channel = ControlChannel::new(receiver);
        let installed = files.clone();
        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            move |platform| {
                platform.control = Some(channel);
                platform.host = platform.host.with_files(installed);
            },
        );
        harness.run_steps(2);
        harness.state_mut().session.execute("slide.new", &json!({})).unwrap();
        let uid = harness.state().session.active().expect("deck").uid;
        assert!(matches!(harness.state_mut().save_document(uid), crate::app::files::SaveOutcome::Pending));
        let doc = harness.state().session.active().expect("deck").doc.clone();
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        harness.state_mut().show = Some(show);
        let reply = call(&mut harness, &sender, "app.quit", json!({"save": true}))?;
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(harness.state().show.is_some(), "a pending save keeps the staged take open");
        let reply = call(&mut harness, &sender, "app.save", json!({}))?;
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(harness.state().show.is_some(), "app.save refuses before settling the staged take");
        Ok(())
    }

    /// A pending save refuses the save that would settle the take, and the status bar names the
    /// reason: a locally fired command discards its returned error, so nothing else shows it.
    #[test]
    fn a_pending_save_names_its_refusal_in_the_status_bar() -> Result<(), Box<dyn Error>> {
        let files = std::sync::Arc::new(craft::host::ScriptedFiles::held().in_browser());
        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            move |platform| platform.host = platform.host.with_files(files),
        );
        harness.run_steps(2);
        let uid = harness.state().session.active().expect("deck").uid;
        assert!(matches!(harness.state_mut().save_document(uid), crate::app::files::SaveOutcome::Pending));
        let doc = harness.state().session.active().expect("deck").doc.clone();
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        harness.state_mut().show = Some(show);
        let path = std::env::temp_dir().join("deckcraft-pending-save-status.deckcraft");
        let refused = harness.state_mut().run("file.save", json!({"path": path.to_string_lossy()}));
        assert!(refused.is_err(), "a pending save refuses the save that would settle the take: {refused:?}");
        let status = harness.state().fresh_status().map(str::to_owned);
        assert!(status.as_deref().is_some_and(|message| message.contains("still waiting")), "the refusal is shown: {status:?}");
        assert!(harness.state().show.is_some(), "the refused save leaves the take staged");
        Ok(())
    }

    #[test]
    fn refused_save_and_quit_leaves_the_staged_take_open() -> Result<(), Box<dyn Error>> {
        let (sender, receiver) = mpsc::channel();
        let channel = ControlChannel::new(receiver);
        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |platform| platform.control = Some(channel),
        );
        harness.run_steps(2);
        harness.state_mut().control_roots = Some(deckcraft_engine::file_access::AutomationRoots::none());
        let doc = harness.state().session.active().expect("deck").doc.clone();
        let uid = harness.state().session.active().expect("deck").uid;
        harness.state_mut().session.active_mut().expect("deck").path = Some("/tmp/deckcraft-refused-quit.deckcraft".into());
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.doc_uid = uid;
        show.rehearse = true;
        harness.state_mut().show = Some(show);
        let reply = call(&mut harness, &sender, "app.quit", json!({"save": true}))?;
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(harness.state().show.is_some(), "the staged take stays open after a refused quit save");
        let reply = call(&mut harness, &sender, "ui.dialog.open", json!({"id": "quit"}))?;
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(harness.state().show.is_some(), "a confined dialog opener cannot settle a take outside the write roots");
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_request_over_the_socket_is_answered_in_the_frame() -> Result<(), Box<dyn Error>> {
        use craft::automation::{client::ControlClient, server};

        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0),
            |_| {},
        );
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let token = craft::automation::security::generate_token()?;
        let (receiver, listening) = server::serve(listener, token.clone(), WindowHost::of(&harness.ctx))?;
        harness.state_mut().control = Some(ControlChannel::new(receiver));
        let addr = listening.addr;
        let notice = "A notice sent over the socket";
        let client = std::thread::spawn(move || {
            ControlClient::connect(addr, &token).map_err(|e| format!("{e:?}"))?.call("ui.notify", json!({"text": notice}))
        });
        let mut frames = 0;
        while !client.is_finished() && frames < 600 {
            harness.run_steps(1);
            std::thread::sleep(std::time::Duration::from_millis(5));
            frames += 1;
        }
        assert!(client.is_finished(), "the frame answered the request");
        client.join().map_err(|_| "the client thread panicked")??;
        harness.run_steps(2);
        assert!(harness.query_by_label(notice).is_some(), "the request ran in the frame");
        Ok(())
    }

    /// `slide.new` consumes the slide id and one shape id per non-footer placeholder of the
    /// resolved layout, keeping the simulated allocator in step with `defaults::new_slide`.
    #[test]
    fn a_simulated_slide_new_consumes_the_layouts_placeholder_ids() {
        let app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        let doc_state = app.session.active().expect("deck");
        let (uid, doc, start) = (doc_state.uid, doc_state.doc.clone(), doc_state.doc.next_id);
        let mut sims: std::collections::HashMap<u64, SlideSim> = std::iter::once((uid, SlideSim::from_doc(&doc, &doc_state.selection))).collect();
        let mut active = 0usize;
        let mut out = Vec::new();
        collect_serializing_targets(&app, "slide.new", &json!({}), &[uid], &mut sims, &mut active, &mut out, false);
        let sim = sims.get(&uid).expect("simulation");
        let placeholders = sim.shapes[1];
        assert!(placeholders > 0, "the default content layout instantiates its placeholders");
        assert_eq!(sim.ids[1], start + 1, "the slide takes the first id");
        assert_eq!(sim.next_id, start + 1 + placeholders as u32, "every placeholder shape consumes an id");
    }

    /// A shape the engine inserts takes an id from the document's allocator, so the simulated
    /// allocator advances with it: a later slide takes the id the engine hands out.
    #[test]
    fn a_simulated_shape_insert_advances_the_allocator() {
        let app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        let doc_state = app.session.active().expect("deck");
        let (uid, doc, start) = (doc_state.uid, doc_state.doc.clone(), doc_state.doc.next_id);
        let mut sims: std::collections::HashMap<u64, SlideSim> = std::iter::once((uid, SlideSim::from_doc(&doc, &doc_state.selection))).collect();
        let mut active = 0usize;
        let mut out = Vec::new();
        collect_serializing_targets(&app, "shape.insert", &json!({"preset": "rect"}), &[uid], &mut sims, &mut active, &mut out, false);
        let sim = sims.get(&uid).expect("simulation");
        assert_eq!(sim.next_id, start + 1, "the inserted shape consumes an id");
    }

    /// `edit.copy` without an explicit scope copies the selected slides when nothing else is
    /// selected, as the engine does, so a later paste is simulated.
    #[test]
    fn a_simulated_copy_without_a_scope_copies_the_selected_slides() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.execute("slide.first", &json!({})).expect("select the first slide");
        let doc_state = app.session.active().expect("deck");
        let (uid, doc) = (doc_state.uid, doc_state.doc.clone());
        let mut sims: std::collections::HashMap<u64, SlideSim> = std::iter::once((uid, SlideSim::from_doc(&doc, &doc_state.selection))).collect();
        let mut active = 0usize;
        let mut out = Vec::new();
        collect_serializing_targets(&app, "edit.copy", &json!({}), &[uid], &mut sims, &mut active, &mut out, false);
        let sim = sims.get(&uid).expect("simulation");
        assert_eq!(sim.clipboard_slides.as_ref().unwrap().len(), 1, "the selected slide reached the simulated clipboard");
    }

    /// A clipboard slide paste adds the copied slides to the simulated document, so an export
    /// validated after it sees the pasted slide count.
    #[test]
    fn a_simulated_slide_paste_adds_the_copied_slides() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.execute("edit.copy", &json!({"scope": "slides"})).expect("copy the slide");
        let copied = app.session.clipboard.slides.len();
        assert!(copied > 0, "the slide reached the clipboard");
        let doc_state = app.session.active().expect("deck");
        let uid = doc_state.uid;
        let before = doc_state.doc.slides.len();
        let mut sim = SlideSim::from_doc(&doc_state.doc, &doc_state.selection);
        sim.clipboard_slides = Some(app.session.clipboard.slides.clone());
        let mut sims: std::collections::HashMap<u64, SlideSim> = std::iter::once((uid, sim)).collect();
        let mut active = 0usize;
        let mut out = Vec::new();
        collect_serializing_targets(&app, "edit.paste", &json!({}), &[uid], &mut sims, &mut active, &mut out, true);
        let sim = sims.get(&uid).expect("simulation");
        assert_eq!(sim.ids.len(), before + copied, "the pasted slides entered the simulated slide list");
        assert_eq!(sim.current, before, "the selection lands on the pasted slide");
        assert_eq!(sim.selected.len(), copied, "the pasted slides are selected");
    }
}
