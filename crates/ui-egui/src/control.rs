//! The app's control method table, shared by transports, agents and tests.
//!
//! Engine edits use `engine.execute`, `engine.key` and `engine.text` (also `ui.text`). Window input uses
//! `craft::automation::synthetic`: `ui.drag`, or `ui.click {hold: true}`, `ui.move`, then `ui.release`,
//! form a drag. Input replies wait for the window host to consume its steps.
//! `app.focusWindow` raises the OS window; `ui.focus` targets a named control.
//! Screenshots resolve the app's window names before entering the library's capture queue.
//! See `docs/control-protocol.md` for the methods and reply shapes.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use craft::automation::control::{ControlChannel, ControlRequest, Reply};
use craft::automation::screenshot::{DocumentId, Finished, ScreenshotParams};
use craft::ui::runtime::windows::{WindowAction, WindowHost};
use deckcraft_engine::{Mods, PointerEvent};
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

/// Run a command from the control channel, keeping the request's file-access grant when it
/// changes subtitle settings or the show instance.
fn run_command(app: &mut SlideApp, id: &str, params: Value) -> Result<Value, String> {
    let roots = deckcraft_engine::file_access::current();
    let before_show = app.show.as_ref().map(|show| show.instance);
    let result = app.run(id, params);
    if result.is_ok() && matches!(id, "show.start" | "show.fromStart" | "show.fromCurrent" | "view.reading") {
        let after_show = app.show.as_ref().map(|show| show.instance);
        if after_show != before_show {
            app.subtitles.remember_start_grant_for(roots, after_show);
        }
    }
    result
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
        "engine.execute" | "ui.menu.invoke" | "command" => {
            let Some(id) = s("command").or(s("id")) else { return err("missing `command`") };
            let params = p.get("params").cloned().filter(|v| !v.is_null()).unwrap_or(json!({}));
            wrap(run_command(app, id, params))
        }
        "engine.commands" => ok(all_commands(app)),
        "document.inspect" => wrap(app.run("document.inspect", json!({}))),
        "ui.inspect" => {
            let mut view = inspect(app, ctx);
            // App status can carry a host model path from a failed startup; a confined caller
            // gets the view without that diagnostic.
            if deckcraft_engine::file_access::current().is_some()
                && let Some(object) = view.as_object_mut()
            {
                object.insert("status".into(), Value::Null);
            }
            ok(view)
        }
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
            // While a show runs or a modal dialog is open, a physical key reaches the show or the
            // dialog, not the session behind it, so queue the key as window input there, as `ui.key`
            // does (#2775). Sending it to the session instead would answer `handled` for acting on
            // the document behind the dialog (Escape exits text editing) while the dialog stays open.
            let showing = app.show.as_ref().is_some_and(|show| !show.ended);
            let modal = !showing && crate::dialogs::modal_open(ctx);
            if showing || modal {
                let mut params = json!({"key": key});
                if modal {
                    let mods = mods_from(p);
                    params["shift"] = json!(mods.shift);
                    params["alt"] = json!(mods.alt);
                    params["command"] = json!(mods.cmd);
                }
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
            if app.anim_preview_active() && app.show.is_none() && matches!(key.to_ascii_lowercase().as_str(), "escape" | "esc") {
                app.stop_anim_preview();
                return ok(json!({"preview": false}));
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
                Some(path) => match write_capture(app, Path::new(path), &png) {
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
        "show.start" => {
            // The show start can begin model reconciliation in a later pass; keep its authority
            // only when the dispatch actually started a show.
            let before = app.show.as_ref().map(|show| show.instance);
            let roots = deckcraft_engine::file_access::current();
            let result = start_show(app, ctx, p);
            if result.is_ok()
                && let Some(show) = app.show.as_ref().map(|show| show.instance)
                && Some(show) != before
            {
                app.subtitles.remember_start_grant_for(roots, Some(show));
            }
            wrap(result)
        }
        "show.end" => {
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
        "app.save" => wrap(app.run("file.save", p.clone())),
        "app.export" => wrap(app.run("file.export", p.clone())),
        "app.quit" => {
            if p.get("save").and_then(Value::as_bool) == Some(true) && !app.save_all() {
                return err("not every presentation could be saved");
            }
            // An empty Quit guard records automation's decision to discard without a prompt.
            app.start_closing(craft::quit::CloseScope::Quit, Vec::new());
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
        if deckcraft_engine::file_access::current().is_some() {
            // The screenshot is painted later, on an ordinary desktop pass; hide path labels a
            // confined recipient must not receive from that capture.
            app.redact_model_path.store(true, std::sync::atomic::Ordering::Relaxed);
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
        // The accessibility tree is kept from the last presented frame, which may have been a
        // desktop pass. A confined caller gets the model paths and diagnostics filtered before
        // the reply leaves.
        let result = match result {
            Ok(mut value) if deckcraft_engine::file_access::current().is_some() => {
                redaction_for(app).apply(&mut value);
                Ok(value)
            }
            other => other,
        };
        return Some(wrap(result));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(result) = craft::automation::window::window_method(host, viewport, method, &params) {
        return Some(wrap(result));
    }
    None
}

/// What a confined reply must filter out of an accessibility tree or control description: the
/// model folders and the path-bearing diagnostics the dialog would hide for a confined capture.
/// Captured when a held request is queued, before its confined scope ends.
#[derive(Clone, Debug, Default)]
pub(crate) struct Redaction {
    paths: Vec<String>,
    replacements: Vec<(String, String)>,
    prefixes: Vec<(String, String)>,
}

impl Redaction {
    pub(crate) fn apply(&self, value: &mut Value) {
        match value {
            Value::String(text) => {
                for (from, to) in &self.replacements {
                    if !from.is_empty() && text.contains(from.as_str()) {
                        *text = text.replace(from.as_str(), to);
                    }
                    if text.is_empty() {
                        break;
                    }
                }
                for (prefix, to) in &self.prefixes {
                    if let Some(at) = text.find(prefix.as_str()) {
                        text.replace_range(at.., to);
                    }
                }
                for path in &self.paths {
                    if !path.is_empty() && text.contains(path.as_str()) {
                        *text = text.replace(path.as_str(), "[redacted]");
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.apply(item)),
            Value::Object(fields) => fields.values_mut().for_each(|item| self.apply(item)),
            _ => {}
        }
    }
}

/// The redaction context for a request made under the current file-access scope.
pub(crate) fn redaction_for(app: &SlideApp) -> Redaction {
    let mut replacements = app.subtitles.redaction_replacements();
    if let Some(status) = app.status_for_redaction() {
        replacements.push((status.to_owned(), String::new()));
    }
    Redaction { paths: app.subtitles.redaction_paths(), replacements, prefixes: app.subtitles.redaction_prefixes() }
}

/// Validate and admit a confined `ui.accessTree` request, capturing its redaction context now.
pub(crate) fn queue_access_tree(app: &mut SlideApp, ctx: &egui::Context, host: &WindowHost, params: &Value) -> Result<Redaction, String> {
    if params.as_object().is_none_or(|fields| !fields.is_empty()) {
        return Err("ui.accessTree takes no parameters".into());
    }
    host.keep_access_trees();
    ctx.request_repaint();
    Ok(redaction_for(app))
}

/// A confined `ui.accessTree` waiting for the settled tree; the reply is filtered with the
/// context captured at queue time, because settlement happens outside `file_access::confine`.
pub(crate) struct PendingAccessTree {
    pub(crate) request: ControlRequest,
    pub(crate) redaction: Redaction,
}

/// The reply shape of `ui.accessTree` for a settled AccessKit update.
pub(crate) fn access_tree_result(update: &egui::accesskit::TreeUpdate) -> Value {
    let nodes: Vec<Value> = update
        .nodes
        .iter()
        .map(|(id, node)| {
            let children: Vec<u64> = node.children().iter().map(|child| child.0).collect();
            let mut entry = json!({"id": id.0, "role": format!("{:?}", node.role()), "children": children});
            if let Some(name) = node.label() {
                entry["name"] = json!(name);
            }
            if let Some(value) = node.value() {
                entry["value"] = json!(value);
            }
            if let Some(selection) = node.text_selection() {
                entry["textSelection"] = json!({
                    "anchor": {"node": selection.anchor.node.0, "character": selection.anchor.character_index},
                    "focus": {"node": selection.focus.node.0, "character": selection.focus.character_index},
                });
            }
            entry
        })
        .collect();
    let root = update.tree.as_ref().map(|tree| tree.root.0);
    json!({"nodes": nodes, "focus": update.focus.0, "root": root})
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

fn capture_intent(saves_to_page: bool) -> craft::host::WriteIntent {
    // A page host treats SaveAs as adopting the presentation file. Captures are copies.
    if saves_to_page { craft::host::WriteIntent::Save } else { craft::host::WriteIntent::SaveAs }
}

fn write_capture(app: &SlideApp, path: &Path, bytes: &[u8]) -> Result<bool, craft::host::FileError> {
    app.host.files().write(path, bytes, capture_intent(app.host.files().saves_to_page()))
}

/// Writes through the installed host while the library owns encoding and reply settlement.
pub(crate) fn finish_captures(app: &SlideApp, channel: &mut ControlChannel, finished: Vec<Finished>) {
    channel.finish_captures(finished, &mut |path, bytes| write_capture(app, Path::new(path), bytes).map(|_| ()).map_err(|error| error.to_string()));
    // Redaction lasts only while a confined capture is still being painted/written.
    if !channel.captures.any_pending() && !channel.captures.any_unissued() {
        app.redact_model_path.store(false, std::sync::atomic::Ordering::Relaxed);
    }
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
            .filter(|(_, _, clip)| clip.video)
            .map(|(id, _, _)| json!({"id": id.0, "frame": app.media.texture(id).is_some()}))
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

fn start_show(app: &mut SlideApp, ctx: &egui::Context, params: &Value) -> Result<Value, String> {
    let flag = |key: &str| match params.get(key) {
        None => Ok(false),
        Some(value) => value.as_bool().ok_or_else(|| format!("`{key}` must be true or false")),
    };
    let (rehearse, preview, presenter) = (flag("rehearse")?, flag("transitionPreview")?, flag("presenter")?);
    if preview && (rehearse || presenter) {
        return Err("`transitionPreview` cannot be combined with `rehearse` or `presenter`".into());
    }
    if presenter && app.presenter_disabled {
        return Err("presenter view is disabled by the host".into());
    }
    let reading = flag("reading")? || preview;
    let from = app.show_from(params)?;
    if app.session.active().is_none() {
        return Err("no presentation open".into());
    }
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
        show.rehearse |= rehearse;
        if preview && let Some(document) = app.session.active() {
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
        return Ok(json!({"failed": app.open_from_system(&paths).into_iter()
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

    #[test]
    fn show_start_rejects_disabled_presenter_without_starting_a_show() -> Result<(), Box<dyn Error>> {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({}))?;
        let (sender, receiver) = mpsc::channel();
        let mut harness =
            harness_with(session, crate::Services::default(), egui_kittest::Harness::builder().with_size(egui::vec2(1000.0, 700.0)), |platform| {
                platform.control = Some(ControlChannel::new(receiver))
            });
        harness.state_mut().disable_presenter_view();

        let reply = call(&mut harness, &sender, "show.start", json!({"presenter": true}))?;
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(reply["error"].as_str().is_some_and(|error| error.contains("presenter view is disabled")), "{reply}");
        assert!(harness.state().show.is_none(), "a rejected presenter request does not start a show");

        for params in [json!({}), json!({"presenter": false})] {
            let reply = call(&mut harness, &sender, "show.start", params)?;
            assert_eq!(reply["ok"], true, "{reply}");
            let show = harness.state().show.as_ref().expect("ordinary audience show started");
            assert!(!show.presenter, "host-disabled playback remains an audience show");
            harness.state_mut().show = None;
        }
        Ok(())
    }

    #[test]
    fn ui_set_keeps_the_presenter_preference_when_the_host_disables_presenter_view() -> Result<(), Box<dyn Error>> {
        let (sender, receiver) = mpsc::channel();
        let mut harness = harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1000.0, 700.0)),
            |platform| platform.control = Some(ControlChannel::new(receiver)),
        );
        harness.state_mut().ui.presenter_view = true;
        harness.state_mut().disable_presenter_view();

        for on in [false, true] {
            let reply = call(&mut harness, &sender, "ui.set", json!({"presenterView": on}))?;
            assert_eq!(reply["ok"], true, "{reply}");
            assert_eq!(reply["result"]["presenterView"], on);
            assert_eq!(harness.state().ui.presenter_view, on);
        }

        let reply = call(&mut harness, &sender, "engine.execute", json!({"command": "show.presenter", "params": {"on": true}}))?;
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["result"], json!({"on": false, "window": false}));
        assert!(harness.state().ui.presenter_view);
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

    /// A confined accessibility reply does not carry the host model folder or a path-bearing
    /// diagnostic, even from a tree kept from an earlier desktop pass.
    #[test]
    fn a_confined_access_reply_scrubs_the_model_path() {
        let path = "/secret/models/whisper-tiny".to_string();
        let error = format!("cannot write {path}/model.safetensors");
        let mut reply = json!({"name": format!("Folder: {path}"), "value": path, "description": error, "rect": [0, 0, 10, 10]});
        Redaction { paths: vec![path.clone()], replacements: vec![(error, "the model download was refused".into())], ..Redaction::default() }
            .apply(&mut reply);
        assert_eq!(reply["name"], "Folder: [redacted]");
        assert_eq!(reply["value"], "[redacted]");
        assert_eq!(reply["description"], "the model download was refused");
        assert_eq!(reply["rect"], json!([0, 0, 10, 10]));
    }

    /// A request from a client's own thread is answered by the UI thread's frame: the connection thread only
    /// forwards it and asks for a repaint, so it never touches a running pass's state.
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
}

#[cfg(test)]
mod capture_tests;
