use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use craft::host::{PickId, PickRequest, Picked, WriteIntent};
use deckcraft_engine::cmd::file::{
    WRITABLE_EXTENSIONS, format_for_path, is_presentation_save_format, mark_saved_snapshot, presentation_save_format, save_bytes,
};
use deckcraft_model::Presentation;

use super::{FilePlace, FilePurpose, FileTarget, LocatedPlace, RECENT_MAX, SlideApp, Target, UiRequest, Value, ViewMode, json, media};
use crate::PendingFile;
use crate::save_origin::{self, SaveOrigin};

pub(crate) fn smaller_pdf_label() -> &'static str {
    tl!("Smaller PDF (150 DPI)")
}

/// Keep the exporter default unless the user opted into a smaller raster.
pub(crate) fn pdf_resolution(mut params: Value, smaller: bool) -> Value {
    if smaller {
        params["dpi"] = json!(150);
    }
    params
}

/// The operation retained until its picker answers.
#[derive(Clone)]
pub(crate) enum FileOperation {
    /// Open or infer an operation from the supplied file.
    Apply(FilePurpose),
    /// Execute the captured command on the captured place.
    Command {
        /// The picker purpose, including the picture-bytes parameter policy.
        purpose: String,
        /// The registered command id.
        command: String,
        /// Parameters captured before the picker opens.
        params: Value,
        /// Slides selected for a transition sound when the request started.
        slides: Vec<deckcraft_model::SlideId>,
    },
    /// Offer slides from the supplied bytes without reading them again.
    Reuse {
        /// Whether inserted slides retain their source formatting.
        keep: bool,
    },
    /// Finish a document save or an exported copy.
    Save(SaveTransfer),
}

/// Serialized files and the completion shared by every copy in an export.
#[derive(Clone)]
pub(crate) struct SaveTransfer {
    source: SaveSource,
    files: Vec<(String, Vec<u8>)>,
    write_on_answer: bool,
    save_as: bool,
    batch: Rc<RefCell<SaveBatch>>,
}

#[derive(Clone)]
enum SaveSource {
    Document(Arc<Presentation>),
    Outline(Arc<Presentation>),
    Copy,
}

impl SaveSource {
    fn document_snapshot(&self) -> Option<&Arc<Presentation>> {
        match self {
            Self::Document(snapshot) => Some(snapshot),
            Self::Outline(_) | Self::Copy => None,
        }
    }

    /// The document this save is of, with the snapshot it saves: only a presentation's own Save and
    /// Save As have one. An outline or an exported copy has none, so the page can't confirm a
    /// document through it.
    fn origin(&self, uid: u64) -> Option<SaveOrigin> {
        self.document_snapshot().map(|snapshot| SaveOrigin { uid, snapshot: snapshot.clone() })
    }
}

struct SaveBatch {
    uid: u64,
    remaining: usize,
    outcome: SaveOutcome,
    /// The status message of the failure `outcome` holds, so it still shows in the interface
    /// language after the batch's later files set theirs.
    failure: Option<crate::i18n::Message>,
    instance: Option<Arc<()>>,
    deferred: bool,
}

/// The closing prompt's save result, including an outstanding file ticket.
#[derive(Clone, Debug)]
pub(crate) enum SaveOutcome {
    /// The service keeps a file of the serialized snapshot.
    Saved,
    /// The browser handed over a copy without recording a document file.
    Downloaded,
    /// The service could not complete the operation.
    Failed(String),
    /// The user dismissed the picker.
    Cancelled,
    /// The ticket has not answered yet.
    Pending,
}

fn succeeded(outcome: &SaveOutcome) -> bool {
    matches!(outcome, SaveOutcome::Saved | SaveOutcome::Downloaded)
}

fn captures_shapes(command: &str) -> bool {
    matches!(command, "shape.fill" | "picture.change")
}

fn open_request(purpose: &str) -> PickRequest {
    let request = PickRequest::open(purpose);
    match purpose {
        "picture" => request.filter("Pictures", &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff"]),
        "audio" => request
            .filter("Audio", &["wav", "mp3", "m4a", "m4b", "aac", "flac", "ogg", "oga", "opus", "aif", "aiff", "aifc", "caf", "wma", "weba", "mka"]),
        "video" => request.filter("Video", &["mp4", "m4v", "mov", "webm", "mkv", "wmv"]),
        "theme" => request.filter("Themes and presentations", &["thmx", "pptx", "potx", "ppsx"]).filter("Office Theme", &["thmx"]),
        _ => request
            .filter("Presentations", &["deckcraft", "pptx", "potx", "ppsx", "ppt", "pot", "pps"])
            .filter("DeckCraft", &["deckcraft"])
            .filter("PowerPoint", &["pptx", "potx", "ppsx"])
            .filter("PowerPoint 97-2003", &["ppt", "pot", "pps"])
            .filter("Outline", &["txt", "md", "rtf"]),
    }
}
fn purpose_of(purpose: &str) -> FilePurpose {
    match purpose {
        "document" | "open" => FilePurpose::Open,
        "picture" => FilePurpose::Picture,
        "audio" => FilePurpose::Audio,
        "video" => FilePurpose::Video,
        _ => FilePurpose::Infer,
    }
}

fn is_presentation_name(lower: &str) -> bool {
    lower.ends_with(".deckcraft")
        || lower.ends_with(".slidecraft")
        || lower.ends_with(".pptx")
        || lower.ends_with(".potx")
        || lower.ends_with(".ppsx")
        || lower.ends_with(".ppt")
        || lower.ends_with(".pot")
        || lower.ends_with(".pps")
}

/// File → Open keeps the requested operation: a presentation opens, an outline becomes slides.
fn open_command(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    if is_presentation_name(&lower) {
        Some("file.openBytes")
    } else if lower.ends_with(".txt") || lower.ends_with(".md") || lower.ends_with(".rtf") {
        Some("slide.fromOutline")
    } else {
        None
    }
}

/// A drop has no requested operation, so the name and bytes decide: a presentation opens,
/// then a recognised picture, sound or video is inserted, then an outline becomes slides.
fn infer_command(name: &str, bytes: &[u8]) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    if is_presentation_name(&lower) {
        return Some("file.openBytes");
    }
    let ct = deckcraft_engine::cmd::insert::content_type(name, bytes);
    if ct.starts_with("image/") {
        Some("insert.picture")
    } else if ct.starts_with("audio/") {
        Some("insert.audio")
    } else if ct.starts_with("video/") {
        Some("insert.video")
    } else if lower.ends_with(".txt") || lower.ends_with(".md") || lower.ends_with(".rtf") {
        Some("slide.fromOutline")
    } else {
        None
    }
}

fn command_for(purpose: FilePurpose, name: &str, bytes: &[u8]) -> Result<&'static str, String> {
    let cmd = match purpose {
        FilePurpose::Picture => Some("insert.picture"),
        FilePurpose::Audio => Some("insert.audio"),
        FilePurpose::Video => Some("insert.video"),
        FilePurpose::ChangePicture => deckcraft_engine::cmd::insert::content_type(name, bytes).starts_with("image/").then_some("picture.change"),
        FilePurpose::Open => open_command(name),
        FilePurpose::Infer => infer_command(name, bytes),
    };
    cmd.ok_or_else(|| format!("{name}: DeckCraft can't open this kind of file"))
}

impl SlideApp {
    /// Does this recent path exist on disk? Probed once per path per session and only on
    /// desktop (the web build has no file system to ask): a stat on a dead network share can
    /// block for seconds, so it must not repeat on every frame. A stale answer is harmless —
    /// opening still tries and reports, and a successful open re-probes.
    pub fn recent_exists(&mut self, path: &str) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = path;
            true
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(ok) = self.recent_checked.get(path) {
                return *ok;
            }
            // A stat on a dead network location (UNC share, URL) can block for the OS timeout,
            // so remote-looking paths are never probed: they stay unmarked and are judged when
            // opened. A disconnected mapped drive would still stall once — accepted.
            if path.starts_with("\\\\") || path.contains("://") {
                return true;
            }
            let ok = self.host.files().exists(Path::new(path));
            if self.recent_checked.len() > 64 {
                let live: std::collections::HashSet<&String> = self.ui.recent.iter().collect();
                self.recent_checked.retain(|p, _| live.contains(p));
            }
            self.recent_checked.insert(path.to_string(), ok);
            ok
        }
    }

    /// Drop a path from the Recent list (its file is gone or the user asked for it).
    pub fn forget_recent(&mut self, path: &str) {
        self.ui.recent.retain(|p| p != path);
        self.recent_checked.remove(path);
    }

    /// File › Close and Ctrl+W: closes the active presentation, asking first when it has unsaved
    /// changes (Save, Don't Save, Cancel), as PowerPoint does.
    pub fn close_presentation(&mut self) {
        match self.session.active() {
            None => {}
            Some(d) if d.is_dirty() => self.start_closing(craft::quit::CloseScope::Close, vec![d.uid]),
            Some(_) => {
                let _ = self.run("file.close", json!({}));
            }
        }
    }

    /// The file name a save or export suggests: the presentation's title with `ext`.
    fn suggested_name(&self, ext: &str) -> String {
        let name = self.session.active().map(|d| d.title()).unwrap_or_else(|| "Presentation".into());
        format!("{name}.{ext}")
    }

    /// Exports the active presentation as `fmt` (`pdf`, `png`, `pngAll`, `jpeg`, `jpegAll`, `pptx`,
    /// `deckcraft`, `outline`) through the installed file service. `extra` supplies export options.
    /// The presentation keeps its own file; a pending ticket returns false until it settles.
    pub fn export_as(&mut self, fmt: &str, extra: Value) -> bool {
        succeeded(&self.export_copies(fmt, extra, None))
    }

    fn export_copies(&mut self, fmt: &str, extra: Value, instance: Option<Arc<()>>) -> SaveOutcome {
        let Some((uid, doc, slide, title)) = self.session.active().map(|d| (d.uid, d.doc.clone(), d.selection.slide, d.title())) else {
            return SaveOutcome::Failed("no presentation is open".into());
        };
        let (ext, format, all) = match fmt {
            "pdf" => ("pdf", "pdf", false),
            "png" => ("png", "png", false),
            "pngAll" => ("png", "png", true),
            "jpeg" | "jpg" => ("jpg", "jpeg", false),
            "jpegAll" => ("jpg", "jpeg", true),
            "pptx" => ("pptx", "pptx", false),
            "outline" | "txt" => ("txt", "txt", false),
            "rtf" => ("rtf", "rtf", false),
            "deckcraft" => ("deckcraft", "deckcraft", false),
            "gif" => ("gif", "gif", false),
            other => {
                let message = crate::i18n::Message::Fmt("DeckCraft can't export “{format}”", vec![("format", other.to_string())]);
                let reason = message.english();
                self.set_status_message(message);
                return SaveOutcome::Failed(reason);
            }
        };
        let suggested = self.suggested_name(ext);
        let files = match format {
            "png" | "jpeg" => {
                let transparent = extra.get("transparentBackground").and_then(Value::as_bool).unwrap_or(false);
                web_image_files(&doc, slide, all, &title, ext, transparent)
            }
            _ => {
                let bytes = match format {
                    "pdf" => deckcraft_engine::cmd::file::pdf_bytes(&doc, &extra),
                    "gif" => deckcraft_engine::cmd::file::gif_bytes(&doc, &extra),
                    other => save_bytes(&doc, other),
                };
                match bytes {
                    Ok(bytes) => vec![(suggested.clone(), bytes)],
                    Err(e) => return self.file_failure(e.to_string()),
                }
            }
        };
        let source = if format == "txt" { SaveSource::Outline(doc) } else { SaveSource::Copy };
        self.submit_save(uid, source, files, &suggested, false, instance)
    }

    /// File › Print: DeckCraft prints through a PDF. On the desktop the PDF (with the Print page's
    /// layout, slides and options) is written to the temporary folder and opened in the system's
    /// PDF viewer, which has the printers; on the web it downloads.
    pub fn print_pdf(&mut self, params: Value) -> bool {
        if self.session.active().is_none() {
            return false;
        }
        let params = if params.is_object() { params } else { json!({}) };
        #[cfg(not(target_arch = "wasm32"))]
        if !self.host.files().browser_saves() {
            return self.print_preview(params);
        }
        self.export_as("pdf", params)
    }

    /// Writes the print PDF to a private temporary file and opens it in the system's PDF viewer.
    #[cfg(not(target_arch = "wasm32"))]
    fn print_preview(&mut self, params: Value) -> bool {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            self.print_preview_sequence = self.print_preview_sequence.wrapping_add(1);
            let sequence = self.print_preview_sequence;
            let status = self.print_preview_status_tx.clone();
            let ctx = self.print_preview_ctx.clone();
            let opened = self.print_preview_with(params, move |path| Self::open_print_preview(path, sequence, status, ctx));
            if opened {
                self.pending_print_preview_status = Some((sequence, self.status_generation));
            }
            opened
        }
        #[cfg(all(not(target_os = "linux"), not(target_os = "freebsd")))]
        self.print_preview_with(params, Self::open_print_preview)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn print_preview_with(&mut self, mut params: Value, open_target: impl FnOnce(&str) -> Result<(), String>) -> bool {
        let Some(title) = self.session.active().map(|d| d.title()) else {
            return false;
        };
        let title: String = title.chars().map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-') { c } else { '_' }).collect();
        let preview_path = match self.print_previews.create("deckcraft-print", &format!("{title} (print).pdf")) {
            Ok(path) => path,
            Err(e) => {
                self.set_status_message(crate::i18n::Message::Fmt(
                    "Couldn't create a private print preview: {error}",
                    vec![("error", e.to_string())],
                ));
                return false;
            }
        };
        let path = preview_path.to_string_lossy().to_string();
        if let Some(o) = params.as_object_mut() {
            o.insert("path".into(), json!(path));
            o.insert("format".into(), json!("pdf"));
        }
        match self.run("file.export", params) {
            Ok(_) => match open_target(&path) {
                Ok(()) => {
                    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                    self.set_status(tl!("Opening the presentation PDF with the system viewer"));
                    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
                    self.set_status(tl!("Sent the presentation PDF to the system viewer"));
                    true
                }
                Err(e) => {
                    self.set_status(format!("{}: {e}", tl!("Couldn't open the PDF print preview")));
                    false
                }
            },
            Err(_) => {
                self.print_previews.discard(&preview_path);
                false
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(crate) fn xdg_open_print_preview_command(path: &Path) -> Result<std::process::Command, String> {
        let path = std::path::absolute(path).map_err(|error| error.to_string())?;
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path);
        command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        Ok(command)
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn open_print_preview(
        path: &str,
        sequence: u64,
        status: std::sync::mpsc::Sender<(u64, Result<(), String>)>,
        ctx: egui::Context,
    ) -> Result<(), String> {
        let mut command = Self::xdg_open_print_preview_command(Path::new(path))?;
        spawn_with_reaper(
            move || command.spawn(),
            move |result| {
                drop(status.send((sequence, result)));
                ctx.request_repaint();
            },
        )
    }

    #[cfg(all(not(target_arch = "wasm32"), not(any(target_os = "linux", target_os = "freebsd"))))]
    fn open_print_preview(path: &str) -> Result<(), String> {
        craft::platform::open::open_external(path)
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(super) fn poll_print_preview_status(&mut self) {
        while let Ok((sequence, result)) = self.print_preview_status_rx.try_recv() {
            if !should_apply_print_preview_completion(
                sequence,
                self.print_preview_sequence,
                self.pending_print_preview_status,
                self.status_generation,
            ) {
                continue;
            }
            self.pending_print_preview_status = None;
            match result {
                Ok(()) => self.set_status(tl!("The PDF viewer launcher exited successfully")),
                Err(error) => self.set_status(format!("{}: {error}", tl!("Couldn't open the PDF print preview"))),
            }
        }
    }

    /// Pick a document or outline without borrowing a platform picker closure.
    pub(crate) fn pick_and_open(&mut self) {
        self.queue_file_pick("document", FileOperation::Apply(purpose_of("document")));
    }

    pub fn open_path(&mut self, path: &str) -> Result<(), String> {
        if self.show_if_open(path) {
            return Ok(());
        }
        let files = self.host.files();
        let loaded = deckcraft_engine::cmd::file::read_presentation_file_with(
            path,
            |path| files.read_metadata(Path::new(path)).map_err(|e| e.to_string()),
            |path| files.read(Path::new(path)).map_err(|e| e.to_string()),
        )
        .map_err(|e| e.to_string())?;
        let token = self.session.stage_loaded(loaded);
        self.session.execute("file.adopt", &json!({"path": path, "token": token})).map_err(|e| e.to_string())?;
        self.note_recent(path);
        Ok(())
    }

    /// Files the system hands over (the command line, a double-click through the file
    /// association), opened in order. When the last one is a PowerPoint Show (`.ppsx`, or the
    /// 97-2003 `.pps`), its slide show starts at once from where Play from Start begins, as
    /// PowerPoint does; anything else opens for editing, and File › Open opens a `.ppsx` for
    /// editing too. Each file that couldn't be opened posts its reason to the status line; they are returned with it.
    pub fn open_from_system(&mut self, paths: &[String]) -> Vec<(String, String)> {
        let mut failed = Vec::new();
        let mut last = None;
        for p in paths {
            match self.open_path(p) {
                Ok(()) => last = Some(p),
                Err(e) => {
                    self.set_status(e.clone());
                    failed.push((p.clone(), e));
                }
            }
        }
        if last.is_some_and(|p| {
            let p = p.to_ascii_lowercase();
            p.ends_with(".ppsx") || p.ends_with(".pps")
        }) {
            self.start_show(self.show_start_index(), false);
        }
        failed
    }

    /// A presentation was opened from `path`: first in the recent list, shown in Normal view.
    pub(crate) fn note_recent(&mut self, path: &str) {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        self.invalidate_pending_print_preview_status();
        self.status = None; // an older error (a missing file just before this one) must not linger
        self.recent_checked.remove(path);
        self.ui.recent.retain(|p| p != path);
        self.ui.recent.insert(0, path.to_string());
        self.ui.recent.truncate(RECENT_MAX);
        self.ui.view = ViewMode::Normal;
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(super) fn invalidate_pending_print_preview_status(&mut self) {
        self.pending_print_preview_status = None;
    }

    /// Transitions › Sound › Other Sound…: pick an audio file for the selected slides.
    pub(crate) fn pick_transition_sound(&mut self) {
        self.pick_and_insert("audio", "transition.sound");
    }

    /// Ask for the presentation whose slides will be offered for reuse.
    pub(super) fn pick_and_reuse(&mut self, keep: bool) {
        self.queue_file_pick("document", FileOperation::Reuse { keep });
    }

    /// Read a named source once before offering its slides for reuse.
    pub(crate) fn begin_reuse(&mut self, path: String, keep: bool) {
        let target = self.capture_file_target();
        match self.host.files().read(Path::new(&path)) {
            Ok(bytes) => self.begin_reuse_bytes(&path, &bytes, keep, target),
            Err(e) => self.set_status(e.to_string()),
        }
    }

    fn begin_reuse_bytes(&mut self, path: &str, bytes: &[u8], keep: bool, target: FileTarget) {
        // Browser Contents have no native path to reopen, so reuse consumes the supplied bytes.
        let name = Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let source = json!({"name": name, "data": deckcraft_engine::cmd::base64_encode(bytes)});
        match self.session.execute("slide.reuseList", &source) {
            Ok(list) => {
                self.reuse_target = Some(target);
                self.open_dialog("reuseSlides", json!({"path": path, "source": source, "keep": keep, "slides": list["slides"]}));
            }
            Err(e) => self.set_status(e.to_string()),
        }
    }

    /// Insert the chosen source slides at the stable place captured by the picker.
    /// An error retains the chosen slides so the form can show the reason and retry.
    pub fn reuse_slides(&mut self, source: &Value, keep: bool, picked: &[usize]) -> Result<(), String> {
        let mut args = if source.is_object() { source.clone() } else { json!({}) };
        args["keepFormatting"] = json!(keep);
        args["slides"] = json!(picked);
        let result = match self.reuse_target {
            Some(target) if !self.viewing_target(&target) => self.execute_on_target(&target, "Reuse Slides", "slide.reuse", &args, &[]),
            _ => self.session.execute("slide.reuse", &args).map_err(|e| e.to_string()),
        };
        match result {
            Ok(out) => {
                self.reuse_target = None;
                let lost = out.get("lostLinks").and_then(Value::as_u64).unwrap_or(0);
                self.set_status_message(if lost > 0 {
                    crate::i18n::Message::Count(
                        lost,
                        "Removed {n} link to a slide that was not reused",
                        "Removed {n} links to slides that were not reused",
                    )
                } else {
                    crate::i18n::Message::Count(picked.len() as u64, "Inserted {n} slide", "Inserted {n} slides")
                });
                Ok(())
            }
            Err(e) => {
                self.set_status(e.clone());
                Err(e)
            }
        }
    }

    /// Pick a file for an insertion command at the current place.
    pub(crate) fn pick_and_insert(&mut self, purpose: &str, cmd: &str) {
        self.pick_and_run(purpose, cmd, json!({}));
    }

    /// Pick a file for a registered command, retaining its parameters and shape targets.
    pub(crate) fn pick_and_run(&mut self, purpose: &str, command: &str, params: Value) {
        let mut params = if params.is_object() { params } else { json!({}) };
        if captures_shapes(command) && params.get("ids").is_none() && params.get("id").is_none() {
            params["ids"] = json!(self.session.active().map(|d| d.selection.shapes.clone()).unwrap_or_default());
        }
        let slides =
            if command == "transition.sound" { self.session.active().map(|d| d.selection.slides.to_vec()).unwrap_or_default() } else { Vec::new() };
        self.queue_file_pick(purpose, FileOperation::Command { purpose: purpose.into(), command: command.into(), params, slides });
    }

    fn queue_file_pick(&mut self, purpose: &str, operation: FileOperation) {
        let target = self.capture_file_target();
        let ticket = self.host.files().pick(open_request(purpose));
        self.pending_files.push(PendingFile { ticket, operation, target });
    }

    /// Ask for a new file of the active document in the requested format.
    pub fn save_as_dialog(&mut self, format: &str) {
        let _ = self.save_as_outcome(format, None);
    }

    fn save_as_outcome(&mut self, format: &str, instance: Option<Arc<()>>) -> SaveOutcome {
        let Some(uid) = self.session.active().map(|d| d.uid) else {
            return SaveOutcome::Failed("no presentation is open".into());
        };
        let ext = if format == "pptx" { "pptx" } else { "deckcraft" };
        let suggested = self.suggested_name(ext);
        self.save_as_outcome_for(uid, ext, &suggested, instance)
    }

    /// Ask for a new file for the named document, even if another document is now active.
    pub(crate) fn save_as_outcome_for(&mut self, uid: u64, format: &str, suggested: &str, instance: Option<Arc<()>>) -> SaveOutcome {
        let Some(doc) = self.session.documents().iter().find(|doc| doc.uid == uid) else {
            return SaveOutcome::Failed("the presentation is no longer open".into());
        };
        let snapshot = doc.doc.clone();
        if self.document_save_pending(uid) {
            return self.file_failure("A save of this presentation is still waiting".into());
        }
        let ext = if is_presentation_save_format(format) { format } else { "deckcraft" };
        let name = suggested.to_owned();
        let bytes = match save_bytes(&snapshot, ext) {
            Ok(bytes) => bytes,
            Err(e) => return self.file_failure(e.to_string()),
        };
        self.submit_save(uid, SaveSource::Document(snapshot), vec![(name.clone(), bytes)], &name, true, instance)
    }

    /// Save every dirty document; outstanding tickets are retained without resubmission.
    pub fn save_all(&mut self) -> bool {
        let dirty: Vec<u64> = self.session.documents().iter().filter(|d| d.is_dirty()).map(|d| d.uid).collect();
        let mut complete =
            !self.pending_files.iter().any(|p| matches!(&p.operation, FileOperation::Save(s) if s.source.document_snapshot().is_some()));
        for uid in dirty {
            if !succeeded(&self.save_document(uid)) {
                complete = false;
            }
        }
        complete
    }

    /// Save the active document through its installed file service.
    pub fn save(&mut self) {
        if let Some(uid) = self.session.active().map(|d| d.uid) {
            let _ = self.save_document(uid);
        }
    }

    /// A file the page that keeps the files sent (`?host=parent`), with the name it sent, if any.
    /// It opens as File › Open opens it on the desktop: a presentation as itself, an outline
    /// (.txt, .md, .rtf) as a new untitled presentation. The name is the presentation's file only
    /// when the page sent one with a presentation extension and the file is an intact
    /// presentation, so Save hands it back under that name and format (except a type DeckCraft
    /// can't write, such as a legacy .slidecraft, which Save writes as a new .deckcraft); anything
    /// else (no name, an outline, a damaged file opened as a repaired copy) is untitled, and its
    /// first Save is a new file. The first presentation that opens takes the place of the empty one host mode started
    /// with ([`Self::start_for_host`]), if that one is still open, untitled and unchanged; later
    /// files open beside the others.
    pub fn open_from_host(&mut self, name: Option<&str>, bytes: &[u8]) {
        let blank = self.host_start.filter(|&uid| self.session.documents().iter().any(|d| d.uid == uid && d.path.is_none() && !d.is_dirty()));
        let before = self.session.documents().len();
        let shown = name.unwrap_or("Presentation");
        let named = name.is_some_and(|n| is_presentation_name(&n.to_ascii_lowercase()));
        let opened = deckcraft_engine::cmd::file::loaded_file(shown, bytes).and_then(|mut f| {
            // `file.adopt` only retains a presentation path when the page supplied such a name.
            if !named {
                f.format = None;
            }
            let token = self.session.stage_loaded(f);
            self.session.execute("file.adopt", &json!({"path": shown, "token": token}))
        });
        if let Err(e) = opened {
            self.notify(e.to_string());
        }
        self.drain_requests();
        if self.session.documents().len() <= before {
            return;
        }
        self.host_start = None;
        if let Some(opened) = self.session.active().map(|d| d.uid)
            && let Some(i) = self.session.documents().iter().position(|d| Some(d.uid) == blank)
        {
            self.session.close_document(i);
            if let Some(i) = self.session.documents().iter().position(|d| d.uid == opened) {
                self.session.set_active(i);
            }
        }
    }

    /// Host mode (`?host=parent`) starts with an empty presentation instead of the sample, for
    /// the first file the page sends to take its place ([`Self::open_from_host`]).
    pub fn start_for_host(&mut self) -> Result<(), String> {
        self.run("file.new", json!({}))?;
        self.host_start = self.session.active().map(|d| d.uid);
        Ok(())
    }

    /// Act on requests commands left for the UI.
    pub(super) fn drain_requests(&mut self) {
        for r in std::mem::take(&mut self.session.ui_requests) {
            match r {
                UiRequest::Dialog { id, params } => self.open_dialog(&id, params),
                UiRequest::Pane { id } => self.ui.pane = Some(id),
                UiRequest::StartShow { from } => self.start_show(from, false),
                UiRequest::Message { text } => self.set_status(text),
                UiRequest::PickFile { purpose } => {
                    if purpose == "saveAs" {
                        self.save_as_dialog("deckcraft");
                    }
                }
                UiRequest::Media { action, shape, ms, selection } => {
                    let owner = if self.show.is_some() { media::Owner::Show } else { media::Owner::Editor };
                    // The command resolved `shape` on the editor's slide when it ran, also while a
                    // show runs; a slide or selection change after it in the same batch doesn't
                    // move it.
                    if let Some((uid, doc)) = self.session.active().map(|d| (d.uid, d.doc.clone())) {
                        self.media.request(uid, &doc, selection.slide, &action, (shape, ms), owner);
                        if owner == media::Owner::Editor {
                            self.note_editor_media(shape, &selection);
                        }
                    }
                }
            }
        }
    }

    /// Apply a drop at the place captured by the pass that receives its bytes.
    pub(crate) fn open_or_insert_bytes(&mut self, name: &str, bytes: Vec<u8>) {
        let target = self.capture_file_target();
        self.apply_external_file(FileOperation::Apply(purpose_of("drop")), target, name, &bytes);
    }

    fn capture_file_target(&self) -> FileTarget {
        let Some(d) = self.session.active() else {
            return FileTarget::Absent;
        };
        let place = match d.selection.target {
            Target::Slides => match d.current_slide() {
                Some(s) => FilePlace::Slide(s.id),
                None => FilePlace::Unspecified,
            },
            Target::Master { master } => match d.doc.masters.get(master) {
                Some(m) => FilePlace::Master(m.id),
                None => FilePlace::Unspecified,
            },
            Target::Layout { master, layout } => match d.doc.masters.get(master) {
                Some(m) => match m.layouts.get(layout) {
                    Some(l) => FilePlace::Layout { master: m.id, layout: l.id },
                    None => FilePlace::Unspecified,
                },
                None => FilePlace::Unspecified,
            },
            t @ (Target::Handout | Target::NotesMaster) => FilePlace::NotesPage(t),
        };
        FileTarget::Document { doc: d.uid, place }
    }

    /// True when the user is still looking at the place this request captured.
    fn viewing_target(&self, target: &FileTarget) -> bool {
        let FileTarget::Document { doc, place } = target else {
            return false;
        };
        let Some(d) = self.session.active() else {
            return false;
        };
        if d.uid != *doc {
            return false;
        }
        match place {
            FilePlace::Slide(id) => d.selection.target == Target::Slides && d.current_slide().is_some_and(|s| s.id == *id),
            FilePlace::Master(id) => {
                matches!(d.selection.target, Target::Master { master } if d.doc.masters.get(master).is_some_and(|m| m.id == *id))
            }
            FilePlace::Layout { master, layout } => {
                matches!(d.selection.target, Target::Layout { master: mi, layout: li }
                    if d.doc.masters.get(mi).is_some_and(|m| m.id == *master && m.layouts.get(li).is_some_and(|l| l.id == *layout)))
            }
            FilePlace::NotesPage(t) => d.selection.target == *t,
            FilePlace::Unspecified => false,
        }
    }

    fn apply_external_file(&mut self, operation: FileOperation, target: FileTarget, name: &str, bytes: &[u8]) {
        let (cmd, mut params, picture, slides) = match operation {
            FileOperation::Apply(purpose) => {
                let cmd = match command_for(purpose, name, bytes) {
                    Ok(cmd) => cmd,
                    Err(e) => {
                        self.set_status(e);
                        return;
                    }
                };
                let params = if cmd == "slide.fromOutline" {
                    json!({"text": deckcraft_engine::cmd::file::outline_text(bytes), "markdown": name.to_ascii_lowercase().ends_with(".md")})
                } else {
                    json!({})
                };
                (cmd.to_string(), params, false, Vec::new())
            }
            FileOperation::Command { purpose, command, params, slides } => (command, params, purpose == "picture", slides),
            FileOperation::Reuse { keep } => {
                self.begin_reuse_bytes(name, bytes, keep, target);
                return;
            }
            FileOperation::Save(_) => return,
        };
        if cmd == "picture.change"
            && let Err(e) = command_for(FilePurpose::ChangePicture, name, bytes)
        {
            self.set_status(e);
            return;
        }
        params["name"] = json!(name);
        params["data"] = json!(deckcraft_engine::cmd::base64_encode(bytes));
        if picture {
            params["picture"] = params["data"].clone();
        }
        let result = if cmd == "file.openBytes" || (self.viewing_target(&target) && !captures_shapes(&cmd) && cmd != "transition.sound") {
            self.session.execute(&cmd, &params).map(|_| ()).map_err(|e| e.to_string())
        } else {
            self.execute_on_target(&target, name, &cmd, &params, &slides).map(|_| ())
        };
        match result {
            Err(e) if cmd == "file.openBytes" => self.notify(e),
            Err(e) => self.set_status(e),
            Ok(()) => {}
        }
        self.drain_requests();
    }

    /// Run on the captured place and slide selection, restoring the user's current view afterward.
    /// A missing document or slide cancels the file. Returns the command's result.
    fn execute_on_target(
        &mut self,
        target: &FileTarget,
        name: &str,
        cmd: &str,
        params: &Value,
        slides: &[deckcraft_model::SlideId],
    ) -> Result<Value, String> {
        let FileTarget::Document { doc, place } = target else {
            self.session.execute("file.new", &json!({})).map_err(|e| e.to_string())?;
            return self.session.execute(cmd, params).map_err(|e| e.to_string());
        };
        let Some(idx) = self.session.documents().iter().position(|d| d.uid == *doc) else {
            return Err(format!("{name} was not applied: the presentation it was chosen for is closed"));
        };
        let view = self.session.active_index();
        let saved = self.session.documents().get(idx).map(|d| d.selection.clone());
        let viewed = self.session.documents().get(idx).and_then(|d| d.doc.slides.get(d.selection.slide)).map(|s| s.id);
        self.session.set_active(idx);
        let located = match self.locate_place(place) {
            Ok(located) => located,
            Err(e) => {
                self.restore_file_view(view);
                return Err(format!("{name} was not applied: {e}"));
            }
        };
        if let Some(st) = self.session.active_mut() {
            st.selection.target = located.target;
            if let Some(slide) = located.slide {
                st.selection.slide = slide;
                st.selection.slides = slides.iter().copied().filter(|id| st.doc.slide(*id).is_some()).collect();
            }
            st.selection.shapes.clear();
            st.selection.text = None;
            st.selection.cells = None;
        }
        let result = self.validate_file_shapes(cmd, params).and_then(|()| self.session.execute(cmd, params).map_err(|e| e.to_string()));
        if let (Some(mut sel), Some(st)) = (saved, self.session.active_mut()) {
            // Restore A before reactivating B; insertion can have shifted A's viewed slide.
            if let Some(i) = viewed.and_then(|id| st.doc.slide_index(id)) {
                sel.slide = i;
            }
            st.selection = sel;
        }
        self.restore_file_view(view);
        result
    }

    fn validate_file_shapes(&self, command: &str, params: &Value) -> Result<(), String> {
        if captures_shapes(command) {
            let d = self.session.doc().map_err(|e| e.to_string())?;
            let ids = params.get("ids").and_then(Value::as_array).map(Vec::as_slice);
            let single = params.get("id").map(std::slice::from_ref);
            for id in ids.or(single).unwrap_or_default() {
                if let Some(id) = id.as_u64().and_then(|id| u32::try_from(id).ok())
                    && d.shape(deckcraft_model::ShapeId(id)).is_none()
                {
                    return Err("the shape it was chosen for was deleted".into());
                }
            }
        }
        Ok(())
    }

    fn restore_file_view(&mut self, view: Option<usize>) {
        if let Some(i) = view
            && i < self.session.documents().len()
        {
            self.session.set_active(i);
        }
    }

    fn locate_place(&self, place: &FilePlace) -> Result<LocatedPlace, String> {
        let d = self.session.doc().map_err(|e| e.to_string())?;
        match place {
            FilePlace::Slide(id) => {
                let slide = d.doc.slide_index(*id).ok_or_else(|| "the slide it was chosen for was deleted".to_string())?;
                Ok(LocatedPlace { target: Target::Slides, slide: Some(slide) })
            }
            FilePlace::Master(id) => {
                let master =
                    d.doc.masters.iter().position(|m| m.id == *id).ok_or_else(|| "the slide master it was chosen for was deleted".to_string())?;
                Ok(LocatedPlace { target: Target::Master { master }, slide: None })
            }
            FilePlace::Layout { master, layout } => {
                let mi =
                    d.doc.masters.iter().position(|m| m.id == *master).ok_or_else(|| "the slide master it was chosen for was deleted".to_string())?;
                let li = d
                    .doc
                    .masters
                    .get(mi)
                    .and_then(|m| m.layouts.iter().position(|l| l.id == *layout))
                    .ok_or_else(|| "the layout it was chosen for was deleted".to_string())?;
                Ok(LocatedPlace { target: Target::Layout { master: mi, layout: li }, slide: None })
            }
            FilePlace::NotesPage(t) => Ok(LocatedPlace { target: *t, slide: None }),
            FilePlace::Unspecified => Err("there was no slide to put it on".into()),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn should_apply_print_preview_completion(
    completion_sequence: u64,
    current_sequence: u64,
    pending_status: Option<(u64, u64)>,
    current_status_generation: u64,
) -> bool {
    completion_sequence == current_sequence
        && pending_status.is_some_and(|(sequence, generation)| sequence == completion_sequence && generation == current_status_generation)
}

/// Images for the browser download: the current slide, or every slide (named `<name>1.png`,
/// `<name>2.png`... like the native export) when `all`. `transparent` leaves the slide
/// background out (PNG only, #784).
pub(crate) fn web_image_files(
    doc: &deckcraft_model::Presentation,
    current: usize,
    all: bool,
    name: &str,
    ext: &str,
    transparent: bool,
) -> Vec<(String, Vec<u8>)> {
    let slides: Vec<usize> = if all { (0..doc.slides.len()).collect() } else { vec![current] };
    let single = slides.len() == 1;
    let scale = 2.0;
    let dpi = deckcraft_render::dpi_for_scale(scale);
    slides
        .into_iter()
        .enumerate()
        .map(|(k, i)| {
            let opts = deckcraft_render::RenderOpts { scale, transparent_background: transparent && ext == "png", ..Default::default() };
            let img = deckcraft_render::render_slide(doc, i, &opts);
            let bytes = if ext == "png" { img.to_png_at(dpi) } else { img.to_jpeg_at(92, Some(dpi)) };
            let file = image_file_name(name, ext, k, single);
            (file, bytes)
        })
        .collect()
}

impl SlideApp {
    /// Takes only answered tickets; a second pass cannot replay an answer consumed by the first.
    pub(crate) fn take_file_answers(&mut self) {
        let tickets: Vec<PickId> = self.pending_files.iter().map(|p| p.ticket).collect();
        for ticket in tickets {
            self.take_file_answer(ticket);
        }
    }

    fn take_file_answer(&mut self, ticket: PickId) {
        let Some(answer) = self.host.files().take_answer(ticket) else {
            return;
        };
        let Some(at) = self.pending_files.iter().position(|p| p.ticket == ticket) else {
            return;
        };
        let pending = self.pending_files.remove(at);
        if let FileOperation::Save(transfer) = pending.operation {
            self.finish_save(transfer, answer);
            return;
        }
        match answer {
            Picked::Paths(paths) => {
                for path in paths {
                    let name = path.to_string_lossy().to_string();
                    if matches!(pending.operation, FileOperation::Apply(FilePurpose::Open)) && open_command(&name) == Some("file.openBytes") {
                        self.open_path_in_background(&name);
                    } else {
                        match self.host.files().read(&path) {
                            Ok(bytes) => self.apply_external_file(pending.operation.clone(), pending.target, &name, &bytes),
                            Err(e) => self.set_status(e.to_string()),
                        }
                    }
                }
            }
            Picked::Contents(files) => {
                for (name, bytes) in files {
                    self.apply_external_file(pending.operation.clone(), pending.target, &name, &bytes);
                }
            }
            Picked::Failed(e) | Picked::Unavailable(e) => self.set_status(e),
            Picked::Cancelled => {}
            _ => self.set_status("The file picker did not return an open file"),
        }
    }

    /// Saves the named document without changing which document the user is viewing.
    pub(crate) fn save_document(&mut self, uid: u64) -> SaveOutcome {
        if self.document_save_pending(uid) {
            return SaveOutcome::Pending;
        }
        let Some(d) = self.session.documents().iter().find(|d| d.uid == uid) else {
            let outcome = SaveOutcome::Failed("the presentation is closed".into());
            self.save_settled(uid, outcome.clone());
            return outcome;
        };
        let snapshot = d.doc.clone();
        let mut own = d.path.clone();
        let (name, format, refused) = save_target(d);
        if let Some(original) = refused {
            // A file DeckCraft can't write (.pptm, a legacy .slidecraft …) is never written in
            // place: Save asks for a new file instead, as an untitled document's Save does.
            let ext = Path::new(&name).extension().unwrap_or_default().to_string_lossy();
            self.set_status_message(crate::i18n::Message::Fmt(
                "DeckCraft can't save {original} in its file type; choose a name to save a copy as .{ext}",
                vec![("original", original.to_string()), ("ext", ext.to_string())],
            ));
            own = None;
        }
        let bytes = match save_bytes(&snapshot, format) {
            Ok(bytes) => bytes,
            Err(e) => {
                let outcome = self.file_failure(e.to_string());
                self.save_settled(uid, outcome.clone());
                return outcome;
            }
        };
        if !self.host.files().browser_saves()
            && let Some(path) = own.as_ref()
        {
            let batch =
                Rc::new(RefCell::new(SaveBatch { uid, remaining: 1, outcome: SaveOutcome::Saved, failure: None, instance: None, deferred: false }));
            let transfer = SaveTransfer {
                source: SaveSource::Document(snapshot),
                files: vec![(name, bytes)],
                write_on_answer: true,
                save_as: false,
                batch: batch.clone(),
            };
            self.finish_save(transfer, Picked::Saved { path: PathBuf::from(path), file_type: None });
            return batch.borrow().outcome.clone();
        }
        self.submit_save(uid, SaveSource::Document(snapshot), vec![(name.clone(), bytes)], &name, own.is_none(), None)
    }

    /// Delivers terminal outcomes to the closing pump, which owns all guard transitions.
    pub(crate) fn save_settled(&mut self, uid: u64, outcome: SaveOutcome) {
        if !matches!(outcome, SaveOutcome::Pending)
            && let Some(closing) = self.dialogs.closing.as_mut()
        {
            closing.settle(uid, outcome);
        }
    }

    /// Save As with completion intent for this particular File view.
    pub(crate) fn backstage_save_as(&mut self, format: &str, instance: Arc<()>) -> SaveOutcome {
        self.save_as_outcome(format, Some(instance))
    }

    /// Export with completion intent shared by every copy of this particular File view.
    pub(crate) fn backstage_export_as(&mut self, format: &str, extra: Value, instance: Arc<()>) -> SaveOutcome {
        self.export_copies(format, extra, Some(instance))
    }

    pub(crate) fn document_save_pending(&self, uid: u64) -> bool {
        self.pending_files
            .iter()
            .any(|p| matches!(&p.operation, FileOperation::Save(s) if s.source.document_snapshot().is_some() && s.batch.borrow().uid == uid))
    }

    fn file_failure(&mut self, reason: String) -> SaveOutcome {
        self.set_status(reason.clone());
        SaveOutcome::Failed(reason)
    }

    /// A save of `name` that failed with `error`: the status bar shows the message in the interface
    /// language, and the outcome and the control channel keep the English text (#2110).
    fn save_failure(&mut self, name: &str, error: String) -> SaveOutcome {
        let message = crate::i18n::Message::Fmt("Couldn't save {name}: {error}", vec![("name", name.to_owned()), ("error", error)]);
        let reason = message.english();
        self.set_status_message(message);
        SaveOutcome::Failed(reason)
    }

    fn submit_save(
        &mut self,
        uid: u64,
        source: SaveSource,
        files: Vec<(String, Vec<u8>)>,
        suggested: &str,
        save_as: bool,
        instance: Option<Arc<()>>,
    ) -> SaveOutcome {
        if files.is_empty() {
            return self.file_failure("There are no slides to export".into());
        }
        let browser = self.host.files().browser_saves();
        let batch = Rc::new(RefCell::new(SaveBatch {
            uid,
            remaining: if browser { files.len() } else { 1 },
            outcome: SaveOutcome::Saved,
            failure: None,
            instance,
            deferred: false,
        }));
        let target = FileTarget::Document { doc: uid, place: FilePlace::Unspecified };
        let request = |name: &str| {
            let ext = Path::new(name).extension().and_then(|s| s.to_str()).unwrap_or("deckcraft");
            PickRequest::save("document").file_name(name).suggested_extension(ext).filter(ext, &[ext]).save_as(save_as)
        };
        let mut tickets = Vec::new();
        if browser {
            for (name, bytes) in files {
                // The page's confirmation of a presentation's save is bound to this document now, at
                // post time; a copy (no origin) is done once the page took it.
                let origin = source.origin(uid);
                let ticket = save_origin::posting(origin, || self.host.files().save(request(&name), bytes));
                self.pending_files.push(PendingFile {
                    ticket,
                    target,
                    operation: FileOperation::Save(SaveTransfer {
                        source: source.clone(),
                        files: vec![(name, Vec::new())],
                        write_on_answer: false,
                        save_as,
                        batch: batch.clone(),
                    }),
                });
                tickets.push(ticket);
            }
        } else {
            let mut request = request(suggested);
            if source.document_snapshot().is_some()
                && let Some(doc) = self.session.documents().iter().find(|doc| doc.uid == uid)
                && let Some(origin) = &doc.powerpoint_source_directory
            {
                let directory = doc
                    .path
                    .as_deref()
                    .filter(|path| presentation_save_format(path).is_some())
                    .and_then(|path| std::path::absolute(path).ok())
                    .and_then(|path| path.parent().map(Path::to_path_buf))
                    .unwrap_or_else(|| origin.clone());
                request = request.directory(directory);
            }
            let ticket = self.host.files().pick(request);
            self.pending_files.push(PendingFile {
                ticket,
                target,
                operation: FileOperation::Save(SaveTransfer { source, files, write_on_answer: true, save_as, batch: batch.clone() }),
            });
            tickets.push(ticket);
        }
        // Ownership is registered before taking even an immediately available answer.
        for ticket in tickets {
            self.take_file_answer(ticket);
        }
        let mut batch = batch.borrow_mut();
        if batch.remaining == 0 {
            batch.outcome.clone()
        } else {
            batch.deferred = true;
            SaveOutcome::Pending
        }
    }

    fn finish_save(&mut self, transfer: SaveTransfer, picked: Picked) {
        let uid = transfer.batch.borrow().uid;
        let name = transfer.files.first().map(|(name, _)| name.as_str()).unwrap_or("Presentation");
        let records = picked.records_file();
        let outcome = match picked {
            Picked::Saved { path, .. } => {
                let result = self.write_saved_files(&transfer, &path).and_then(|()| {
                    if records && let Some(snapshot) = transfer.source.document_snapshot() {
                        let file = path.to_string_lossy().to_string();
                        if self.host.files().saves_to_page() && presentation_save_format(&file) == Some("deckcraft") {
                            // The page hosting the app took the bytes: this is the file from now on, but the
                            // presentation counts as saved only once the page confirms it stored them.
                            self.session.set_saved_path(uid, file.clone());
                        } else {
                            mark_saved_snapshot(&mut self.session, uid, snapshot.clone(), Some(file.clone())).map_err(|e| e.to_string())?;
                        }
                        self.ui.recent.retain(|p| p != &file);
                        self.ui.recent.insert(0, file);
                        self.ui.recent.truncate(RECENT_MAX);
                    }
                    Ok(())
                });
                match result {
                    Ok(()) => {
                        self.set_status_message(crate::i18n::Message::Fmt("Saved {name}", vec![("name", path.display().to_string())]));
                        SaveOutcome::Saved
                    }
                    Err(e) => self.save_failure(name, e.to_string()),
                }
            }
            Picked::Downloaded(name) => {
                self.set_status_message(crate::i18n::Message::Fmt("Downloaded {name}", vec![("name", name.to_string())]));
                SaveOutcome::Downloaded
            }
            Picked::Failed(e) | Picked::Unavailable(e) => self.save_failure(name, e.to_string()),
            Picked::Cancelled => SaveOutcome::Cancelled,
            _ => self.save_failure(name, "the picker did not return a save result".into()),
        };
        if transfer.source.document_snapshot().is_some() {
            self.save_settled(uid, outcome.clone());
            #[cfg(not(target_arch = "wasm32"))]
            match &outcome {
                SaveOutcome::Failed(reason) => super::super::dialogs::save_failure::record(self, uid, reason.clone()),
                SaveOutcome::Saved | SaveOutcome::Downloaded => super::super::dialogs::save_failure::clear(self, uid),
                SaveOutcome::Cancelled | SaveOutcome::Pending => {}
            }
        }
        let mut batch = transfer.batch.borrow_mut();
        batch.remaining -= 1;
        if matches!(outcome, SaveOutcome::Failed(_)) && !matches!(batch.outcome, SaveOutcome::Failed(_)) {
            batch.failure = self.status_message.clone();
        }
        batch.outcome = match (&batch.outcome, &outcome) {
            (SaveOutcome::Failed(_), _) | (SaveOutcome::Cancelled, SaveOutcome::Saved | SaveOutcome::Downloaded) => batch.outcome.clone(),
            (_, SaveOutcome::Failed(_) | SaveOutcome::Cancelled) => outcome,
            (SaveOutcome::Downloaded, _) => SaveOutcome::Downloaded,
            _ => outcome,
        };
        // The status names the failure the outcome does, not the last file's result.
        if let Some(failure) = batch.failure.clone() {
            self.set_status_message(failure);
        }
        if batch.remaining == 0
            && batch.deferred
            && succeeded(&batch.outcome)
            && let Some(instance) = &batch.instance
            && self.backstage.as_ref().is_some_and(|b| b.docs.1 == Some(uid) && Arc::ptr_eq(&b.instance, instance))
        {
            self.close_backstage();
        }
    }

    fn write_saved_files(&self, transfer: &SaveTransfer, path: &Path) -> Result<(), String> {
        if !transfer.write_on_answer {
            return Ok(());
        }
        let intent = if transfer.save_as { WriteIntent::SaveAs } else { WriteIntent::Save };
        let multiple = transfer.files.len() > 1;
        for (index, (name, bytes)) in transfer.files.iter().enumerate() {
            let out = if multiple {
                let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                let ext = path.extension().or_else(|| Path::new(name).extension()).unwrap_or_default().to_string_lossy();
                path.with_file_name(image_file_name(&stem, &ext, index, false))
            } else {
                path.to_path_buf()
            };
            let encoded;
            let bytes = match &transfer.source {
                SaveSource::Document(snapshot) => {
                    let format = presentation_save_format(&out.to_string_lossy()).ok_or_else(|| {
                        let allowed = WRITABLE_EXTENSIONS.iter().copied().filter(|format| is_presentation_save_format(format)).collect::<Vec<_>>();
                        format!(
                            "DeckCraft can't save the file type of {} as a presentation. Choose .{} or use Export to make a copy.",
                            out.display(),
                            allowed.join(", .")
                        )
                    })?;
                    if format == format_for_path(name) {
                        bytes
                    } else {
                        // The picker may choose a different writable extension; the captured snapshot stays fixed.
                        encoded = save_bytes(snapshot, format).map_err(|e| e.to_string())?;
                        &encoded
                    }
                }
                // Only a .txt outline needs CRLF. Keep LF when the desktop picker gives it another name.
                SaveSource::Outline(snapshot) if format_for_path(&out.to_string_lossy()) != "txt" => {
                    encoded = save_bytes(snapshot, "outline").map_err(|e| e.to_string())?;
                    &encoded
                }
                SaveSource::Copy | SaveSource::Outline(_) => bytes,
            };
            let origin = transfer.source.origin(transfer.batch.borrow().uid);
            save_origin::posting(origin, || self.host.files().write(&out, bytes, intent)).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// The name and format for Save, plus the original filename when it needs a separate destination.
/// If the original suffix cannot be written, use the detected family to suggest a copy.
pub(crate) fn save_target(doc: &deckcraft_engine::DocState) -> (String, &'static str, Option<String>) {
    use deckcraft_engine::cmd::file::OpenedFileFormat;

    let Some(current) = doc.path.as_deref().and_then(|p| Path::new(p).file_name()).map(|n| n.to_string_lossy().into_owned()) else {
        return (format!("{}.deckcraft", doc.title()), "deckcraft", None);
    };
    match presentation_save_format(&current) {
        Some(format) => (current, format, None),
        None => {
            let format = match doc.opened_format {
                Some(OpenedFileFormat::DeckCraft) => "deckcraft",
                Some(OpenedFileFormat::OpenXml) => "pptx",
                None if current.to_ascii_lowercase().ends_with(".slidecraft") => "deckcraft",
                None => "pptx",
            };
            (format!("{}.{format}", doc.title()), format, Some(current))
        }
    }
}

fn image_file_name(stem: &str, ext: &str, index: usize, single: bool) -> String {
    if single { format!("{stem}.{ext}") } else { format!("{stem}{}.{ext}", index + 1) }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
trait ReapChild: Send + 'static {
    fn reap(self) -> Result<(), String>;
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
impl ReapChild for std::process::Child {
    fn reap(mut self) -> Result<(), String> {
        let status = self.wait().map_err(|error| error.to_string())?;
        if status.success() { Ok(()) } else { Err(format!("xdg-open exited with {status}")) }
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn spawn_with_reaper<C: ReapChild>(
    spawn: impl FnOnce() -> std::io::Result<C> + Send + 'static,
    completion: impl FnOnce(Result<(), String>) + Send + 'static,
) -> Result<(), String> {
    let (result_sender, result_receiver) = std::sync::mpsc::sync_channel(1);
    let reaper = std::thread::Builder::new()
        .name("deckcraft-print-preview".into())
        .spawn(move || match spawn() {
            Ok(child) => {
                drop(result_sender.send(Ok(())));
                completion(child.reap());
            }
            Err(error) => {
                drop(result_sender.send(Err(error.to_string())));
            }
        })
        .map_err(|error| format!("Couldn't start the PDF viewer launcher: {error}"))?;
    drop(reaper);
    result_receiver.recv().map_err(|_| "The PDF viewer launcher stopped before reporting a result".to_owned())?
}

#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
mod xdg_open_print_preview_reaper_tests {
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::Duration;

    use super::{ReapChild, spawn_with_reaper};

    struct FakeChild {
        wait_started: Sender<()>,
        finish_wait: Receiver<()>,
    }

    impl ReapChild for FakeChild {
        fn reap(self) -> Result<(), String> {
            assert!(self.wait_started.send(()).is_ok());
            assert!(self.finish_wait.recv().is_ok());
            Ok(())
        }
    }

    #[test]
    fn spawn_result_returns_before_child_wait_finishes() -> Result<(), Box<dyn std::error::Error>> {
        let (wait_started_sender, wait_started_receiver) = mpsc::channel();
        let (finish_wait_sender, finish_wait_receiver) = mpsc::channel();
        let (result_sender, result_receiver) = mpsc::channel();
        let (completion_sender, completion_receiver) = mpsc::channel();
        let caller = std::thread::spawn(move || {
            let result = spawn_with_reaper(
                || Ok(FakeChild { wait_started: wait_started_sender, finish_wait: finish_wait_receiver }),
                move |result| drop(completion_sender.send(result)),
            );
            assert!(result_sender.send(result).is_ok());
        });

        wait_started_receiver.recv_timeout(Duration::from_secs(2))?;
        assert!(result_receiver.recv_timeout(Duration::from_secs(2))?.is_ok());
        finish_wait_sender.send(())?;
        assert_eq!(completion_receiver.recv_timeout(Duration::from_secs(2))?, Ok(()));
        assert!(caller.join().is_ok());
        Ok(())
    }

    #[test]
    fn launch_failure_returns_without_a_child_to_reap() -> Result<(), Box<dyn std::error::Error>> {
        let (spawn_called_sender, spawn_called_receiver) = mpsc::channel();
        let result = spawn_with_reaper::<FakeChild>(
            move || {
                assert!(spawn_called_sender.send(()).is_ok());
                Err(std::io::Error::other("injected launch failure"))
            },
            |_| {},
        );

        spawn_called_receiver.recv_timeout(Duration::from_secs(2))?;
        assert_eq!(result, Err("injected launch failure".into()));
        Ok(())
    }

    struct FailedChild;

    impl ReapChild for FailedChild {
        fn reap(self) -> Result<(), String> {
            Err("xdg-open exited with exit status: 7".into())
        }
    }

    #[test]
    fn nonzero_launcher_exit_is_reported_after_the_async_launch_returns() -> Result<(), Box<dyn std::error::Error>> {
        let (completion_sender, completion_receiver) = mpsc::channel();
        assert!(spawn_with_reaper(|| Ok(FailedChild), move |result| drop(completion_sender.send(result))).is_ok());
        assert_eq!(completion_receiver.recv_timeout(Duration::from_secs(2))?, Err("xdg-open exited with exit status: 7".into()));
        Ok(())
    }

    #[test]
    fn an_older_preview_completion_cannot_replace_a_newer_error() {
        let newest_error = Err("newest launcher failed".to_owned());
        let completions = [(2, newest_error.clone()), (1, Ok(()))];
        let current: Vec<_> =
            completions.into_iter().filter(|(sequence, _)| super::should_apply_print_preview_completion(*sequence, 2, Some((2, 7)), 7)).collect();

        assert_eq!(current, [(2, newest_error)]);
    }

    #[test]
    fn a_launcher_result_does_not_replace_a_newer_unrelated_status() {
        assert!(!super::should_apply_print_preview_completion(2, 2, None, 4));
        assert!(super::should_apply_print_preview_completion(2, 2, Some((2, 4)), 4));
        assert!(!super::should_apply_print_preview_completion(2, 2, Some((2, 3)), 4));
        assert!(!super::should_apply_print_preview_completion(2, 2, Some((1, 4)), 4));
    }
}
