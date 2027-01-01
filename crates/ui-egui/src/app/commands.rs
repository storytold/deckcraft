use super::catalog::{START_SCREEN, edit_command_of, is_ui_command};
use super::files::SaveOutcome;
#[cfg(not(target_arch = "wasm32"))]
use super::updates_ui;
use super::{SlideApp, Value, ViewMode, backstage, doc_window, json, qat};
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

impl SlideApp {
    /// Save the Record view's notes draft into the presentation it was written in, before the
    /// active document changes. The command path flushes on a document switch; a direct adoption
    /// (a host file, a background open, a picker or drop answer) has to do the same.
    pub(crate) fn flush_record_notes(&mut self) {
        if let Some(mut show) = self.show.take() {
            let slide = show.state.slide;
            crate::show::flush_record_notes(self, &mut show, slide);
            self.show = Some(show);
        }
    }

    /// Run a command by id (UI commands here, everything else in the engine). Errors show in the
    /// status bar and are returned.
    pub fn run(&mut self, id: &str, params: Value) -> Result<Value, String> {
        // The current slide by place and by id: a delete or an undo can put another slide at the same place.
        let document_switch = matches!(
            id,
            "window.next"
                | "window.select"
                | "file.new"
                | "file.open"
                | "file.openBytes"
                | "file.adopt"
                | "file.recovery.open"
                | "file.revert"
                | "file.close"
        );
        if id == "file.close" {
            // A close drops the presentation like a switch does: an unsaved take is refused so
            // the capture is not discarded with the deck it was made in.
            self.take_close_guard()?;
        } else if document_switch && let Err(msg) = self.take_guard("switching presentations") {
            return Err(msg);
        }
        if document_switch && self.show.is_some() {
            // A document switch is about to change the active presentation: save any Record-view
            // notes draft into the presentation it was written in first.
            self.flush_record_notes();
        }
        let current = |d: &deckcraft_engine::DocState| (d.uid, d.selection.slide, d.current_slide().map(|slide| slide.id));
        let before = self.session.active().map(current);
        let show_doc = self.show.as_ref().map(|s| (s.doc_uid, s.state.slide));
        let old_slide_ids: Option<Vec<deckcraft_model::SlideId>> =
            show_doc.and_then(|(uid, _)| self.session.active().filter(|d| d.uid == uid).map(|d| d.doc.slides.iter().map(|s| s.id).collect()));
        let r = if is_ui_command(id) {
            self.run_ui(id, &params)
        } else if id == "file.save" && self.host.files().saves_to_page() && params.get("path").is_none() {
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
            self.session.execute(id, &params).map_err(|e| e.to_string())
        };
        // A deleted slide's pending capture is finalized before its ownership moves to the slide
        // on screen: what was captured for it stays with it, and the capture that follows the
        // deletion belongs to the surviving slide.
        let mut show = self.show.take();
        if let Some(old_ids) = old_slide_ids
            && let Some(show) = show.as_mut()
            && self.session.active().is_some_and(|d| d.uid == show.doc_uid)
        {
            let doc = self.session.active().map(|d| d.doc.clone());
            let new_ids: Vec<_> = doc.as_ref().map(|d| d.slides.iter().map(|s| s.id).collect()).unwrap_or_default();
            // The deletion happens between two visible passes: the show's own clock reads now, so
            // the visits split at the deletion and not at the last tick.
            let now = show.close_time_at(web_time::Instant::now());
            show.finalize_deleted_capture(&old_ids, &new_ids, &mut self.services.mic, now);
            if let Some(doc) = doc.as_deref() {
                show.remap_slide_order(&old_ids, &new_ids, doc, now);
            }
        }
        if show.is_some() {
            self.show = show;
        }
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
            "camera.sizePosition" => {
                // The Size and Position dialog for the selected Cameos: the ids are resolved when
                // the command runs, so a saved toolbar button cannot carry an earlier selection.
                let ids = crate::camera::selected_cameo_ids(self);
                if ids.is_empty() {
                    return Err("Select a camera to change its size and position".into());
                }
                return self.run("shape.sizePosition", json!({"ids": ids}));
            }
            "camera.border" => {
                // Camera Border for the selected Cameos, resolved when the command runs.
                let ids = crate::camera::selected_cameo_ids(self);
                if ids.is_empty() {
                    return Err("Select a camera to change its border".into());
                }
                // The parameters must be an object: a control client may send anything, and
                // writing `ids` into a non-object would panic the UI thread.
                let mut params = match p {
                    Value::Null => json!({}),
                    Value::Object(_) => p.clone(),
                    _ => return Err("`camera.border` takes an object of parameters".into()),
                };
                params["ids"] = json!(ids);
                return self.run("shape.line", params);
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
                if self.show.as_ref().is_some_and(|s| !s.take_saved && (s.rehearse || s.record_view.captured)) {
                    self.notify("End or discard the captured take before starting another show");
                    return Err("End or discard the captured take before starting another show".into());
                } else {
                    self.start_show(self.session.active().map(|d| d.selection.slide).unwrap_or(0), true);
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
                // The dedicated control route refuses this; the generic command must too, or it
                // would overwrite an unsaved take and leave its microphone running.
                if self.show.as_ref().is_some_and(|s| !s.take_saved && (s.rehearse || s.record_view.captured)) {
                    self.notify("End or discard the captured take before starting another show");
                    return Err("End or discard the captured take before starting another show".into());
                } else {
                    if let Some(name) = p.get("custom").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        self.start_custom_show(name, false);
                    } else {
                        let from = self.show_from(p)?.unwrap_or_else(|| self.show_start_index());
                        self.start_show(from, false);
                    }
                    if let Some(show) = self.show.as_mut() {
                        show.rehearse = p.get("rehearse").and_then(Value::as_bool).unwrap_or(false);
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
                // End through the same completion path the dedicated control route reaches by
                // injecting Escape: save the take (or stage its recovery), close the presenter
                // view and stop show-owned media. A show whose recovery cannot be stored stays
                // open instead of dropping the take.
                if let Some(mut show) = self.show.take() {
                    let slide = show.state.slide;
                    crate::show::flush_record_notes(self, &mut show, slide);
                    let now = show.close_time_at(web_time::Instant::now());
                    if !crate::show::complete_show(self, show, now) {
                        // The take could not be stored: the show stays open with it, and the
                        // caller learns that the close was refused.
                        return Err(crate::show::HELD_CLOSE.into());
                    }
                }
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
        match id {
            "edit.paste" => self.paste(ctx, fired.pasted.clone()),
            "edit.copy" | "edit.cut" if fired.command.key_text().as_ref() == fired.command.id.as_str() => {
                self.publish_clipboard(ctx, id == "edit.cut");
            }
            "file.save" if fired.command.params.get("path").is_none() => self.save(),
            "show.fromStart" => {
                if self.show.as_ref().is_some_and(|s| !s.take_saved && (s.rehearse || s.record_view.captured)) {
                    self.notify("End or discard the captured take before starting another show");
                } else {
                    self.start_show(self.show_start_index(), false);
                }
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
