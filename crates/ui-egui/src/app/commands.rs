use std::sync::Arc;

use super::catalog::{START_SCREEN, edit_command_of, is_ui_command};
use super::files::SaveOutcome;
#[cfg(not(target_arch = "wasm32"))]
use super::updates_ui;
use super::{SlideApp, Value, ViewMode, backstage, doc_window, json, media, qat};
use crate::control::{
    SplitUndo, batch_commands, check_pending_take_save, collapse_split_undo, command_has_undo, split_at_settlement, valid_batch_commands,
};
use crate::i18n;
use craft::ui::patterns::panels::CommandPalette;
use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};

/// Grid spacing in points accepted by the command and its form.
pub(crate) const GRID_SPACING_RANGE: std::ops::RangeInclusive<f64> = 1.0..=288.0;

fn grid_options_touched(p: &Value) -> bool {
    ["spacing", "snap", "smartGuides", "gridlines", "guides"].iter().any(|k| p.get(*k).is_some())
}

fn grid_flag(p: &Value, key: &str) -> Result<Option<bool>, String> {
    match p.get(key) {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("`{key}` must be true or false")),
    }
}

fn is_serializing_save(id: &str, params: &Value) -> bool {
    match id {
        "file.save" | "file.saveAs" | "file.saveTemplate" => true,
        "file.export" => {
            let format = params
                .get("format")
                .and_then(Value::as_str)
                .or_else(|| params.get("path").and_then(Value::as_str).and_then(|path| path.rsplit_once('.').map(|(_, ext)| ext)));
            !format.is_some_and(|format| matches!(format.to_ascii_lowercase().as_str(), "png" | "jpeg" | "jpg"))
        }
        _ => false,
    }
}

/// Whether a command (or any command of its batch) asks the user for a destination it does not
/// have yet: a save without a path opens a picker, and a recording take settled before that
/// picker is answered would be committed with nothing written.
fn needs_destination(id: &str, params: &Value, doc_path: Option<&str>) -> bool {
    let mut destination = doc_path.map(str::to_owned);
    scan_needs_destination(id, params, &mut destination)
}

/// Walk a command (or batch) in execution order, carrying the save destination a `file.saveAs`
/// or `file.save` with a path establishes so a later pathless `file.save` in the same batch no
/// longer asks for a picker.
fn scan_needs_destination(id: &str, params: &Value, destination: &mut Option<String>) -> bool {
    match id {
        "file.saveAs" | "file.saveTemplate" => match params.get("path").and_then(Value::as_str) {
            Some(path) => {
                if !writable_destination(path, params.get("format").and_then(Value::as_str)) {
                    // The save cannot write there, so it establishes no destination: the batch
                    // is refused before the take settles, keeping the recording staged.
                    return true;
                }
                *destination = Some(path.to_owned());
                false
            }
            None => true,
        },
        // An export with a path writes there; one without a path has no destination yet.
        "file.export" => params.get("path").and_then(Value::as_str).is_none(),
        "file.save" => match params.get("path").and_then(Value::as_str) {
            Some(path) => {
                if !writable_destination(path, params.get("format").and_then(Value::as_str)) {
                    return true;
                }
                *destination = Some(path.to_owned());
                false
            }
            None => match destination.as_deref() {
                None => true,
                Some(path) => !writable_destination(path, params.get("format").and_then(Value::as_str)),
            },
        },
        "edit.batch" => params.get("commands").and_then(Value::as_array).is_some_and(|commands| {
            commands.iter().any(|command| {
                let cid = command.get("id").and_then(Value::as_str).unwrap_or("");
                let cparams = command.get("params").unwrap_or(&Value::Null);
                scan_needs_destination(cid, cparams, destination)
            })
        }),
        _ => false,
    }
}

/// Whether the engine can write a presentation to `path` in `format`: an unsupported extension,
/// a single-image target or a mismatched explicit format fails the save (`check_save_target`), so
/// such a path establishes no destination.
fn writable_destination(path: &str, format: Option<&str>) -> bool {
    deckcraft_engine::cmd::file::check_save_target(path, format).is_ok()
}

fn settling_save_info<'a>(id: &str, params: &'a Value) -> Option<(bool, Option<&'a str>, Option<&'a str>)> {
    if is_serializing_save(id, params) {
        return Some((id == "file.export", params.get("path").and_then(Value::as_str), params.get("format").and_then(Value::as_str)));
    }
    if id == "edit.batch" {
        if let Some(commands) = params.get("commands").and_then(Value::as_array) {
            if !valid_batch_commands(commands) {
                return None;
            }
            for command in commands {
                let cid = command.get("id").and_then(Value::as_str).unwrap_or("");
                let cparams = command.get("params").unwrap_or(&Value::Null);
                if cid == "edit.batch" {
                    if let Some(nested) = cparams.get("commands").and_then(Value::as_array) {
                        if !valid_batch_commands(nested) {
                            continue;
                        }
                    }
                }
                if let Some(info) = settling_save_info(cid, cparams) {
                    return Some(info);
                }
            }
        }
    }
    None
}

fn settles_take(id: &str, params: &Value) -> bool {
    if is_serializing_save(id, params) {
        return true;
    }
    id == "edit.batch"
        && params.get("commands").and_then(Value::as_array).is_some_and(|commands| {
            valid_batch_commands(commands)
                && commands.iter().any(|command| {
                    let cid = command.get("id").and_then(Value::as_str).unwrap_or("");
                    let cparams = command.get("params").unwrap_or(&Value::Null);
                    is_serializing_save(cid, cparams) || (cid == "edit.batch" && settles_take(cid, cparams))
                })
        })
}

impl SlideApp {
    /// Run a command by id (UI commands here, everything else in the engine). Errors show in the
    /// status bar and are returned.
    pub fn run(&mut self, id: &str, mut params: Value) -> Result<Value, String> {
        if !is_ui_command(id) {
            if settles_take(id, &params) {
                crate::show::record::flush_record_notes(self);
            }
            crate::panels::flush_alt_text(self);
        }
        // The current slide by place and by id: a delete or an undo can put another slide at the same place.
        let current = |d: &deckcraft_engine::DocState| (d.uid, d.selection.slide, d.current_slide().map(|slide| slide.id));
        let before = self.session.active().map(current);
        // A batch that undoes an edit before settling a recording take must run the undo first:
        // committing the take up front would let the batch's own undo revert the new take. The
        // control channel shares this split through the helpers in `control`.
        let mut prefix_result: Option<Value> = None;
        let mut prefix_start_error: Option<String> = None;
        let mut split_undo: Option<SplitUndo> = None;
        let mut split_wrapper = false;
        if id == "edit.batch"
            && self.show.as_ref().is_some_and(|show| show.has_unsaved_take())
            && let Some(commands) = batch_commands(&params).cloned()
            && valid_batch_commands(&commands)
            && let Some(split) = split_at_settlement(&commands)
            && !split.prefix.is_empty()
            && split.prefix.iter().any(command_has_undo)
        {
            let snapshot = self.session.active().map(|d| {
                (
                    d.uid,
                    d.doc.clone(),
                    d.selection.clone(),
                    d.history.undo.len(),
                    self.session.tool.vertex_kind.clone(),
                    d.history.undo.iter().map(|entry| entry.doc.clone()).collect::<Vec<_>>(),
                )
            });
            self.queued_start_error = None;
            match self.run("edit.batch", json!({"commands": &split.prefix})) {
                Ok(mut value) => {
                    if let Some(message) = value.get("drainError").and_then(Value::as_str).map(str::to_string) {
                        if let Some(map) = value.as_object_mut() {
                            map.remove("drainError");
                        }
                        prefix_start_error = Some(message);
                    }
                    prefix_result = Some(value);
                }
                Err(error) => return Err(error.to_string()),
            }
            if prefix_start_error.is_none() {
                prefix_start_error = self.queued_start_error.take();
            } else {
                let _ = self.queued_start_error.take();
            }
            if let Some((uid, before_doc, selection, before_len, vertex_kind, before_undo)) = snapshot {
                let current = self.session.documents().iter().find(|d| d.uid == uid);
                let prefix_changed = current.is_some_and(|d| !Arc::ptr_eq(&before_doc, &d.doc));
                split_undo = Some(SplitUndo { uid, before: before_doc, selection, vertex_kind, before_len, before_undo, prefix_changed });
            }
            split_wrapper = split.duplicate_wrapper;
            params["commands"] = json!(split.rest);
        }
        let mut r = if is_ui_command(id) {
            self.run_ui(id, &params)
        } else if id == "file.save" && self.host.files().saves_to_page() && params.get("path").is_none_or(Value::is_null) {
            match self.session.active() {
                Some(d) => {
                    let uid = d.uid;
                    let (name, _, _) = super::files::save_target(d.path.as_deref(), &d.title());
                    match self.save_document(uid) {
                        SaveOutcome::Saved | SaveOutcome::Downloaded => Ok(json!({"path": name})),
                        SaveOutcome::Pending => Ok(json!({"path": name, "pending": true})),
                        SaveOutcome::Cancelled => Err("The save was cancelled".into()),
                        SaveOutcome::Failed(reason) => Err(reason),
                    }
                }
                None => Err("no presentation is open".into()),
            }
        } else {
            if settles_take(id, &params) {
                let uid = self.session.active().map(|doc| doc.uid);
                // A save that still has to ask for its destination cannot settle the take: the
                // picker may be cancelled, and the recording would be committed with nothing
                // written. The refusal names the recording, as the save dialog does.
                let doc_path = uid.and_then(|uid| self.session.documents().iter().find(|doc| doc.uid == uid)).and_then(|doc| doc.path.as_deref());
                if needs_destination(id, &params, doc_path)
                    && self.show.as_ref().is_some_and(|show| show.has_unsaved_take() && (show.doc_uid == 0 || Some(show.doc_uid) == uid))
                {
                    let error = "Finish or discard the recording before Save As".to_string();
                    collapse_split_undo(self, split_undo.take());
                    self.set_status(error.clone());
                    return Err(error);
                }
                let (is_export, nested_path, nested_format) = settling_save_info(id, &params).unwrap_or((
                    id == "file.export",
                    params.get("path").and_then(Value::as_str),
                    params.get("format").and_then(Value::as_str),
                ));
                if let Err(error) = check_pending_take_save(
                    self,
                    uid,
                    nested_path.or_else(|| params.get("path").and_then(Value::as_str)),
                    is_export,
                    nested_format.or_else(|| params.get("format").and_then(Value::as_str)),
                )
                .and_then(|()| self.commit_take_before_save(uid))
                {
                    collapse_split_undo(self, split_undo.take());
                    // A locally fired command discards its returned error, so the status bar is
                    // the only place the refusal is visible: name the pending save here. The take
                    // stays staged, and the undo consolidation above still applies.
                    self.set_status(error.clone());
                    return Err(error);
                }
            }
            self.session.execute(id, &params).map_err(|e| e.to_string())
        };
        if let Some(prefix) = prefix_result {
            r = match r {
                Ok(Value::Object(mut map)) => {
                    let mut ran = map.get("ran").and_then(Value::as_u64).unwrap_or(0);
                    let mut failed = match map.remove("failed") {
                        Some(Value::Array(items)) => items,
                        _ => vec![],
                    };
                    if let Value::Object(mut prefix_map) = prefix {
                        ran += prefix_map.get("ran").and_then(Value::as_u64).unwrap_or(0);
                        if split_wrapper {
                            ran = ran.saturating_sub(1);
                        }
                        if let Some(Value::Array(mut prefix_failed)) = prefix_map.remove("failed") {
                            prefix_failed.append(&mut failed);
                            failed = prefix_failed;
                        }
                    }
                    map.insert("ran".into(), json!(ran));
                    map.insert("failed".into(), Value::Array(failed));
                    Ok(Value::Object(map))
                }
                other => other,
            };
        }
        collapse_split_undo(self, split_undo.take());
        match &r {
            Ok(v) if matches!(id, "comment.next" | "comment.prev") => {
                if let (Some(slide), Some(index)) = (
                    v.get("slide").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()),
                    v.get("index").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()),
                ) {
                    // PLAN: assumed crate::panels::comments::focus_comment(app: &mut SlideApp, slide: usize, index: usize) -> () (panels-w13)
                    crate::panels::comments::focus_comment(self, slide, index);
                    let _ = self.run_ui("view.pane", &json!({"pane": "comments"}));
                }
            }
            Ok(_) => {}
            Err(e) => self.set_status(e.clone()),
        }
        self.drain_requests();
        if let Some(message) = self.queued_start_error.take().or(prefix_start_error) {
            if id == "edit.batch"
                && let Ok(Value::Object(map)) = &mut r
            {
                map.insert("drainError".into(), Value::String(message));
            } else {
                return Err(message);
            }
        }
        if let Some(d) = self.session.active()
            && before != Some(current(d))
        {
            self.slide_reveal = d.current_slide().map(|slide| slide.id);
        }
        r
    }

    /// The `language` setting, the language the interface is drawn in, and every one it can be
    /// (`app.language`).
    fn language_state(&self) -> Value {
        let available: Vec<Value> = i18n::Lang::all().map(|l| json!({"code": l.code(), "name": l.name()})).collect();
        json!({"language": self.ui.language, "current": i18n::Lang::from_pref(&self.ui.language).code(), "available": available})
    }

    fn flag(&mut self, params: &Value, cur: bool) -> bool {
        params.get("on").and_then(Value::as_bool).unwrap_or(!cur)
    }

    fn run_ui(&mut self, id: &str, p: &Value) -> Result<Value, String> {
        match id {
            "tool.set" => {
                let requested: deckcraft_engine::ToolKind = serde_json::from_value(p.clone()).map_err(|e| format!("invalid tool: {e}"))?;
                let kind = if p.get("toggle").and_then(Value::as_bool).unwrap_or(false) && self.session.tool.kind == requested {
                    deckcraft_engine::ToolKind::Select
                } else {
                    requested
                };
                self.session.set_tool(kind);
            }
            "view.handoutPerPage" => {
                let n = p.get("n").and_then(Value::as_u64).filter(|n| matches!(*n, 1 | 2 | 3 | 4 | 6 | 9)).ok_or("`n` must be 1, 2, 3, 4, 6 or 9")?;
                self.ui.handout_per_page = n as u8;
                return Ok(json!({"n": n}));
            }
            "view.normal" => self.ui.view = ViewMode::Normal,
            "view.outline" => self.ui.view = ViewMode::Outline,
            "view.sorter" => self.ui.view = ViewMode::Sorter,
            "view.notesPage" => self.ui.view = ViewMode::NotesPage,
            "view.reading" => {
                if self.show.as_ref().is_some_and(|show| show.has_unsaved_take()) {
                    return Err("Finish or discard the current recording take before starting another show".into());
                }
                if !self.start_show(self.session.active().map(|d| d.selection.slide).unwrap_or(0), true) {
                    return Err("no presentation open".into());
                }
            }
            "view.notes" => self.ui.notes = self.flag(p, self.ui.notes),
            "view.ruler" => self.ui.ruler = self.flag(p, self.ui.ruler),
            "view.gridlines" => self.ui.gridlines = self.flag(p, self.ui.gridlines),
            "view.guides" => {
                self.ui.guides = self.flag(p, self.ui.guides);
                // A presentation without guides gets PowerPoint's two centre guides.
                if self.ui.guides && self.session.active().is_some_and(|d| d.doc.guides.is_empty()) {
                    let _ = self.session.execute("guide.add", &json!({"defaults": true}));
                }
            }
            "view.gridOptions" => {
                if grid_options_touched(p) {
                    let spacing = match p.get("spacing") {
                        None => None,
                        Some(raw) => {
                            let n = raw.as_f64().filter(|v| v.is_finite()).ok_or("`spacing` must be a finite number of points")?;
                            if !GRID_SPACING_RANGE.contains(&n) {
                                return Err("`spacing` must be from 1 to 288 points".into());
                            }
                            Some(n)
                        }
                    };
                    let snap = grid_flag(p, "snap")?;
                    let smart = grid_flag(p, "smartGuides")?;
                    let gridlines = grid_flag(p, "gridlines")?;
                    let guides = grid_flag(p, "guides")?;
                    if let Some(n) = spacing {
                        self.session.prefs.grid_spacing = n;
                    }
                    if let Some(b) = snap {
                        self.session.prefs.snap_to_grid = b;
                    }
                    if let Some(b) = smart {
                        self.session.prefs.smart_guides = b;
                        self.ui.smart_guides = b;
                    }
                    if let Some(b) = gridlines {
                        self.ui.gridlines = b;
                    }
                    if let Some(b) = guides {
                        self.ui.guides = b;
                        // As View › Guides: a presentation without guides gets the two centre guides.
                        if b && self.session.active().is_some_and(|d| d.doc.guides.is_empty()) {
                            let _ = self.session.execute("guide.add", &json!({"defaults": true}));
                        }
                    }
                } else {
                    self.open_dialog("gridOptions", p.clone());
                }
                return Ok(json!({
                    "spacing": self.session.prefs.grid_spacing,
                    "snap": self.session.prefs.snap_to_grid,
                    "smartGuides": self.session.prefs.smart_guides,
                    "gridlines": self.ui.gridlines,
                    "guides": self.ui.guides,
                }));
            }
            "view.zoomIn" | "view.zoomOut" => {
                let cur = self.ui.zoom.unwrap_or_else(|| self.canvas_scale());
                let steps = [0.1, 0.25, 0.33, 0.5, 0.66, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0];
                let next = if id == "view.zoomIn" {
                    steps.iter().copied().find(|s| *s > cur + 0.01).unwrap_or(4.0)
                } else {
                    steps.iter().rev().copied().find(|s| *s < cur - 0.01).unwrap_or(0.1)
                };
                self.ui.zoom = Some(next);
            }
            "view.zoom" => {
                let pct = p.get("percent").and_then(Value::as_f64).ok_or("missing `percent`")?;
                self.ui.zoom = Some((pct as f32 / 100.0).clamp(0.1, 4.0));
            }
            "view.zoomDialog" => self.open_dialog("zoom", p.clone()),
            "view.fit" => self.ui.zoom = None,
            "review.thesaurusPane" => {
                let word = match p.get("word").and_then(Value::as_str) {
                    Some(w) => w.to_string(),
                    None => self
                        .session
                        .execute("review.thesaurus", &json!({}))
                        .ok()
                        .and_then(|r| r["word"].as_str().map(String::from))
                        .unwrap_or_default(),
                };
                self.thesaurus_query = word;
                self.ui.pane = Some("thesaurus".into());
            }
            "view.pane" => {
                let pane = p.get("pane").and_then(Value::as_str).map(String::from);
                self.ui.pane =
                    if pane.is_some() && pane == self.ui.pane && p.get("toggle").and_then(Value::as_bool).unwrap_or(false) { None } else { pane };
                if let Some(tab) = p.get("tab").and_then(Value::as_str) {
                    self.ui.format_tab = tab.to_string();
                }
            }
            "view.tab" => {
                let tab = p.get("tab").and_then(Value::as_str).ok_or("missing `tab`")?;
                self.ui.tab = tab.to_string();
                self.ui.ribbon_collapsed = false;
            }
            "view.collapseRibbon" => self.ui.ribbon_collapsed = !self.ui.ribbon_collapsed,
            "view.dark" => {
                let on = self.flag(p, self.ui.brightness == crate::Brightness::Dark);
                self.ui.brightness = if on { crate::Brightness::Dark } else { crate::Brightness::Light };
            }
            "view.grayscale" => self.ui.grayscale = self.flag(p, self.ui.grayscale),
            "view.newWindow" => return doc_window::command(self, p),
            "show.start" => {
                if self.show.as_ref().is_some_and(|show| show.has_unsaved_take()) {
                    return Err("Finish or discard the current recording take before starting another show".into());
                }
                if let Some(name) = p.get("custom").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    if !self.start_custom_show(name, false) {
                        return Err(format!("custom show `{name}` has no playable slides"));
                    }
                } else {
                    let from = self.show_from(p)?.unwrap_or_else(|| self.show_start_index());
                    if !self.start_show(from, false) {
                        return Err("no presentation open".into());
                    }
                }
                let doc = self.session.active().map(|d| d.doc.clone());
                if let Some(show) = self.show.as_mut() {
                    show.rehearse = p.get("rehearse").and_then(Value::as_bool).unwrap_or(false);
                    if show.rehearse
                        && let Some(doc) = doc.as_deref()
                    {
                        show.refresh_take_slides(doc);
                    }
                }
            }
            "show.presenter" => {
                self.ui.presenter_view = self.flag(p, self.ui.presenter_view);
                return Ok(json!({"on": self.ui.presenter_view, "window": !cfg!(target_arch = "wasm32") || self.services.presenter.is_some()}));
            }
            "show.keepCursor" => {
                self.ui.show_keep_cursor = self.flag(p, self.ui.show_keep_cursor);
                if let Some(s) = self.show.as_mut() {
                    s.keep_cursor = self.ui.show_keep_cursor;
                }
            }
            "show.end" => {
                if let Some(mut show) = self.show.take() {
                    let now = show.take_close_time();
                    crate::show::record::flush_notes(self, &mut show);
                    match crate::show::save_take(self, &mut show, now) {
                        crate::show::TakeSave::Saved => {
                            show.record_view.finish_capture();
                        }
                        crate::show::TakeSave::Discarded => {
                            show.record_view.finish_capture();
                            show.record = false;
                            show.rehearse = false;
                            self.show = Some(show);
                            self.media.stop_owned(media::Owner::Show);
                            return Err("the recording was discarded: the slides changed during the take".into());
                        }
                        crate::show::TakeSave::Failed => {
                            show.record_view.captured = true;
                            show.stop_take_capture(now);
                            self.show = Some(show);
                            return Err("the recording could not be saved; the take is still open".into());
                        }
                    }
                }
                self.media.stop_owned(media::Owner::Show);
            }
            "animation.preview" => {
                if p.get("on").and_then(Value::as_bool) == Some(false) {
                    self.anim_preview = None;
                    return Ok(json!({"playing": false}));
                }
                let from = match p.get("from") {
                    None | Some(Value::Null) => None,
                    Some(v) => Some(v.as_u64().map(|v| usize::try_from(v).unwrap_or(usize::MAX)).ok_or("`from` must be an effect index")?),
                };
                return self.start_anim_preview(from);
            }
            "app.home" => {
                let on = self.flag(p, self.backstage_open());
                if on {
                    self.open_backstage(backstage::Page::Home);
                } else {
                    self.close_backstage();
                }
            }
            "app.backstage" => {
                if !p.get("on").and_then(Value::as_bool).unwrap_or(true) {
                    self.close_backstage();
                    return Ok(json!({"page": self.backstage.as_ref().map(|b| b.page.id())}));
                }
                let page = match p.get("page").and_then(Value::as_str) {
                    Some(id) => backstage::Page::parse(id).ok_or_else(|| format!("unknown File page `{id}`"))?,
                    None => backstage::Page::Home,
                };
                if page.needs_doc() && self.session.active().is_none() {
                    return Err(format!("File › {} needs an open presentation", page.label()));
                }
                self.open_backstage(page);
                if p.get("keyboard").and_then(Value::as_bool).unwrap_or(false)
                    && let Some(backstage) = self.backstage.as_mut()
                {
                    backstage.focus_shown = true;
                }
                return Ok(json!({"page": page.id()}));
            }
            "app.closePresentation" => self.close_presentation(),
            "app.print" => {
                if self.session.active().is_none() {
                    return Err("nothing to print: no presentation is open".into());
                }
                return Ok(json!({"printed": self.print_pdf(p.clone())}));
            }
            "app.about" => self.open_dialog("about", p.clone()),
            "app.checkUpdates" => {
                // Nightly is updated by ArtCraft Launcher; its stable updater must stay idle.
                #[cfg(not(target_arch = "wasm32"))]
                updates_ui::request_check(self)?;
                #[cfg(target_arch = "wasm32")]
                return Err("updates are handled by the browser: reload the page".into());
            }
            "app.palette" => {
                if !self.palette_open {
                    self.palette_state = Default::default();
                }
                self.palette_open = true;
            }
            "app.preferences" => self.open_dialog("preferences", p.clone()),
            "app.language" => {
                if let Some(v) = p.get("language") {
                    let code = v.as_str().and_then(i18n::normalize_pref).ok_or_else(|| {
                        let offered: Vec<&str> = std::iter::once(i18n::AUTO).chain(i18n::Lang::all().map(i18n::Lang::code)).collect();
                        format!("`language` must be one of {}", offered.join(", "))
                    })?;
                    self.ui.language = code.to_string();
                }
                return Ok(self.language_state());
            }
            "app.openDialog" => self.pick_and_open(),
            "app.forgetRecent" => {
                let path = p.get("path").and_then(Value::as_str).ok_or("missing `path`")?;
                if !self.ui.recent.iter().any(|recent| recent == path) {
                    return Err(format!("`{path}` is not in the Recent list"));
                }
                self.forget_recent(path);
                return Ok(json!({"recent": self.ui.recent}));
            }
            "app.insertPictureDialog" => self.pick_and_insert("picture", "insert.picture"),
            "app.smartArtPictureDialog" => {
                if !self.host.files().can_pick() {
                    return Err("picking a Diagram picture needs the desktop app".into());
                }
                self.pick_and_run("picture", "smartArt.picture", p.clone());
            }
            "app.changePictureDialog" => self.pick_and_insert("picture", "picture.change"),
            "app.insertAudioDialog" => self.pick_and_insert("audio", "insert.audio"),
            "app.reuseSlidesDialog" => {
                let keep = p.get("keepFormatting").and_then(Value::as_bool).unwrap_or(false);
                if let Some(path) = p.get("path").and_then(Value::as_str) {
                    // PLAN: assumed SlideApp::begin_reuse(&mut self, path: String, keep: bool) (shell-w6)
                    self.begin_reuse(path.to_string(), keep);
                } else {
                    self.pick_and_reuse(keep);
                }
            }
            "app.insertVideoDialog" => self.pick_and_insert("video", "insert.video"),
            "app.saveAsDialog" => self.save_as_dialog("deckcraft"),
            "app.exportDialog" => self.open_dialog("export", p.clone()),
            "app.pasteSpecial" => self.open_dialog("pasteSpecial", p.clone()),
            "app.browseThemeDialog" => {
                if self.session.active().is_none() {
                    return Err("open a presentation first".into());
                }
                if self.host.files().can_pick() {
                    self.pick_and_insert("theme", "design.browseTheme");
                } else {
                    // The browser's asynchronous picker would open the file as a new document.
                    self.set_status("Browse for Themes needs the desktop app for now".to_string());
                }
            }
            "app.qat" => return qat::command(self, p),
            "app.find" | "app.replace" if self.session.active().is_some() => {
                self.open_dialog("find", json!({"replace": id == "app.replace"}));
            }
            "app.find" | "app.replace" => return self.run_ui("app.palette", &Value::Null),
            "app.compareDialog" => {
                if self.session.active().is_none() {
                    return Err("open the presentation to compare first".into());
                }
                if self.host.files().can_pick() {
                    self.pick_and_insert("open", "review.compare");
                } else {
                    // The browser's asynchronous picker would open the file as a new document.
                    self.set_status("Compare needs the desktop app for now".to_string());
                }
            }
            "app.dialog" => {
                let d = p.get("id").and_then(Value::as_str).ok_or("missing `id`")?;
                self.open_dialog(d, p.clone());
            }
            "app.links" => {
                use deckcraft_engine::links::{APP_PAGE, APPS, DISCORD, GITHUB, WEBSITE};
                return Ok(json!({"discord": DISCORD, "website": WEBSITE, "apps": APPS, "appPage": APP_PAGE, "github": GITHUB}));
            }
            _ => return Err(format!("unknown UI command `{id}`")),
        }
        Ok(Value::Null)
    }
}

impl SlideApp {
    /// Runs a fired command using the clipboard installed in this pass's context.
    pub(crate) fn fire(&mut self, ctx: &egui::Context, fired: &Fired) {
        if fired.phase == FirePhase::Release {
            return;
        }
        let id = edit_command_of(&fired.command.id);
        if self.session.active().is_none() && !START_SCREEN.contains(&id) {
            return;
        }
        // The File view covers the slide: its keys edit nothing behind it.
        if fired.source == FireSource::Key && self.backstage_open() && (id.starts_with("edit.") || id.starts_with("text.")) {
            return;
        }
        if fired.source == FireSource::Palette {
            CommandPalette::remember(&mut self.palette_recents, fired.command.clone());
        }
        // Ctrl+= and Ctrl+Shift+= are also Subscript and Superscript: the key formats while text or shapes are
        // selected and zooms only with nothing to format. Buttons keep zooming.
        let id = if id == "view.zoomIn"
            && fired.source == FireSource::Key
            && self.session.active().is_some_and(|d| d.selection.text.is_some() || !d.selection.shapes.is_empty())
        {
            if fired.mods.shift || ctx.input(|i| i.modifiers.shift) { "format.superscript" } else { "format.subscript" }
        } else {
            id
        };
        // A command fired from injected input keeps that provenance: a camera request it
        // produces must not start the camera, even when the input has gone idle by then. The
        // provenance is kept until the camera command itself fires.
        if id == "cameo.preview" && std::mem::take(&mut self.injected_command_fired) {
            self.injected_camera_request = true;
        }
        match id {
            "edit.paste" => self.paste(ctx, fired.pasted.clone()),
            "edit.copy" | "edit.cut" if fired.command.key_text().as_ref() == fired.command.id.as_str() => {
                self.publish_clipboard(ctx, id == "edit.cut");
            }
            "file.save" if fired.command.params.get("path").is_none() => self.save(),
            "show.fromStart" => {
                self.start_show(self.show_start_index(), false);
            }
            "review.spelling" => self.open_dialog("spelling", fired.command.params.clone()),
            id => {
                let params = if fired.command.params.is_null() { json!({}) } else { fired.command.params.clone() };
                if let Ok(reply) = self.run(id, params)
                    && matches!(id, "edit.copy" | "edit.cut")
                {
                    self.offer_clipboard(ctx, &reply);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_target_must_be_a_presentation_the_engine_can_write() {
        let mut destination = None;
        assert!(
            scan_needs_destination("file.saveAs", &json!({"path": "take.png"}), &mut destination),
            "the engine rejects a PNG presentation save, so it must settle no take"
        );
        assert!(
            scan_needs_destination("file.saveAs", &json!({"path": "case.pptx", "format": "deckcraft"}), &mut destination),
            "a mismatched explicit format cannot write the file either"
        );
        assert!(!scan_needs_destination("file.saveAs", &json!({"path": "case.pptx"}), &mut destination));
    }
}
