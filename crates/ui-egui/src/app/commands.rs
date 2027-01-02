use super::catalog::{START_SCREEN, edit_command_of, is_ui_command};
use super::files::SaveOutcome;
#[cfg(not(target_arch = "wasm32"))]
use super::updates_ui;
use super::{SlideApp, Value, ViewMode, backstage, doc_window, json, media, qat};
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

/// Commands that change which slide is at an index. A captured take stores its timings, ink,
/// narration and laser by index, so none of these may run until the take has been saved.
pub(super) fn changes_slide_layout(id: &str, params: &Value, active: Option<&deckcraft_engine::DocState>) -> bool {
    match id {
        "slide.new"
        | "slide.duplicate"
        | "slide.delete"
        | "slide.move"
        | "slide.fromOutline"
        | "slide.reuse"
        | "section.move"
        | "file.new"
        | "file.open"
        | "file.openBytes"
        | "file.adopt"
        | "file.recovery.open"
        | "file.revert"
        | "file.close"
        | "file.save"
        | "app.closePresentation"
        | "app.open"
        | "window.next"
        | "edit.undo"
        | "edit.redo" => true,
        "edit.delete" | "edit.cut" => {
            !params.get("ids").is_some_and(Value::is_array) && active.is_some_and(|d| d.selection.text.is_none()) && slides_scope(params, active)
        }
        "section.remove" => params.get("slides").and_then(Value::as_bool) == Some(true),
        // Applying album contents inserts or replaces slides; opening the dialog alone stays
        // available while a take is staged.
        "insert.photoAlbum" | "insert.photoAlbumEdit" => params.get("pictures").is_some() || params.get("slides").is_some(),
        "insert.zoom" => params.get("kind").and_then(Value::as_str) == Some("summary"),
        "edit.batch" => params.get("commands").and_then(Value::as_array).is_some_and(|commands| {
            commands.iter().any(|command| {
                let id = command.get("id").and_then(Value::as_str).unwrap_or_default();
                // Execution can change the selection between entries; conservatively refuse a
                // batch that contains a selection-dependent Delete/Cut. A non-array `ids` is
                // treated as absent, as the engine does.
                (matches!(id, "edit.delete" | "edit.cut") && !command.get("params").and_then(|p| p.get("ids")).is_some_and(Value::is_array))
                    || changes_slide_layout(id, command.get("params").unwrap_or(&Value::Null), active)
            })
        }),
        _ => false,
    }
}

/// Whether the command writes the document snapshot through the engine instead of the
/// `save_document` path that flushes pending Record notes first. `file.save` on the web host
/// without a path goes through `save_document`; every other save entry is engine-dispatched.
fn native_save_command(id: &str, params: &Value, saves_to_page: bool) -> bool {
    match id {
        "file.save" => !(saves_to_page && params.get("path").is_none()),
        "file.saveAs" | "file.saveTemplate" => true,
        "edit.batch" => params.get("commands").and_then(Value::as_array).is_some_and(|commands| {
            commands
                .iter()
                .any(|command| matches!(command.get("id").and_then(Value::as_str), Some("file.save" | "file.saveAs" | "file.saveTemplate")))
        }),
        _ => false,
    }
}

/// Whether the command writes the document snapshot without committing a staged Show take.
/// Every save entry is included, even `file.save` on the web host, where the snapshot still
/// omits the take.
fn snapshot_save_command(id: &str, params: &Value, saves_to_page: bool) -> bool {
    id == "file.save" || native_save_command(id, params, saves_to_page)
}

/// The engine routes Delete/Cut to the slide list when the request says `scope: slides`, or when
/// the selection holds only slides; match that routing before the command reaches the engine.
fn slides_scope(params: &Value, active: Option<&deckcraft_engine::DocState>) -> bool {
    params.get("scope").and_then(Value::as_str) == Some("slides")
        || active.is_some_and(|d| {
            let sel = &d.selection;
            sel.shapes.is_empty() && sel.text.is_none() && !sel.slides.is_empty()
        })
}

impl SlideApp {
    /// Run a command by id (UI commands here, everything else in the engine). Errors show in the
    /// status bar and are returned.
    pub fn run(&mut self, id: &str, params: Value) -> Result<Value, String> {
        // The current slide by place and by id: a delete or an undo can put another slide at the same place.
        let returning_to_owner = id == "window.next"
            && self.show.as_ref().and_then(|show| show.take_owner_uid()).is_some_and(|owner| {
                params.get("index").and_then(Value::as_u64).and_then(|i| self.session.documents().get(i as usize)).is_some_and(|doc| doc.uid == owner)
            });
        if id == "file.close" && self.show.as_ref().is_some_and(|show| show.record_view.has_pending_notes()) {
            let error = "finish the notes edit before closing the presentation".to_string();
            self.set_status(error.clone());
            return Err(error);
        }
        if self.show.as_ref().is_some_and(|show| show.record_view.has_pending_notes())
            && native_save_command(id, &params, self.host.files().saves_to_page())
        {
            // A native save would write the snapshot without the focused notes draft.
            let error = "finish the notes edit before saving the presentation".to_string();
            self.set_status(error.clone());
            return Err(error);
        }
        if snapshot_save_command(id, &params, self.host.files().saves_to_page()) && self.show.as_ref().is_some_and(|show| show.has_unsaved_take()) {
            // Saving a document snapshot does not persist the staged Show take.
            let error = "finish the recorded take before saving the presentation".to_string();
            self.set_status(error.clone());
            return Err(error);
        }
        if self.show.as_ref().is_some_and(|show| show.has_unsaved_take())
            && !returning_to_owner
            && changes_slide_layout(id, &params, self.session.active())
        {
            let error = "finish or cancel the recorded take before changing slides".to_string();
            self.set_status(error.clone());
            return Err(error);
        }
        if matches!(id, "show.record" | "show.preview") && self.show.as_ref().is_some_and(|show| show.record_view.has_pending_notes()) {
            let error = "finish the notes edit before starting a show".to_string();
            self.set_status(error.clone());
            return Err(error);
        }
        if id == "show.record" && self.audio_recording() {
            let error = "Stop or cancel the audio recording before starting a show recording".to_string();
            self.set_status(error.clone());
            return Err(error);
        }
        if id == "show.record" && self.show.as_ref().is_some_and(|show| show.has_unsaved_take()) {
            let error = "Finish or cancel the recorded take before starting another".to_string();
            self.set_status(error.clone());
            return Err(error);
        }
        let pastes_slides = matches!(id, "edit.paste" | "edit.pasteSpecial")
            || (id == "edit.batch"
                && params.get("commands").and_then(Value::as_array).is_some_and(|commands| {
                    let paste = commands.iter().any(|c| matches!(c.get("id").and_then(Value::as_str), Some("edit.paste" | "edit.pasteSpecial")));
                    let copy = commands.iter().any(|c| matches!(c.get("id").and_then(Value::as_str), Some("edit.copy" | "edit.cut")));
                    // A paste-only batch changes slides when slides are already on the clipboard; a
                    // copy-then-paste batch cannot be decided before execution.
                    paste && (copy || !self.session.clipboard.slides.is_empty())
                }));
        if self.show.as_ref().is_some_and(|show| show.has_unsaved_take()) && pastes_slides && !self.session.clipboard.slides.is_empty() {
            let error = "finish or cancel the recorded take before pasting slides".to_string();
            self.set_status(error.clone());
            return Err(error);
        }
        let current = |d: &deckcraft_engine::DocState| (d.uid, d.selection.slide, d.current_slide().map(|slide| slide.id));
        let before = self.session.active().map(current);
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
                if !self.start_show(self.session.active().map(|d| d.selection.slide).unwrap_or(0), true) {
                    return Err("the staged recording must be saved or discarded first".into());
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
                if let Some(name) = p.get("custom").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    if self.session.active().and_then(|d| deckcraft_anim::ShowState::play_custom(&d.doc, name)).is_none() {
                        return Err(format!("custom show `{name}` has no playable slides"));
                    }
                    if !self.start_custom_show(name, false) {
                        return Err("the staged recording must be saved or discarded first".into());
                    }
                } else {
                    let from = self.show_from(p)?.unwrap_or_else(|| self.show_start_index());
                    if !self.start_show(from, false) {
                        return Err("the staged recording must be saved or discarded first".into());
                    }
                }
                if let Some(show) = self.show.as_mut() {
                    show.rehearse = p.get("rehearse").and_then(Value::as_bool).unwrap_or(false);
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
            "record.audioStart" => {
                self.start_audio_recording()?;
                return Ok(json!({"recording": true}));
            }
            "record.audioStop" => {
                self.stop_audio_recording()?;
                return Ok(json!({"recording": false}));
            }
            "record.audioCancel" => {
                if self.audio_recording() || self.record.has_pending() {
                    self.cancel_audio_recording();
                } else {
                    return Err("no audio recording is in progress".into());
                }
                return Ok(json!({"recording": false}));
            }
            "show.discardTake" => {
                let Some(show) = self.show.as_ref() else { return Err("no recording is open".into()) };
                if show.record_view.has_pending_notes() {
                    return Err("finish the notes edit before discarding the recording".into());
                }
                // An ordinary show shares the microphone with the standalone recorder: only a
                // take owned by the show may be discarded, and only then stopped.
                if !show.has_unsaved_take() && !show.take_save_failed() {
                    return Err("no recording is open".into());
                }
                let Some(mut show) = self.show.take() else { return Err("no recording is open".into()) };
                let owns_mic = show.record && !show.rehearse;
                if owns_mic {
                    self.stop_mic();
                }
                show.discard_take();
                self.show = None;
                self.media.stop_owned(media::Owner::Show);
                return Ok(json!({"discarded": true}));
            }
            "show.end" => {
                if self.show.as_ref().is_some_and(|show| show.record_view.has_pending_notes()) {
                    return Err("finish the notes edit before ending the show".into());
                }
                if let Some(mut show) = self.show.take() {
                    let now = show.last_now;
                    let saved = if let Some(doc) = self.session.active().map(|d| d.doc.clone()) {
                        crate::show::save_take(self, &mut show, &doc, now)
                    } else {
                        false
                    };
                    if saved {
                        show.record_view.finish_capture();
                        self.show = None;
                    } else {
                        show.record_view.stage_failed_take(now);
                        show.capturing = false;
                        show.end_recording();
                        self.show = Some(show);
                        return Err("the recording could not be saved; the take is still open".into());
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
            "app.saveAsDialog" => {
                // A refused save (a staged take, a missing presentation) must not read as success.
                if let SaveOutcome::Failed(reason) = self.save_as_outcome("deckcraft", None) {
                    return Err(reason);
                }
            }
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
                let _ = self.start_show(self.show_start_index(), false);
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
mod slide_guard_tests {
    use super::*;

    #[test]
    fn revert_is_a_layout_change_during_a_take() {
        for id in ["file.revert", "file.adopt", "file.recovery.open"] {
            assert!(changes_slide_layout(id, &json!({}), None), "{id}");
        }
    }

    #[test]
    fn an_unavailable_custom_show_is_not_reported_as_a_staged_recording() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        let err = app.run("show.start", json!({"custom": "missing"})).unwrap_err();
        assert!(err.contains("has no playable slides"), "{err}");
        assert!(!err.contains("staged recording"), "an absent custom show does not talk about a take: {err}");
    }

    #[test]
    fn staged_take_refuses_every_snapshot_save() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        let doc = app.session.active().unwrap().doc.clone();
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.record = true;
        show.record_view.captured = true;
        app.show = Some(show);
        for (id, params) in [
            ("file.save", json!({})),
            ("file.saveAs", json!({"path": "/nonexistent-deckcraft-test/should-not-write.pptx"})),
            ("file.saveTemplate", json!({"path": "/nonexistent-deckcraft-test/should-not-write.thmx"})),
            (
                "edit.batch",
                json!({"commands": [{"id": "slide.new"}, {"id": "file.saveAs", "params": {"path": "/nonexistent-deckcraft-test/x.pptx"}}]}),
            ),
        ] {
            let err = app.run(id, params).unwrap_err();
            assert!(err.contains("finish the recorded take before saving"), "{id}: {err}");
        }
    }

    /// A take belongs to one document: another document's save still writes, and a refused save
    /// is reported rather than swallowed.
    #[test]
    fn a_staged_take_blocks_only_its_own_document() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        let doc = app.session.active().unwrap().doc.clone();
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.record = true;
        show.record_view.captured = true;
        // The take belongs to the first document.
        let owner = app.session.active().unwrap().uid;
        show.bind_take_doc(owner);
        app.show = Some(show);
        app.session.execute("file.new", &json!({})).unwrap();
        let other = app.session.active().unwrap().uid;
        assert_ne!(owner, other, "the second document is another one");
        // The take's own document is refused.
        let err = app.run("file.save", json!({"uid": owner})).unwrap_err();
        assert!(err.contains("finish the recorded take before saving"), "{err}");
        // Another document's save is not refused by the take.
        let outcome = app.save_document(other);
        assert!(!matches!(outcome, crate::app::files::SaveOutcome::Failed(_)), "another document's save is not refused: {outcome:?}");
    }

    #[test]
    fn save_as_dialog_reports_a_refused_save_and_discard_take_keeps_edits() {
        let mut app = crate::test_harness::test_app(deckcraft_engine::Session::with_new(), crate::Services::default());
        app.session.execute("shape.insert", &json!({"preset": "rect", "rect": [100.0, 100.0, 50.0, 50.0]})).unwrap();
        let doc = app.session.active().unwrap().doc.clone();
        let owner = app.session.active().unwrap().uid;
        let mut show = crate::show::Show::new(&doc, 0, false, false);
        show.record = true;
        show.record_view.captured = true;
        show.bind_take_doc(owner);
        app.show = Some(show);
        // A refused Save As is an error, not an apparent success.
        let err = app.run("app.saveAsDialog", json!({})).unwrap_err();
        assert!(err.contains("finish the recorded take"), "{err}");
        // Discarding the take alone leaves the document's own edits in place and allows saving.
        let shapes = app.session.active().unwrap().doc.slides[0].shapes.len();
        let reply = app.run("show.discardTake", json!({})).unwrap();
        assert_eq!(reply["discarded"], json!(true));
        assert!(app.show.is_none(), "the recorder view closes");
        assert_eq!(app.session.active().unwrap().doc.slides[0].shapes.len(), shapes, "the document's edits survive the discard");
        let outcome = app.save_document(owner);
        assert!(!matches!(outcome, crate::app::files::SaveOutcome::Failed(_)), "saving works again once the take is discarded: {outcome:?}");
    }

    #[test]
    fn native_save_commands_are_guarded_by_pending_notes() {
        assert!(native_save_command("file.save", &json!({}), false), "desktop Save goes to the engine");
        assert!(!native_save_command("file.save", &json!({}), true), "the web host Save flushes notes itself");
        assert!(native_save_command("file.save", &json!({"path": "deck.pptx"}), true), "an explicit path is native");
        assert!(native_save_command("file.saveAs", &json!({"path": "deck.pptx"}), false));
        assert!(native_save_command("file.saveTemplate", &json!({"path": "deck.thmx"}), false));
        let batch = json!({"commands": [{"id": "slide.new"}, {"id": "file.saveAs", "params": {"path": "x"}}]});
        assert!(native_save_command("edit.batch", &batch, false));
        assert!(!native_save_command("edit.batch", &json!({"commands": [{"id": "slide.new"}]}), false));
    }
}
