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
    /// Only picker answers need completion; Save in place retains its existing native name.
    complete_extension: bool,
    save_as: bool,
    batch: Rc<RefCell<SaveBatch>>,
}

#[derive(Clone)]
enum SaveSource {
    Document(Arc<Presentation>),
    Copy,
}

impl SaveSource {
    fn document_snapshot(&self) -> Option<&Arc<Presentation>> {
        match self {
            Self::Document(snapshot) => Some(snapshot),
            Self::Copy => None,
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

/// Complete a native picker answer according to this transfer's writer, not any arbitrary dot.
/// Save As also accepts another writable presentation suffix and re-encodes the snapshot.
fn with_save_extension(mut path: PathBuf, ext: &str, document: bool) -> PathBuf {
    let suffix = path.extension().and_then(|suffix| suffix.to_str());
    let supported = suffix.filter(|suffix| {
        suffix.eq_ignore_ascii_case(ext)
            || (matches!(ext, "jpg" | "jpeg") && (suffix.eq_ignore_ascii_case("jpg") || suffix.eq_ignore_ascii_case("jpeg")))
            || (document && is_presentation_save_format(&suffix.to_ascii_lowercase()))
    });
    if let Some(suffix) = supported {
        let normalized = suffix.to_ascii_lowercase();
        if suffix != normalized {
            path.set_extension(normalized);
        }
    } else if suffix == Some("") {
        path.set_extension(ext);
    } else {
        let mut name = path.into_os_string();
        name.push(".");
        name.push(ext);
        path = PathBuf::from(name);
    }
    path
}

/// Keep adjustment provenance until commit: a picker did not approve replacing the completed name.
fn save_path(picked: PathBuf, ext: &str, document: bool) -> (PathBuf, bool) {
    let path = with_save_extension(picked.clone(), ext, document);
    let adjusted = path != picked;
    (path, adjusted)
}

fn refuse_existing_output(path: &Path) -> Result<(), String> {
    // Include dangling symlinks: they are existing directory entries too.
    match std::fs::symlink_metadata(path) {
        Ok(_) => Err(format!(
            "{} already exists. Type the full name, with its extension, to replace it.",
            path.file_name().unwrap_or(path.as_os_str()).to_string_lossy()
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// One naming function for preflight and commit; preserve non-UTF-8 stems and directories.
fn saved_output_path(path: &Path, name: &str, index: usize, multiple: bool) -> PathBuf {
    if !multiple {
        return path.to_path_buf();
    }
    let mut numbered = path.file_stem().unwrap_or_default().to_os_string();
    numbered.push((index + 1).to_string());
    numbered.push(".");
    numbered.push(path.extension().or_else(|| Path::new(name).extension()).unwrap_or_default());
    path.with_file_name(numbered)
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
        self.submit_save(uid, SaveSource::Copy, files, &suggested, false, instance)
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
    fn print_preview(&mut self, mut params: Value) -> bool {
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
            Ok(_) => {
                self.open_url(&format!("file:///{}", path.replace('\\', "/").trim_start_matches('/')));
                self.set_status("Opened the presentation as a PDF to print");
                true
            }
            Err(_) => {
                self.print_previews.discard(&preview_path);
                false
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
        self.status = None; // an older error (a missing file just before this one) must not linger
        self.recent_checked.remove(path);
        self.ui.recent.retain(|p| p != path);
        self.ui.recent.insert(0, path.to_string());
        self.ui.recent.truncate(RECENT_MAX);
        self.ui.view = ViewMode::Normal;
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
                complete_extension: false,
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
                        complete_extension: false,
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
                operation: FileOperation::Save(SaveTransfer {
                    source,
                    files,
                    write_on_answer: true,
                    complete_extension: true,
                    save_as,
                    batch: batch.clone(),
                }),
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
                let destination = if transfer.complete_extension {
                    let ext = Path::new(name).extension().and_then(|ext| ext.to_str()).unwrap_or("deckcraft");
                    Ok(save_path(path, ext, transfer.source.document_snapshot().is_some()))
                } else {
                    Ok((path, false))
                };
                let result = destination.and_then(|(path, create_new)| {
                    if create_new {
                        for (index, (name, _)) in transfer.files.iter().enumerate() {
                            refuse_existing_output(&saved_output_path(&path, name, index, transfer.files.len() > 1))?;
                        }
                    }
                    self.write_saved_files(&transfer, &path, create_new)?;
                    if records && let Some(snapshot) = transfer.source.document_snapshot() {
                        // The session's legacy String path cannot represent every native path.
                        // Never record a lossy name and redirect a subsequent Save to another file.
                        if let Some(path) = path.to_str() {
                            if self.host.files().saves_to_page() && presentation_save_format(path) == Some("deckcraft") {
                                // The page took the bytes, but only its confirmation marks this snapshot saved.
                                self.session.set_saved_path(uid, path.to_owned());
                            } else {
                                mark_saved_snapshot(&mut self.session, uid, snapshot.clone(), Some(path.to_owned())).map_err(|e| e.to_string())?;
                            }
                            self.ui.recent.retain(|p| p != path);
                            self.ui.recent.insert(0, path.to_owned());
                            self.ui.recent.truncate(RECENT_MAX);
                        }
                        else {
                            return Err(format!(
                                "A copy was saved at {}, but this presentation cannot remember a non-UTF-8 path. Choose a UTF-8 name to update its saved location.",
                                path.display()
                            ));
                        }
                    }
                    Ok(path)
                });
                match result {
                    Ok(path) => {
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

    fn write_saved_files(&self, transfer: &SaveTransfer, path: &Path, create_new: bool) -> Result<(), String> {
        if !transfer.write_on_answer {
            return Ok(());
        }
        let intent = if transfer.save_as { WriteIntent::SaveAs } else { WriteIntent::Save };
        let multiple = transfer.files.len() > 1;
        for (index, (name, bytes)) in transfer.files.iter().enumerate() {
            let out = saved_output_path(path, name, index, multiple);
            let encoded;
            let bytes = match &transfer.source {
                SaveSource::Document(snapshot) => {
                    let format = presentation_save_format(&out).ok_or_else(|| {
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
                SaveSource::Copy => bytes,
            };
            if create_new {
                // Native paths and automation confinement stay lossless; the writer falls back
                // to exclusive creation on volumes that cannot hard-link the staged bytes.
                deckcraft_engine::io::write_file_new(&out, bytes)
                    .map_err(|error| format!("{error} ({} of {} outputs saved)", index, transfer.files.len()))?;
            } else {
                let origin = transfer.source.origin(transfer.batch.borrow().uid);
                save_origin::posting(origin, || self.host.files().write(&out, bytes, intent)).map_err(|e| e.to_string())?;
            }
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
#[cfg(test)]
mod save_extension_tests {
    use super::*;

    #[test]
    fn suffix_completion_matches_the_selected_writer() {
        let p = |s: &str| with_save_extension(s.into(), "pptx", true);
        assert_eq!(p("/tmp/Quarterly"), Path::new("/tmp/Quarterly.pptx"));
        assert_eq!(p("/tmp/Quarterly.PPTX"), Path::new("/tmp/Quarterly.pptx"));
        assert_eq!(p("/tmp/Quarterly.DECKCRAFT"), Path::new("/tmp/Quarterly.deckcraft"));
        assert_eq!(p("/tmp/Plan v2.1"), Path::new("/tmp/Plan v2.1.pptx"));
        assert_eq!(p("/tmp/Quarterly."), Path::new("/tmp/Quarterly.pptx"));
        assert_eq!(p("/tmp/Quarterly.txt"), Path::new("/tmp/Quarterly.txt.pptx"));
        assert_eq!(p("/tmp/Quarterly.md"), Path::new("/tmp/Quarterly.md.pptx"));
        assert_eq!(with_save_extension("/tmp/Slide.JPEG".into(), "jpg", false), Path::new("/tmp/Slide.jpeg"));
        assert_eq!(with_save_extension("/tmp/Report.pptx".into(), "pdf", false), Path::new("/tmp/Report.pptx.pdf"));
    }

    /// Adding the extension must not land on a file the dialog never asked about: that save is
    /// refused. A path typed in full (the dialog prompted for it) or one that is free goes through.
    #[test]
    fn an_added_extension_never_overwrites_an_existing_file_unasked() {
        use super::save_path;
        let mut cleanup = craft::platform::temp::TempFiles::default();
        let owned = cleanup.create("save-path-test", "owned.pdf").unwrap();
        let dir = owned.parent().unwrap();
        let full = dir.join("Quarterly.pptx");
        std::fs::write(&full, b"old").unwrap();
        let bare = dir.join("Quarterly");
        let (completed, adjusted) = save_path(bare, "pptx", true);
        assert!(adjusted);
        let e = refuse_existing_output(&completed).unwrap_err();
        assert!(e.starts_with("Quarterly.pptx already exists"), "{e}");
        assert_eq!(std::fs::read(&full).unwrap(), b"old", "untouched");
        assert_eq!(save_path(full.clone(), "pptx", true), (full.clone(), false), "typed in full: the dialog confirmed it");
        assert_eq!(save_path(dir.join("Fresh"), "pptx", true), (dir.join("Fresh.pptx"), true));
    }

    #[test]
    fn two_adjusted_selections_cannot_replace_each_others_save() {
        let mut cleanup = craft::platform::temp::TempFiles::default();
        let owned = cleanup.create("save-race-test", "owned.pdf").unwrap();
        let bare = owned.parent().unwrap().join("Quarterly");
        let (first, first_new) = super::save_path(bare.clone(), "pptx", true);
        let (second, second_new) = super::save_path(bare, "pptx", true);
        assert!(first_new && second_new);
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("file.saveAs", &serde_json::json!({"path": first, "createNew": first_new})).unwrap();
        let bytes = std::fs::read(&first).unwrap();
        session.execute("file.properties", &serde_json::json!({"title": "Changed"})).unwrap();
        assert!(session.execute("file.saveAs", &serde_json::json!({"path": second, "createNew": second_new})).is_err());
        assert_eq!(std::fs::read(&first).unwrap(), bytes);
        assert!(session.active().unwrap().is_dirty(), "the refused second save remains unsaved");
    }

    /// Delayed native tickets retain the captured document and the adjusted-path write policy.
    #[test]
    fn deferred_save_and_export_keep_extension_safety_and_the_captured_snapshot() {
        use super::*;
        use craft::host::ScriptedFiles;

        let mut cleanup = craft::platform::temp::TempFiles::default();
        let owned = cleanup.create("deferred-save-extension-test", "owned.txt").unwrap();
        let dir = owned.parent().unwrap();
        let bare = dir.join("Quarterly");
        let full = bare.with_extension("pptx");
        let files = Arc::new(ScriptedFiles::held());
        let installed = files.clone();
        let mut h = crate::test_harness::harness_with(
            deckcraft_engine::Session::with_new(),
            crate::Services::default(),
            egui_kittest::Harness::builder(),
            move |platform| platform.host = platform.host.clone().with_files(installed),
        );
        let app = h.state_mut();
        app.run("slide.new", json!({})).unwrap();
        let uid = app.session.active().unwrap().uid;
        let snapshot = app.session.active().unwrap().doc.clone();
        app.save_as_dialog("pptx");
        let ticket = app.pending_files.last().unwrap().ticket;
        app.run("slide.new", json!({})).unwrap();
        let edited = app.session.active().unwrap().doc.clone();
        app.run("file.new", json!({})).unwrap();
        let viewing = app.session.active().unwrap().uid;
        files.answer_to(ticket, Picked::Saved { path: bare.clone(), file_type: None });
        app.take_file_answers();
        app.take_file_answers();
        assert!(!bare.exists());
        assert_eq!(app.session.active().unwrap().uid, viewing);
        let original = app.session.documents().iter().find(|doc| doc.uid == uid).unwrap();
        assert_eq!(original.path.as_deref(), full.to_str());
        assert!(original.is_dirty());
        assert!(Arc::ptr_eq(&original.doc, &edited));
        assert!(Arc::ptr_eq(&original.saved_doc, &snapshot));
        let bytes = std::fs::read(&full).unwrap();
        let loaded = deckcraft_engine::cmd::file::loaded_file(full.to_str().unwrap(), &bytes).unwrap();
        assert_eq!(loaded.doc.slides.len(), snapshot.slides.len());

        let index = app.session.documents().iter().position(|doc| doc.uid == uid).unwrap();
        app.session.set_active(index);
        let collision_bare = dir.join("Existing");
        let collision_full = collision_bare.with_extension("pptx");
        std::fs::write(&collision_full, b"existing presentation").unwrap();
        app.save_as_dialog("pptx");
        let ticket = app.pending_files.last().unwrap().ticket;
        files.answer_to(ticket, Picked::Saved { path: collision_bare, file_type: None });
        app.take_file_answers();
        assert_eq!(std::fs::read(&full).unwrap(), bytes);
        assert_eq!(std::fs::read(&collision_full).unwrap(), b"existing presentation");
        assert_eq!(app.session.active().unwrap().path.as_deref(), full.to_str(), "a refusal never adopts the other path");
        assert!(Arc::ptr_eq(&app.session.active().unwrap().saved_doc, &snapshot));
        assert!(app.status.as_ref().is_some_and(|(message, _)| message.contains("already exists")));
        assert!(app.session.active().unwrap().is_dirty());

        // A fully typed retry uses the installed host's replacement contract.
        app.save_as_dialog("pptx");
        let ticket = app.pending_files.last().unwrap().ticket;
        files.answer_to(ticket, Picked::Saved { path: collision_full.clone(), file_type: None });
        app.take_file_answers();
        assert!(files.file(&collision_full).is_some());
        assert_eq!(app.session.active().unwrap().path.as_deref(), collision_full.to_str());
        assert!(!app.session.active().unwrap().is_dirty());

        app.run("slide.new", json!({})).unwrap();
        assert!(!app.export_as("pdf", json!({})), "the held export is pending");
        let ticket = app.pending_files.last().unwrap().ticket;
        let pdf = bare.with_extension("pdf");
        std::fs::write(&pdf, b"another export completed while the picker was open").unwrap();
        files.answer_to(ticket, Picked::Saved { path: bare, file_type: None });
        app.take_file_answers();
        assert_eq!(std::fs::read(&pdf).unwrap(), b"another export completed while the picker was open");
        assert_eq!(app.session.active().unwrap().path.as_deref(), collision_full.to_str());
        assert!(app.session.active().unwrap().is_dirty());
    }

    #[test]
    fn adjusted_native_exports_refuse_a_late_collision_for_each_output() {
        use super::*;
        let mut cleanup = craft::platform::temp::TempFiles::default();
        let owned = cleanup.create("save-export-race-test", "owned.pdf").unwrap();
        let dir = owned.parent().unwrap();
        let bare = dir.join("Quarterly");
        let (path, adjusted) = save_path(bare, "png", false);
        assert!(adjusted);
        let mut h = crate::test_harness::harness(deckcraft_engine::Session::with_new(), crate::Services::default());
        let app = h.state_mut();
        let transfer = SaveTransfer {
            source: SaveSource::Copy,
            files: vec![("Slide1.png".into(), b"first image".to_vec()), ("Slide2.png".into(), b"second image".to_vec())],
            write_on_answer: true,
            complete_extension: true,
            save_as: false,
            batch: Rc::new(RefCell::new(SaveBatch {
                uid: app.session.active().unwrap().uid,
                remaining: 1,
                outcome: SaveOutcome::Saved,
                failure: None,
                instance: None,
                deferred: false,
            })),
        };
        let second = dir.join("Quarterly2.png");
        std::fs::write(&second, b"concurrent export").unwrap();
        assert!(app.write_saved_files(&transfer, Path::new(&path), adjusted).is_err());
        assert_eq!(std::fs::read(&second).unwrap(), b"concurrent export");
        assert_eq!(std::fs::read(dir.join("Quarterly1.png")).unwrap(), b"first image");
    }

    /// Exercise ticket completion and real encoders rather than just the suffix helper.
    #[test]
    fn native_answers_match_the_writer_and_reencode_alternate_presentations() {
        use craft::host::ScriptedFiles;
        let mut cleanup = craft::platform::temp::TempFiles::default();
        let owned = cleanup.create("save-consumer", "owned.txt").unwrap();
        let dir = owned.parent().unwrap();
        let files = Arc::new(ScriptedFiles::answering([
            Picked::Saved { path: dir.join("Plan v2.1"), file_type: None },
            Picked::Saved { path: dir.join("Report.pptx"), file_type: None },
            Picked::Saved { path: dir.join("Template.POTX"), file_type: None },
            Picked::Saved { path: dir.join("Photo.JPEG"), file_type: None },
        ]));
        let installed = files.clone();
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("design.slideSize", &json!({"w": 72, "h": 36, "scale": "none"})).unwrap();
        let mut h = crate::test_harness::harness_with(session, crate::Services::default(), egui_kittest::Harness::builder(), move |platform| {
            platform.host = platform.host.clone().with_files(installed)
        });
        let app = h.state_mut();
        app.save_as_dialog("pptx");
        let bytes = std::fs::read(dir.join("Plan v2.1.pptx")).unwrap();
        assert!(deckcraft_engine::cmd::file::loaded_file("Plan.pptx", &bytes).is_ok());
        assert!(app.export_as("pdf", json!({})));
        assert!(std::fs::read(dir.join("Report.pptx.pdf")).unwrap().starts_with(b"%PDF"));
        app.save_as_dialog("pptx");
        let bytes = std::fs::read(dir.join("Template.potx")).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut types = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("[Content_Types].xml").unwrap(), &mut types).unwrap();
        assert!(types.contains("presentationml.template.main+xml"));
        assert!(app.export_as("jpg", json!({"scale": 1})));
        assert!(deckcraft_render::decode_image(&std::fs::read(dir.join("Photo.jpeg")).unwrap()).is_some());
    }

    #[test]
    fn numbered_native_export_preflights_only_the_paths_it_writes() {
        use craft::host::ScriptedFiles;
        let mut cleanup = craft::platform::temp::TempFiles::default();
        let owned = cleanup.create("save-numbered-consumer", "owned.txt").unwrap();
        let dir = owned.parent().unwrap();
        std::fs::write(dir.join("Quarterly.png"), b"unused base").unwrap();
        std::fs::write(dir.join("Quarterly2.png"), b"existing second slide").unwrap();
        let files = Arc::new(ScriptedFiles::answering((0..2).map(|_| Picked::Saved { path: dir.join("Quarterly"), file_type: None })));
        let installed = files.clone();
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("design.slideSize", &json!({"w": 72, "h": 36, "scale": "none"})).unwrap();
        session.execute("slide.new", &json!({})).unwrap();
        let mut h = crate::test_harness::harness_with(session, crate::Services::default(), egui_kittest::Harness::builder(), move |platform| {
            platform.host = platform.host.clone().with_files(installed)
        });
        let app = h.state_mut();
        assert!(!app.export_as("pngAll", json!({"scale": 1})));
        assert!(app.status.as_ref().unwrap().0.contains("Quarterly2.png already exists"));
        assert!(!dir.join("Quarterly1.png").exists(), "known collisions produce no partial export");
        assert_eq!(std::fs::read(dir.join("Quarterly2.png")).unwrap(), b"existing second slide");
        std::fs::remove_file(dir.join("Quarterly2.png")).unwrap();
        assert!(app.export_as("pngAll", json!({"scale": 1})), "unused base must not block export");
        for index in 1..=2 {
            assert!(deckcraft_render::decode_image(&std::fs::read(dir.join(format!("Quarterly{index}.png"))).unwrap()).is_some());
        }
        assert_eq!(std::fs::read(dir.join("Quarterly.png")).unwrap(), b"unused base");
    }

    #[cfg(unix)]
    #[test]
    fn native_exports_keep_non_utf8_directories_stems_and_numbered_outputs() {
        use craft::host::ScriptedFiles;
        use std::os::unix::ffi::OsStringExt;
        let mut cleanup = craft::platform::temp::TempFiles::default();
        let owned = cleanup.create("save-nonutf8-consumer", "owned.txt").unwrap();
        let dir = owned.parent().unwrap().join(std::ffi::OsString::from_vec(b"folder-\xff".to_vec()));
        std::fs::create_dir(&dir).unwrap();
        let bare = dir.join(std::ffi::OsString::from_vec(b"Report-\xfe.2".to_vec()));
        let files = Arc::new(ScriptedFiles::answering([
            Picked::Saved { path: bare.clone(), file_type: None },
            Picked::Saved { path: bare.clone(), file_type: None },
            Picked::Saved { path: bare.with_extension("pdf"), file_type: None },
            Picked::Saved { path: bare.clone(), file_type: None },
        ]));
        let installed = files.clone();
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("design.slideSize", &json!({"w": 72, "h": 36, "scale": "none"})).unwrap();
        let mut h = crate::test_harness::harness_with(session, crate::Services::default(), egui_kittest::Harness::builder(), move |platform| {
            platform.host = platform.host.clone().with_files(installed)
        });
        let app = h.state_mut();
        assert!(app.export_as("pdf", json!({})));
        let (pdf, _) = save_path(bare.clone(), "pdf", false);
        assert!(std::fs::read(pdf).unwrap().starts_with(b"%PDF"));
        app.run("slide.new", json!({})).unwrap();
        assert!(app.export_as("pngAll", json!({"scale": 1})));
        let (png, _) = save_path(bare.clone(), "png", false);
        for index in 0..2 {
            assert!(std::fs::read(saved_output_path(&png, "Slide.png", index, true)).unwrap().starts_with(b"\x89PNG"));
        }
        assert!(app.export_as("pdf", json!({})));
        assert!(files.file(&bare.with_extension("pdf")).unwrap().starts_with(b"%PDF"), "fully typed paths reach the host without lossy conversion");
        app.save_as_dialog("pptx");
        let (pptx, _) = save_path(bare.clone(), "pptx", true);
        assert!(std::fs::read(pptx).unwrap().starts_with(b"PK"));
        assert!(app.session.active().unwrap().path.is_none());
        assert!(app.session.active().unwrap().is_dirty());
        assert!(app.status.as_ref().unwrap().0.contains("A copy was saved"));
        assert!(!PathBuf::from(bare.to_string_lossy().into_owned()).exists());
    }

    #[test]
    fn save_in_place_retains_an_existing_uppercase_native_name() {
        use craft::host::ScriptedFiles;
        let original = save_bytes(&deckcraft_engine::Session::with_new().active().unwrap().doc, "pptx").unwrap();
        let files = Arc::new(ScriptedFiles::new().with_file("Existing.PPTX", original.clone()));
        let installed = files.clone();
        let mut h = crate::test_harness::harness_with(
            deckcraft_engine::Session::new(),
            crate::Services::default(),
            egui_kittest::Harness::builder(),
            move |platform| platform.host = platform.host.clone().with_files(installed),
        );
        let app = h.state_mut();
        app.open_path("Existing.PPTX").unwrap();
        app.run("slide.new", json!({})).unwrap();
        app.save();
        let bytes = files.file(Path::new("Existing.PPTX")).unwrap();
        assert_ne!(bytes, original);
        assert!(deckcraft_engine::cmd::file::loaded_file("Existing.PPTX", &bytes).is_ok());
        assert!(files.file(Path::new("Existing.pptx")).is_none());
        assert_eq!(app.session.active().unwrap().path.as_deref(), Some("Existing.PPTX"));
        assert!(!app.session.active().unwrap().is_dirty());
        assert!(files.requests().is_empty(), "Save in place does not invoke picker completion");
    }
}
