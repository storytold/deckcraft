//! File menu: new, open, save, export, close, properties.

use std::collections::HashMap;
use std::sync::Arc;

use deckcraft_media::MediaInfo;
use deckcraft_model::{MediaId, MediaItem, Presentation, Shape, ShapeKind, defaults};
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, base64_decode, base64_encode, bool_or, cmd, f64_or, has_doc, ok, opt_usize_param, str_param, usize_param};
use crate::{DocState, EngineError, Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            noundo "file.new",
            "New Presentation",
            ["File"],
            Some("Cmd+N"),
            "{theme?: name, template?: starter name, size?: [w,h] pt, blank?: bool}",
            always,
            new
        ),
        cmd!(query "file.templates", "Starter Templates", [], None, "{} → [{name, summary, theme, slides}]", always, templates),
        cmd!(query "file.list", "List Documents", [], None, "{} → {documents: [{index, title, path?, dirty, active}]} (path is null when the document has no file)", always, list_documents),
        cmd!(noundo "file.open", "Open…", ["File"], Some("Cmd+O"), "{path}", always, open),
        cmd!(
            noundo "file.adopt",
            "Open",
            [],
            None,
            "{path, token?} (a presentation the host read in the background and staged with Session::stage_loaded; without one, reads path like file.open)",
            always,
            adopt
        ),
        cmd!(noundo "file.openBytes", "Open Data", [], None, "{name, data: base64}", always, open_bytes),
        cmd!(noundo "file.save", "Save", ["File"], Some("Cmd+S"), "{path?, format?: deckcraft|pptx|potx|ppsx}", has_doc, save),
        cmd!(noundo "file.saveAs", "Save As…", ["File"], Some("Cmd+Shift+S"), "{path, format?: deckcraft|pptx|potx|ppsx}", has_doc, save_as),
        cmd!(noundo "file.saveTemplate", "Save as Template…", ["File"], None, "{path}", has_doc, save_as),
        cmd!(query "file.saveBytes", "Save to Data", [], None, "{format?: deckcraft|pptx|potx|ppsx|odp|otp|fodp|outline|txt|rtf|pdf|gif} → {data: base64, lost?: [what the file couldn't keep]}", has_doc, save_bytes_cmd),
        cmd!(noundo "file.export", "Export…", ["File"], None, "{path, format?: png|jpeg|pptx|odp|deckcraft|outline|txt|rtf|pdf|gif (else by path), slide?: index, all?: bool, scale?: px per pt, layout?: slides|notes|handouts (pdf), perPage?: 1|2|3|4|6|9, paper?: letter|a4|legal|a3 (pdf), orientation?: portrait|landscape (pdf), dpi?, slides?: [index]|range (\"1-3,5\"), includeHidden?, textLayer?, frame?, transparentBackground?: bool (png: leave the slide background out), width?: px 16-3840|small|medium|large|extraLarge (gif), secondsPerSlide?: 0.1-600 (gif; 5), loop?: bool (gif; true: forever)} → {path, bytes} or {files} (png, jpeg; files carry the format's extension when path has none); gif adds frames, width, height, secondsPerSlide; lost?: [what the file couldn't keep]", has_doc, export),
        cmd!(
            query "file.info",
            "Info",
            ["File"],
            None,
            "{} → {title, path, format, dirty, slides, hiddenSlides, sections, bytes?, properties}",
            has_doc,
            info
        ),
        cmd!(query "file.render", "Render Slide", [], None, "{slide?: index, scale?, edit?: bool, transparentBackground?: bool} → {png: base64, width, height}", has_doc, render),
        cmd!(
            query "slide.colorAt",
            "Color At",
            [],
            None,
            "{slide?: index, x, y (slide units), scale?: px per unit (2)} → {color: \"RRGGBB\", alpha: 0..255, x, y}: the colour drawn at a point of the slide (the Eyedropper)",
            has_doc,
            color_at
        ),
        cmd!(noundo "file.close", "Close", ["File"], Some("Cmd+W"), "{}", has_doc, close),
        cmd!(
            "file.properties",
            "Properties",
            ["File"],
            None,
            "{title?, subject?, author?, keywords?, comments?, category?, company?} → properties",
            has_doc,
            properties
        ),
        cmd!(noundo "file.recovery.save", "Save AutoRecover Information", [], None, "{} → {written}", has_doc, recovery_save),
        cmd!(query "file.recovery.list", "Recovered Presentations", [], None, "{} → [{uid, path, title, saved}]", always, recovery_list),
        cmd!(noundo "file.recovery.open", "Open Recovered Presentations", [], None, "{} → {opened: [document index]}", always, recovery_open),
        cmd!(noundo "file.recovery.discard", "Discard Recovered Presentations", [], None, "{uid?: one entry (else all)}", always, recovery_discard),
        cmd!(noundo "file.revert", "Revert", [], None, "{}", has_doc, revert),
        cmd!(noundo "window.next", "Next Window", ["Window"], Some("Cmd+`"), "{index?}", has_doc, next_window),
    ]
}

fn theme_named(name: &str) -> Option<deckcraft_model::Theme> {
    deckcraft_model::theme::builtin_themes().into_iter().find(|t| t.name.eq_ignore_ascii_case(name))
}

fn slide_size(p: &Value) -> deckcraft_geom::Size {
    p.get("size")
        .and_then(Value::as_array)
        .and_then(|a| Some(deckcraft_geom::Size::new(a.first()?.as_f64()?, a.get(1)?.as_f64()?)))
        .filter(|s| s.width >= 1.0 && s.height >= 1.0 && s.width < 5000.0 && s.height < 5000.0)
        .unwrap_or(defaults::WIDE)
}

fn templates(_s: &mut Session, _p: &Value) -> Result<Value> {
    Ok(json!({
        "templates": crate::templates::starters().iter().map(|t| json!({
            "name": t.name,
            "summary": t.summary,
            "theme": t.theme,
            "slides": t.slides.len(),
        })).collect::<Vec<_>>(),
    }))
}

fn new(s: &mut Session, p: &Value) -> Result<Value> {
    let template = str_param(p, "template").filter(|t| !t.is_empty());
    let theme_name = str_param(p, "theme").filter(|t| !t.is_empty());
    if template.is_some() && theme_name.is_some() {
        return Err(bad("file.new", "pass `theme` or `template`, not both"));
    }
    if template.is_some() && bool_or(p, "blank", false) {
        return Err(bad("file.new", "a template is not a blank presentation"));
    }
    let size = slide_size(p);
    let (doc, template_name) = if let Some(name) = template {
        let doc = crate::templates::build(name, size)?;
        let chosen = crate::templates::find(name).map(|t| t.name);
        (doc, chosen)
    } else {
        let theme = theme_name.and_then(theme_named).unwrap_or_default();
        (defaults::blank_presentation(size, theme, !bool_or(p, "blank", false)), None)
    };
    let slides = doc.slides.len();
    let title = s.next_untitled();
    let i = s.add_document(DocState::new(doc, None, title));
    let mut out = json!({"document": i, "slides": slides});
    if let Some(name) = template_name {
        out["template"] = json!(name);
    }
    Ok(out)
}

/// Recognise and read presentation bytes (native, PPTX).
pub fn open_presentation(name: &str, bytes: &[u8]) -> Result<Presentation> {
    open_checked(name, bytes).map(|(p, _)| p)
}

/// What a file lost on opening.
#[derive(Debug, Default, Clone)]
pub struct Damage {
    /// Pictures and media a `.deckcraft` file had lost or damaged.
    pub media: Vec<String>,
    /// Slides a `.pptx` lists but that couldn't be read, so they are not in the presentation.
    pub slides: Vec<String>,
    /// Content a `.pptx` had that was cut to fit a limit; the file still opened.
    pub warnings: Vec<String>,
}

impl Damage {
    pub fn is_empty(&self) -> bool {
        self.media.is_empty() && self.slides.is_empty() && self.warnings.is_empty()
    }
}

/// [`open_presentation`], plus what the file had lost or damaged.
pub fn open_checked(name: &str, bytes: &[u8]) -> Result<(Presentation, Damage)> {
    if deckcraft_format::sniff(bytes) {
        let (p, media) = deckcraft_format::load_checked(bytes).map_err(|e| EngineError::Other(e.to_string()))?;
        return Ok((p, Damage { media, ..Default::default() }));
    }
    open_other(name, bytes).map(|(p, slides, warnings)| (p, Damage { slides, warnings, ..Default::default() }))
}

fn open_other(name: &str, bytes: &[u8]) -> Result<(Presentation, Vec<String>, Vec<String>)> {
    if deckcraft_pptx::sniff(bytes) {
        let (mut p, lost_slides, warnings) = deckcraft_pptx::import_report(bytes).map_err(|e| EngineError::Other(e.to_string()))?;
        deckcraft_format::repair(&mut p);
        probe_clips(&mut p);
        return Ok((p, lost_slides, warnings));
    }
    if deckcraft_pptx::is_encrypted(bytes) {
        return Err(EngineError::Other(format!("{name} is password-protected. DeckCraft can't open password-protected presentations yet.")));
    }
    if deckcraft_ppt::sniff(bytes) {
        let (mut p, lost) = deckcraft_ppt::import_checked(bytes).map_err(|e| match e {
            deckcraft_ppt::PptError::Encrypted => {
                EngineError::Other(format!("{name} is password-protected. DeckCraft can't open password-protected presentations yet."))
            }
            other => EngineError::Other(format!("{name}: {other}")),
        })?;
        deckcraft_format::repair(&mut p);
        return Ok((p, lost, vec![]));
    }
    if deckcraft_pptx::sniff_odp(bytes) {
        let (mut p, warnings) = deckcraft_pptx::import_odp_report(bytes).map_err(|e| EngineError::Other(e.to_string()))?;
        deckcraft_format::repair(&mut p);
        probe_clips(&mut p);
        return Ok((p, vec![], warnings));
    }
    let lower = name.to_ascii_lowercase();
    let rtf = deckcraft_format::rtf::sniff_rtf(bytes);
    if rtf || lower.ends_with(".txt") || lower.ends_with(".md") {
        let text = if rtf { String::from_utf8_lossy(bytes).into_owned() } else { decode_outline_bytes(bytes) };
        let mut p = defaults::blank_presentation(defaults::WIDE, Default::default(), false);
        if rtf {
            deckcraft_format::rtf::rtf_to_slides(&mut p, &text);
        } else if lower.ends_with(".md") {
            deckcraft_format::markdown_to_slides(&mut p, &text);
        } else {
            deckcraft_format::outline_to_slides(&mut p, &text);
        }
        if p.slides.is_empty() {
            p = defaults::new_presentation(None);
        }
        return Ok((p, vec![], vec![]));
    }
    Err(EngineError::Other(format!("{name}: not a presentation DeckCraft can read")))
}

/// Fill in each audio and video clip's length and picture size from its bytes: a `.pptx` doesn't
/// store them. Headers only, so opening never decodes a whole audio file.
fn probe_clips(p: &mut Presentation) {
    fn rec(shapes: &mut [Shape], media: &[MediaItem], probed: &mut HashMap<MediaId, Option<MediaInfo>>, depth: usize) {
        if depth > 64 {
            return;
        }
        for s in shapes {
            if let ShapeKind::Media(m) = &mut s.kind
                && (m.duration_ms == 0 || m.width == 0 && m.height == 0)
                && let Some(info) = probed
                    .entry(m.media)
                    .or_insert_with(|| media.iter().find(|i| i.id == m.media).and_then(|i| deckcraft_media::probe_headers(&i.data).ok()))
            {
                if m.duration_ms == 0 {
                    m.duration_ms = info.duration_ms.min(u32::MAX as u64) as u32;
                }
                if m.width == 0
                    && m.height == 0
                    && let Some(v) = &info.video
                {
                    (m.width, m.height) = (v.width, v.height);
                }
            }
            if let Some(children) = s.children_mut() {
                rec(children, media, probed, depth + 1);
            }
        }
    }
    let mut probed = HashMap::new();
    // Just read, so no slide is shared yet and `make_mut` doesn't copy.
    for slide in &mut p.slides {
        rec(&mut Arc::make_mut(slide).shapes, &p.media, &mut probed, 0);
    }
}

/// Decode outline text bytes by BOM: `EF BB BF` strips the UTF-8 BOM, `FF FE` decodes UTF-16LE,
/// `FE FF` decodes UTF-16BE, and anything else keeps lossy UTF-8 decoding.
fn decode_outline_bytes(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(rest).into_owned()
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        decode_utf16(rest, u16::from_le_bytes)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        decode_utf16(rest, u16::from_be_bytes)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn decode_utf16(bytes: &[u8], decode: fn([u8; 2]) -> u16) -> String {
    let (chunks, tail) = bytes.as_chunks::<2>();
    let mut out: String = char::decode_utf16(chunks.iter().copied().map(decode)).map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
    if !tail.is_empty() {
        out.push(char::REPLACEMENT_CHARACTER);
    }
    out
}

/// An outline file's text: RTF is read into the tab-indented outline; plain text and Markdown
/// honour UTF-8, UTF-16LE and UTF-16BE BOMs and otherwise decode as UTF-8.
pub fn outline_text(bytes: &[u8]) -> String {
    if deckcraft_format::rtf::sniff_rtf(bytes) {
        deckcraft_format::rtf::rtf_to_outline(&String::from_utf8_lossy(bytes))
    } else {
        decode_outline_bytes(bytes)
    }
}

pub fn add_opened(s: &mut Session, name: &str, path: Option<String>, p: Presentation) -> usize {
    let title = std::path::Path::new(name).file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| name.to_string());
    crate::fonts::install_embedded_fonts(&p);
    let missing_fonts = crate::fonts::missing_fonts(&p);
    let mut st = DocState::new(p, path, title);
    super::design::remember_opened_themes(&mut st);
    st.missing_fonts = missing_fonts;
    s.add_document(st)
}

/// The source family of a presentation whose original path may be retained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenedFileFormat {
    DeckCraft,
    OpenXml,
}

/// A presentation read from disk, not yet added to a session: [`read_presentation_file`] needs no
/// session, so a host can run it on a background thread, hand the result to
/// [`Session::stage_loaded`] and add it with `file.adopt`.
#[derive(Debug)]
pub struct LoadedFile {
    pub path: String,
    pub doc: Presentation,
    /// A native or Open XML presentation can keep its path; imported outlines cannot.
    pub format: Option<OpenedFileFormat>,
    /// What the file had lost or damaged.
    pub damaged: Damage,
    /// The source parent from a path-based PowerPoint open, separate from its write destination.
    pub(crate) powerpoint_source_directory: Option<std::path::PathBuf>,
}

/// Read and parse the presentation at `path`.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_presentation_file(path: &str) -> Result<LoadedFile> {
    let bytes = crate::io::read_file(path).map_err(EngineError::Other)?;
    load_presentation(path, &bytes, true)
}

/// Parse `bytes` as the presentation file `path`, as [`read_presentation_file`] does after
/// reading it. The web host bridge uses it for a file its page sent, which then saves back to
/// that name like a file opened on the desktop.
pub fn loaded_file(path: &str, bytes: &[u8]) -> Result<LoadedFile> {
    load_presentation(path, bytes, false)
}

fn load_presentation(path: &str, bytes: &[u8], from_disk: bool) -> Result<LoadedFile> {
    let (doc, damaged) = open_checked(path, bytes)?;
    let format = if deckcraft_format::sniff(bytes) {
        Some(OpenedFileFormat::DeckCraft)
    } else {
        deckcraft_pptx::sniff(bytes).then_some(OpenedFileFormat::OpenXml)
    };
    let powerpoint_source_directory = if from_disk && (format == Some(OpenedFileFormat::OpenXml) || format.is_none() && deckcraft_ppt::sniff(bytes)) {
        std::path::absolute(path).ok().and_then(|path| path.parent().map(std::path::Path::to_path_buf))
    } else {
        None
    };
    Ok(LoadedFile { path: path.to_string(), doc, format, powerpoint_source_directory, damaged })
}

/// Add a loaded presentation as the active document: the shared end of `file.open` and
/// `file.adopt`. A damaged file opens as an untitled repaired copy, so Save can't overwrite the
/// original with the empty media.
fn adopt_loaded(s: &mut Session, f: LoadedFile) -> Result<Value> {
    let LoadedFile { path, doc, format, powerpoint_source_directory, damaged } = f;
    let keep_path = format.is_some() && damaged.is_empty();
    let i = add_opened(s, &path, keep_path.then(|| path.clone()), doc);
    s.doc_mut()?.opened_format = format.filter(|_| keep_path);
    report_damage(s, &damaged)?;
    s.doc_mut()?.powerpoint_source_directory = powerpoint_source_directory;
    opened_reply(s, i, &damaged)
}

/// The answer of opening document `i`, with `damaged`'s report. Shared by `file.open`'s fresh
/// read and `file.adopt` so their replies cannot drift.
fn opened_reply(s: &Session, i: usize, damaged: &Damage) -> Result<Value> {
    let st = s.doc()?;
    Ok(json!({
        "document": i, "slides": st.doc.slides.len(), "missingFonts": st.missing_fonts,
        "damagedMedia": damaged.media, "lostSlides": damaged.slides, "importWarnings": damaged.warnings,
    }))
}

/// The index of the open document whose path names the same file as `path`, as the UI's
/// `show_if_open` compares them (#2191). Opening it again would show a clean copy without the
/// unsaved edits (#2576). The active document wins when several name it.
#[cfg(not(target_arch = "wasm32"))]
fn open_index(s: &Session, path: &str) -> Option<usize> {
    let wanted = crate::io::same_file_key(path);
    let all: Vec<usize> =
        (0..s.documents().len()).filter(|&i| s.documents()[i].path.as_deref().is_some_and(|p| crate::io::same_file_key(p) == wanted)).collect();
    s.active_index().filter(|a| all.contains(a)).or_else(|| all.first().copied())
}

#[cfg(not(target_arch = "wasm32"))]
fn open(s: &mut Session, p: &Value) -> Result<Value> {
    let path = str_param(p, "path").ok_or_else(|| bad("file.open", "missing `path`"))?;
    crate::file_access::check_read(path).map_err(EngineError::Other)?;
    if let Some(i) = open_index(s, path) {
        s.set_active(i);
        let st = s.doc()?;
        let (title, saved) = (st.title(), st.path.clone());
        return Ok(json!({
            "document": i, "alreadyOpen": true, "title": title, "path": saved, "slides": st.doc.slides.len(),
            "missingFonts": st.missing_fonts, "damagedMedia": [], "lostSlides": [], "importWarnings": [],
        }));
    }
    adopt_loaded(s, read_presentation_file(path)?)
}

fn list_documents(s: &mut Session, _p: &Value) -> Result<Value> {
    let active = s.active_index();
    let docs: Vec<Value> = s
        .documents()
        .iter()
        .enumerate()
        .map(|(i, d)| json!({"index": i, "title": d.title(), "path": d.path, "dirty": d.is_dirty(), "active": active == Some(i)}))
        .collect();
    Ok(json!({"documents": docs}))
}

/// `file.adopt {path, token?}`: add the presentation a host read in the background and staged
/// with [`Session::stage_loaded`]. Without that staged file (a replayed journal, a stale token)
/// it reads `path` like `file.open`, so the journal entry stays replayable.
fn adopt(s: &mut Session, p: &Value) -> Result<Value> {
    let path = str_param(p, "path").ok_or_else(|| bad("file.adopt", "missing `path`"))?;
    let staged = p.get("token").and_then(Value::as_u64).and_then(|t| s.take_loaded(t)).filter(|f| f.path == path);
    match staged {
        Some(f) => adopt_loaded(s, f),
        #[cfg(not(target_arch = "wasm32"))]
        None => adopt_loaded(s, read_presentation_file(path)?),
        #[cfg(target_arch = "wasm32")]
        None => Err(bad("file.adopt", format!("{path} was not loaded"))),
    }
}
#[cfg(target_arch = "wasm32")]
fn open(_s: &mut Session, _p: &Value) -> Result<Value> {
    Err(EngineError::Other("use file.openBytes in the browser".into()))
}

fn open_bytes(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").unwrap_or("Presentation");
    let data = str_param(p, "data").and_then(base64_decode).ok_or_else(|| bad("file.openBytes", "missing or invalid base64 `data`"))?;
    let (doc, damaged) = open_checked(name, &data)?;
    let i = add_opened(s, name, None, doc);
    report_damage(s, &damaged)?;
    Ok(
        json!({"document": i, "missingFonts": s.doc()?.missing_fonts, "damagedMedia": damaged.media, "lostSlides": damaged.slides, "importWarnings": damaged.warnings}),
    )
}

/// Tell the user which pictures, media and slides a damaged file lost, and mark the copy repaired.
fn report_damage(s: &mut Session, damaged: &Damage) -> Result<()> {
    if damaged.is_empty() {
        return Ok(());
    }
    let st = s.doc_mut()?;
    st.title = format!("{} (Repaired)", st.title);
    let mut text = String::new();
    let n = damaged.media.len();
    if n > 0 {
        text = format!(
            "{n} picture{} or media file{} in this presentation couldn't be read and {} empty. ",
            if n == 1 { "" } else { "s" },
            if n == 1 { "" } else { "s" },
            if n == 1 { "is" } else { "are" },
        );
    }
    let n = damaged.slides.len();
    if n > 0 {
        text.push_str(&format!(
            "{n} slide{} in this file couldn't be read and {} left out. ",
            if n == 1 { "" } else { "s" },
            if n == 1 { "was" } else { "were" },
        ));
    }
    for w in &damaged.warnings {
        text.push_str(w);
        text.push_str(". ");
    }
    text.push_str("It was opened as a repaired copy; save it under a new name to keep the original file.");
    s.ui_requests.push(crate::UiRequest::Message { text });
    Ok(())
}

/// An OpenDocument presentation (`odp`), template (`otp`) or flat file (`fodp`) of `doc`, and
/// what it couldn't keep.
pub fn odp_report(doc: &Presentation, f: &str) -> Result<(Vec<u8>, Vec<String>)> {
    // Table cells get their table style's look from the renderer.
    let look = |p: &Presentation, sl: &deckcraft_model::Slide, t: &deckcraft_model::Table, r: usize, c: usize| {
        let ctx = deckcraft_model::resolve::Ctx::for_slide(p, sl)?;
        let l = deckcraft_render::table_cell_look(&ctx, t, r, c);
        let side = |k: usize| l.sides[k].or(l.border);
        Some(deckcraft_pptx::odp_write::CellLook { fill: l.fill, text: l.text, bold: l.bold, borders: [side(0), side(1), side(2), side(3)] })
    };
    // Charts (and objects we only keep) are drawn as pictures.
    let picture = |p: &Presentation, sl: &deckcraft_model::Slide, sh: &deckcraft_model::Shape| {
        let mut one = sl.clone();
        let mut s = sh.clone();
        s.xfrm = Some(deckcraft_model::resolve::Ctx::for_slide(p, sl).map(|c| deckcraft_model::resolve::xfrm(&c, sh)).unwrap_or_default());
        // The picture's frame turns it.
        if let Some(x) = &mut s.xfrm {
            x.rot = 0.0;
        }
        one.shapes = vec![s];
        deckcraft_render::render_shape_tight(p, &one, sh.id, 2.0).map(|img| img.to_png())
    };
    let hooks = deckcraft_pptx::odp_write::Hooks { cell_look: Some(&look), picture: Some(&picture) };
    let kind = match f {
        "otp" => deckcraft_pptx::odp_write::OdpKind::Template,
        "fodp" => deckcraft_pptx::odp_write::OdpKind::Flat,
        _ => deckcraft_pptx::odp_write::OdpKind::Presentation,
    };
    deckcraft_pptx::odp_write::export_odp_report(doc, hooks, kind).map_err(|e| EngineError::Other(e.to_string()))
}

/// [`save_bytes`], and what the format couldn't keep of an OpenDocument save or source.
pub fn save_report(doc: &Presentation, format: &str) -> Result<(Vec<u8>, Vec<String>)> {
    if matches!(format, "odp" | "otp" | "fodp") {
        return odp_report(doc, format);
    }
    let bytes = save_bytes(doc, format)?;
    // OpenDocument transitions with no preset of their own save as the nearest one.
    let nearest = matches!(format, "pptx" | "potx" | "ppsx") && doc.slides.iter().any(|sl| sl.transition.as_ref().is_some_and(|t| t.odf.is_some()));
    let lost = if nearest { vec!["LibreOffice transitions this format has no form for (saved as the nearest one)".to_string()] } else { vec![] };
    Ok((bytes, lost))
}

/// Encode the presentation in `format` (`deckcraft`, `pptx`, `potx`, `ppsx`, `odp`, `otp`, `fodp`, `outline`, `txt`, `pdf`, `gif`).
pub fn save_bytes(doc: &Presentation, format: &str) -> Result<Vec<u8>> {
    match format {
        f @ ("pptx" | "potx" | "ppsx") => deckcraft_pptx::export_as(doc, f).map_err(|e| EngineError::Other(e.to_string())),
        "outline" => Ok(deckcraft_format::slides_to_outline(doc).into_bytes()),
        "txt" => Ok(outline_txt_bytes(&deckcraft_format::slides_to_outline(doc))),
        "rtf" => Ok(deckcraft_format::rtf::slides_to_rtf(doc).into_bytes()),
        f @ ("odp" | "otp" | "fodp") => odp_report(doc, f).map(|r| r.0),
        "pdf" => deckcraft_pdf::export(doc, &Default::default()).map_err(|e| EngineError::Other(e.to_string())),
        "gif" => gif_bytes(doc, &Value::Null),
        "png" | "jpeg" | "jpg" => Err(EngineError::Other("saving a presentation as a single image isn't supported; use file.export".into())),
        "deckcraft" => deckcraft_format::save(doc).map_err(|e| EngineError::Other(e.to_string())),
        _ => Err(EngineError::Other(format!("unknown save format `{format}`"))),
    }
}

/// The `.txt` outline bytes: CRLF for the reference app, without doubling a CR that is
/// already in the text. A lone CR is an in-paragraph character, not a line break, so it becomes
/// a space (as `slides_to_outline` does for a vertical tab): writing it as CRLF would split the
/// paragraph into an unindented line on re-import. `TextBody::from_text` normalizes CR and CRLF
/// (`text.rs:739`), but imported text can still carry one, so normalize before adding CRLF.
/// Crate-visible so the regression test can feed it a CRLF string directly.
pub(crate) fn outline_txt_bytes(text: &str) -> Vec<u8> {
    text.replace("\r\n", "\n").replace('\r', " ").replace('\n', "\r\n").into_bytes()
}

/// Paper sizes for notes and handouts, for the UI's Print page.
pub use deckcraft_pdf::{PAPERS, paper_size};

/// PDF options from command params: `{layout: slides|notes|handouts, perPage, dpi, slides,
/// includeHidden, textLayer, frame, paper: letter|a4|legal|a3, orientation: portrait|landscape}` for a presentation of `count` slides. `slides` is a list of
/// 0-based indices or a range as typed in PowerPoint's Print page (`"1-3, 5"`, 1-based).
pub fn pdf_options(p: &Value, count: usize) -> Result<deckcraft_pdf::PdfOptions> {
    let mut o = deckcraft_pdf::PdfOptions { layout: deckcraft_pdf::PageLayout::Slides, ..Default::default() };
    o.layout = match str_param(p, "layout").unwrap_or("slides") {
        "notes" => deckcraft_pdf::PageLayout::Notes,
        "handouts" => {
            let per_page = opt_usize_param(p, "perPage", "file.export")?.unwrap_or(6);
            if ![1, 2, 3, 4, 6, 9].contains(&per_page) {
                return Err(bad("file.export", format!("perPage {per_page} isn't one of 1, 2, 3, 4, 6, 9")));
            }
            deckcraft_pdf::PageLayout::Handouts { per_page: per_page as u8 }
        }
        _ => deckcraft_pdf::PageLayout::Slides,
    };
    o.dpi = f64_or(p, "dpi", o.dpi).clamp(36.0, 600.0);
    o.slides = match p.get("slides") {
        Some(Value::Array(a)) => Some(a.iter().filter_map(|v| v.as_u64().map(|x| x as usize)).filter(|i| *i < count).collect()),
        Some(Value::String(text)) if !text.trim().is_empty() => Some(parse_slide_range(text, count)?),
        _ => None,
    };
    o.include_hidden = bool_or(p, "includeHidden", false);
    o.text_layer = bool_or(p, "textLayer", true);
    o.frame_slides = bool_or(p, "frame", true);
    let landscape = match str_param(p, "orientation").unwrap_or("portrait") {
        "portrait" => false,
        "landscape" => true,
        other => return Err(bad("file.export", format!("orientation “{other}” isn't portrait or landscape"))),
    };
    let paper = str_param(p, "paper").unwrap_or("letter");
    o.paper = deckcraft_pdf::paper_size(paper, landscape).ok_or_else(|| {
        let ids: Vec<&str> = deckcraft_pdf::PAPERS.iter().map(|p| p.0).collect();
        bad("file.export", format!("paper “{paper}” isn't one of {}", ids.join(", ")))
    })?;
    Ok(o)
}

/// A slide range as typed in the Print page's Slides box (`"1-3, 5"`; 1-based, either separator
/// `,` or `;`, ranges either way round) → 0-based indices in order, without repeats. Numbers past
/// the last slide or a range that isn't numbers is an error, as in PowerPoint.
pub fn parse_slide_range(text: &str, count: usize) -> Result<Vec<usize>> {
    let invalid = || bad("file.export", format!("“{text}” isn't a valid slide range: use numbers and ranges such as 1-3, 5"));
    let mut out: Vec<usize> = vec![];
    let mut seen: std::collections::HashSet<usize> = std::collections::HashSet::new();
    for part in text.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a.trim(), b.trim()),
            None => (part, part),
        };
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
        if !digits(a) || !digits(b) {
            return Err(invalid());
        }
        let (a, b) = (a.parse::<usize>().map_err(|_| invalid())?, b.parse::<usize>().map_err(|_| invalid())?);
        let (lo, hi) = (a.min(b), a.max(b));
        if lo == 0 || hi > count {
            return Err(bad("file.export", format!("the presentation has {count} slides; “{part}” is outside them")));
        }
        for i in lo - 1..hi {
            if seen.insert(i) {
                out.push(i);
            }
        }
    }
    if out.is_empty() {
        return Err(invalid());
    }
    Ok(out)
}

/// PDF bytes for `doc` with [`pdf_options`] from `p`.
pub fn pdf_bytes(doc: &Presentation, p: &Value) -> Result<Vec<u8>> {
    deckcraft_pdf::export(doc, &pdf_options(p, doc.slides.len())?).map_err(|e| EngineError::Other(e.to_string()))
}

/// The output extensions [`format_for_path`] maps to a writer of that format.
pub const WRITABLE_EXTENSIONS: &[&str] =
    &["deckcraft", "pptx", "potx", "ppsx", "odp", "otp", "fodp", "pdf", "png", "jpg", "jpeg", "gif", "txt", "md", "rtf"];

/// The format a file named `path` is written in, or `None` when its extension names no format
/// DeckCraft writes (`.svg`, no extension …): [`format_for_path`] would save
/// those as native `.deckcraft` bytes under the wrong name.
pub fn writable_format_for_path(path: &str) -> Option<&'static str> {
    let ext = std::path::Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    WRITABLE_EXTENSIONS.contains(&ext.as_str()).then(|| format_for_path(path))
}

/// Formats that can become the saved association of an editable presentation.
pub fn is_presentation_save_format(format: &str) -> bool {
    matches!(format, "deckcraft" | "pptx" | "potx" | "ppsx")
}

/// The editable presentation format named by a path, not an export-copy format.
pub fn presentation_save_format(path: &str) -> Option<&'static str> {
    writable_format_for_path(path).filter(|format| is_presentation_save_format(format))
}

/// Check Save policy before writing bytes or asking a host for a destination.
/// Serialization and Export deliberately support more formats than presentation Save.
pub fn validate_presentation_save(path: Option<&str>, format: Option<&str>) -> Result<()> {
    let path_format = path
        .map(|path| {
            presentation_save_format(path).ok_or_else(|| {
                EngineError::Other(format!(
                    "{path}: DeckCraft cannot save this file type as a presentation; choose .deckcraft, .pptx, .potx or .ppsx, or use Export to make a copy"
                ))
            })
        })
        .transpose()?;
    if let Some(format) = format {
        if !is_presentation_save_format(format) {
            return Err(EngineError::Other(format!(
                "DeckCraft cannot save `{format}` as a presentation; choose deckcraft, pptx, potx or ppsx, or use Export to make a copy"
            )));
        }
        if let (Some(path), Some(path_format)) = (path, path_format)
            && format != path_format
        {
            return Err(EngineError::Other(format!(
                "{path}: format `{format}` does not match the file type; save as {path_format} or choose a matching extension"
            )));
        }
    }
    Ok(())
}

/// The format a save path names, or an error listing the file types DeckCraft writes.
fn writable_format(path: &str) -> Result<&'static str> {
    writable_format_for_path(path).ok_or_else(|| {
        EngineError::Other(format!(
            "{path}: DeckCraft cannot save this file type; save as .pptx, .potx, .ppsx, .odp, .otp, .fodp, .deckcraft, .pdf, .png, .jpg/.jpeg, .gif, .txt, .md or .rtf"
        ))
    })
}

/// Whether an explicit output format names the same writer as the path. `txt`/`outline` are the
/// same writer only for a `.txt` path, and `jpg`/`jpeg` are aliases; every other mismatch would
/// write bytes that lie about the file type.
fn same_output_format(path: &str, path_format: &str, format: &str) -> bool {
    if format == path_format {
        return true;
    }
    let lower = path.to_ascii_lowercase();
    (lower.ends_with(".txt") && matches!((path_format, format), ("outline", "txt") | ("txt", "outline")))
        || matches!((path_format, format), ("jpeg", "jpg") | ("jpg", "jpeg"))
}

/// Whether an explicit export format may be written under `path`. A path with no extension
/// claims no file type, so `out --format png` keeps working. A path with one must name the same
/// writer [`same_output_format`] allows, with its `txt`/`outline` and `jpg`/`jpeg`
/// aliases; an extension DeckCraft does not write (`.pptm`, `.svg`) never matches.
fn export_format_matches_path(path: &str, format: &str) -> bool {
    let has_extension = std::path::Path::new(path).extension().is_some_and(|ext| !ext.is_empty());
    if !has_extension {
        return true;
    }
    writable_format_for_path(path).is_some_and(|path_format| same_output_format(path, path_format, format))
}

/// `.txt` needs CRLF for the reference app's outline importer; every other outline target
/// keeps LF.
fn outline_format<'a>(path: &str, format: &'a str) -> &'a str {
    if format == "outline" && path.to_ascii_lowercase().ends_with(".txt") { "txt" } else { format }
}

/// Animated GIF bytes for `doc` with the options in `p` (see [`crate::gif_export::GifOptions::from_params`]).
pub fn gif_bytes(doc: &Presentation, p: &Value) -> Result<Vec<u8>> {
    Ok(crate::gif_export::encode(doc, &crate::gif_export::GifOptions::from_params(p)?)?.bytes)
}

pub fn format_for_path(path: &str) -> &'static str {
    let l = path.to_ascii_lowercase();
    if l.ends_with(".pptx") {
        "pptx"
    } else if l.ends_with(".potx") {
        "potx"
    } else if l.ends_with(".ppsx") {
        "ppsx"
    } else if l.ends_with(".odp") {
        "odp"
    } else if l.ends_with(".otp") {
        "otp"
    } else if l.ends_with(".fodp") {
        "fodp"
    } else if l.ends_with(".png") {
        "png"
    } else if l.ends_with(".jpg") || l.ends_with(".jpeg") {
        "jpeg"
    } else if l.ends_with(".pdf") {
        "pdf"
    } else if l.ends_with(".gif") {
        "gif"
    } else if l.ends_with(".txt") {
        "txt"
    } else if l.ends_with(".md") {
        "outline"
    } else if l.ends_with(".rtf") {
        "rtf"
    } else {
        "deckcraft"
    }
}

/// The active presentation is saved as it is now: no unsaved changes, and `path` (when given)
/// becomes its file. `file.save` calls it after writing; the web host bridge calls it once the
/// page has the bytes.
pub fn mark_saved(s: &mut Session, path: Option<String>) -> Result<()> {
    let st = s.doc()?;
    let (uid, snapshot) = (st.uid, st.doc.clone());
    mark_saved_snapshot(s, uid, snapshot, path)
}

fn write_file(path: &str, bytes: &[u8]) -> Result<()> {
    crate::io::write_file(path, bytes).map_err(EngineError::Other)
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    let path = str_param(p, "path").map(String::from).or_else(|| s.active().and_then(|d| d.path.clone()));
    validate_presentation_save(path.as_deref(), str_param(p, "format"))?;
    let Some(path) = path else {
        s.ui_requests.push(crate::UiRequest::PickFile { purpose: "saveAs".into() });
        return Ok(json!({"needsPath": true}));
    };
    let format = format_for_path(&path);
    let (bytes, lost) = save_report(&s.doc()?.doc, format)?;
    write_file(&path, &bytes)?;
    mark_saved(s, Some(path.clone()))?;
    let mut out = json!({"path": path, "bytes": bytes.len()});
    if !lost.is_empty() {
        out["lost"] = json!(lost);
    }
    Ok(out)
}

fn save_as(s: &mut Session, p: &Value) -> Result<Value> {
    if str_param(p, "path").is_none() {
        validate_presentation_save(None, str_param(p, "format"))?;
        s.ui_requests.push(crate::UiRequest::PickFile { purpose: "saveAs".into() });
        return Ok(json!({"needsPath": true}));
    }
    save(s, p)
}

fn save_bytes_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let format = str_param(p, "format").unwrap_or("deckcraft");
    let (bytes, lost) = save_report(&s.doc()?.doc, format)?;
    let mut out = json!({"data": base64_encode(&bytes), "bytes": bytes.len()});
    if !lost.is_empty() || matches!(format, "odp" | "otp" | "fodp") {
        out["lost"] = json!(lost);
    }
    Ok(out)
}

/// `scale` for rendering `doc`'s slides to an image: within 0.01–16, and small enough that the
/// slide fits the renderer's largest picture ([`deckcraft_render::MAX_SIDE`]). Past that the
/// renderer clips, so a 4× export of a 4032 pt slide came out cropped to its first 16,000 pixels.
pub fn image_scale(doc: &Presentation, scale: f64) -> f64 {
    let scale = if scale.is_finite() { scale.clamp(0.01, 16.0) } else { 1.0 };
    let longest = doc.slide_size.width.max(doc.slide_size.height).max(1.0);
    scale.min(f64::from(deckcraft_render::MAX_SIDE) / longest)
}

/// Render slide `index` (current when absent) to PNG bytes.
pub fn render_png(doc: &Presentation, index: usize, scale: f64, edit: bool) -> (Vec<u8>, u32, u32) {
    render_png_with(doc, index, scale, edit, false)
}

/// [`render_png`]; `transparent` leaves the slide background out (#784).
pub fn render_png_with(doc: &Presentation, index: usize, scale: f64, edit: bool, transparent: bool) -> (Vec<u8>, u32, u32) {
    let scale = image_scale(doc, scale);
    let opts = deckcraft_render::RenderOpts { scale, edit, transparent_background: transparent, ..Default::default() };
    let img = deckcraft_render::render_slide(doc, index, &opts);
    (img.to_png_at(deckcraft_render::dpi_for_scale(scale)), img.width, img.height)
}

fn finite_scale(scale: f64) -> f64 {
    if scale.is_finite() { scale.clamp(0.01, 16.0) } else { 1.0 }
}

fn picture_bytes(img: &deckcraft_render::Image, format: &str, scale: f64) -> Vec<u8> {
    let dpi = deckcraft_render::dpi_for_scale(scale);
    if format == "png" { img.to_png_at(dpi) } else { img.to_jpeg_at(92, Some(dpi)) }
}

fn render(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let i = opt_usize_param(p, "slide", "file.render")?.unwrap_or(st.selection.slide);
    if i >= st.doc.slides.len() {
        return Err(bad("file.render", format!("no slide {i}")));
    }
    let (png, w, h) = render_png_with(&st.doc, i, f64_or(p, "scale", 1.0), bool_or(p, "edit", false), bool_or(p, "transparentBackground", false));
    Ok(json!({"png": base64_encode(&png), "width": w, "height": h}))
}

/// The colour the slide is drawn with at one point: what the Eyedropper takes.
fn color_at(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let i = opt_usize_param(p, "slide", "slide.colorAt")?.unwrap_or(st.selection.slide);
    if i >= st.doc.slides.len() {
        return Err(bad("slide.colorAt", format!("no slide {i}")));
    }
    let coord = |key: &str| {
        p.get(key)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
            .ok_or_else(|| bad("slide.colorAt", format!("`{key}` (a number, in slide units) is required")))
    };
    let (x, y) = (coord("x")?, coord("y")?);
    let scale = f64_or(p, "scale", 2.0).clamp(0.01, 16.0);
    let img = deckcraft_render::render_slide(&st.doc, i, &deckcraft_render::RenderOpts { scale, ..Default::default() });
    let (px, py) = (x * scale, y * scale);
    let inside = px >= 0.0 && py >= 0.0 && px < f64::from(img.width) && py < f64::from(img.height);
    let [r, g, b, a] =
        img.straight_at(px as u32, py as u32).filter(|_| inside).ok_or_else(|| bad("slide.colorAt", "the point is outside the slide"))?;
    Ok(json!({"color": format!("{r:02X}{g:02X}{b:02X}"), "alpha": a, "x": x, "y": y}))
}

/// `path` with the picture format's extension when the name has none (or an empty one): a
/// picture written under a bare name can't be opened by its type. `with_extension` replaces
/// an empty extension, so `slide.` becomes `slide.png`, not `slide..png`.
fn picture_path(path: &str, format: &str) -> String {
    let p = std::path::Path::new(path);
    match p.extension() {
        Some(ext) if !ext.is_empty() => path.to_string(),
        _ => p.with_extension(format).to_string_lossy().into_owned(),
    }
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    let path = str_param(p, "path").ok_or_else(|| bad("file.export", "missing `path`"))?.to_string();
    let format = match str_param(p, "format") {
        Some(f) => {
            if !export_format_matches_path(&path, f) {
                return Err(bad(
                    "file.export",
                    format!("{path}: format `{f}` does not match the file type; use a matching extension or drop the extension"),
                ));
            }
            f.to_string()
        }
        None => writable_format(&path)?.to_string(),
    };
    let format = outline_format(&path, &format).to_string();
    let st = s.doc()?;
    let scale = finite_scale(f64_or(p, "scale", 2.0));
    let transparent = bool_or(p, "transparentBackground", false);
    if transparent && format != "png" {
        return Err(bad("file.export", format!("a transparent background is for PNG export, not {format}")));
    }
    match format.as_str() {
        "png" | "jpeg" | "jpg" => {
            let slides: Vec<usize> = match opt_usize_param(p, "slide", "file.export")? {
                Some(i) => vec![i],
                None if bool_or(p, "all", false) => (0..st.doc.slides.len()).collect(),
                None => vec![st.selection.slide],
            };
            // Every slide checked before any file is written, so a bad index leaves nothing behind.
            if let Some(i) = slides.iter().find(|i| **i >= st.doc.slides.len()) {
                return Err(bad("file.export", format!("no slide {i}")));
            }
            let scale = image_scale(&st.doc, scale);
            let mut written = vec![];
            for (k, i) in slides.iter().enumerate() {
                let img = deckcraft_render::render_slide(
                    &st.doc,
                    *i,
                    &deckcraft_render::RenderOpts { scale, transparent_background: transparent, ..Default::default() },
                );
                let bytes = picture_bytes(&img, &format, scale);
                let out = if slides.len() == 1 {
                    picture_path(&path, &format)
                } else {
                    let pth = std::path::Path::new(&path);
                    let stem = pth.file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|| "Slide".into());
                    let ext = pth.extension().map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|| format.clone());
                    pth.with_file_name(format!("{stem}{}.{ext}", k + 1)).to_string_lossy().to_string()
                };
                // Say which slides made it when one can't be written (disk full part-way).
                write_file(&out, &bytes)
                    .map_err(|e| if written.is_empty() { e } else { EngineError::Other(format!("{e} (slides 1–{k} were written)")) })?;
                written.push(out);
            }
            Ok(json!({"files": written}))
        }
        "pdf" => {
            let bytes = pdf_bytes(&st.doc, p)?;
            write_file(&path, &bytes)?;
            Ok(json!({"path": path, "bytes": bytes.len()}))
        }
        "gif" => {
            // `slides` may be a range, as for PDF ("1-3,5").
            let mut gp = p.clone();
            if let Some(text) = p.get("slides").and_then(Value::as_str) {
                gp["slides"] = json!(parse_slide_range(text, st.doc.slides.len())?);
            }
            let out = crate::gif_export::encode(&st.doc, &crate::gif_export::GifOptions::from_params(&gp)?)?;
            write_file(&path, &out.bytes)?;
            Ok(json!({
                "path": path,
                "bytes": out.bytes.len(),
                "frames": out.frames,
                "width": out.width,
                "height": out.height,
                "secondsPerSlide": f64::from(out.delay_cs) / 100.0,
            }))
        }
        "pptx" | "potx" | "ppsx" | "odp" | "otp" | "fodp" | "deckcraft" | "outline" | "txt" | "rtf" => {
            let (bytes, lost) = save_report(&st.doc, &format)?;
            write_file(&path, &bytes)?;
            let mut out = json!({"path": path, "bytes": bytes.len()});
            if !lost.is_empty() {
                out["lost"] = json!(lost);
            }
            Ok(out)
        }
        other => Err(bad("file.export", format!("unknown format `{other}`"))),
    }
}

/// File › Info: what the Info page shows about the active presentation.
fn info(s: &mut Session, _p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let doc = &st.doc;
    #[cfg(not(target_arch = "wasm32"))]
    let bytes = st.path.as_deref().and_then(crate::io::file_len);
    #[cfg(target_arch = "wasm32")]
    let bytes: Option<u64> = None;
    Ok(json!({
        "title": st.title(),
        "path": st.path,
        "format": st.path.as_deref().map(format_for_path),
        "dirty": st.is_dirty(),
        "slides": doc.slides.len(),
        "hiddenSlides": doc.slides.iter().filter(|sl| sl.hidden).count(),
        "sections": doc.sections.len(),
        "bytes": bytes,
        "properties": serde_json::to_value(&doc.props).unwrap_or_default(),
    }))
}

fn close(s: &mut Session, _p: &Value) -> Result<Value> {
    if let Some(i) = s.active_index() {
        s.close_document(i);
    }
    ok()
}

fn properties(s: &mut Session, p: &Value) -> Result<Value> {
    let fields = ["title", "subject", "author", "keywords", "comments", "category", "company"];
    if fields.iter().any(|f| p.get(*f).is_some()) {
        s.edit(|doc, _| {
            let pr = &mut doc.props;
            for f in fields {
                if let Some(v) = str_param(p, f) {
                    let slot = match f {
                        "title" => &mut pr.title,
                        "subject" => &mut pr.subject,
                        "author" => &mut pr.author,
                        "keywords" => &mut pr.keywords,
                        "comments" => &mut pr.comments,
                        "category" => &mut pr.category,
                        _ => &mut pr.company,
                    };
                    *slot = v.to_string();
                }
            }
            Ok(())
        })?;
    }
    Ok(serde_json::to_value(&s.doc()?.doc.props).unwrap_or_default())
}

fn revert(s: &mut Session, _p: &Value) -> Result<Value> {
    let st = s.doc_mut()?;
    st.doc = st.saved_doc.clone();
    st.history = crate::History { limit: st.history.limit, ..Default::default() };
    st.revision += 1;
    ok()
}

fn next_window(s: &mut Session, p: &Value) -> Result<Value> {
    let n = s.documents().len();
    if n == 0 {
        return ok();
    }
    let i = usize_param(p, "index").unwrap_or_else(|| (s.active_index().unwrap_or(0) + 1) % n);
    s.set_active(i.min(n - 1));
    ok()
}

fn recovery_dir(s: &Session) -> Result<std::path::PathBuf> {
    s.recovery_dir.clone().ok_or_else(|| EngineError::Other("no recovery folder is set".into()))
}

fn recovery_save(s: &mut Session, _p: &Value) -> Result<Value> {
    let dir = recovery_dir(s)?;
    Ok(json!({"written": crate::recovery::save(s, &dir)?}))
}

fn recovery_list(s: &mut Session, _p: &Value) -> Result<Value> {
    let dir = recovery_dir(s)?;
    Ok(Value::Array(
        crate::recovery::list(&dir)
            .into_iter()
            .map(|(uid, mut m)| {
                if let Some(o) = m.as_object_mut() {
                    o.insert("uid".into(), json!(uid));
                }
                m
            })
            .collect(),
    ))
}

fn recovery_open(s: &mut Session, _p: &Value) -> Result<Value> {
    let dir = recovery_dir(s)?;
    Ok(json!({"opened": crate::recovery::open(s, &dir)?}))
}

fn recovery_discard(s: &mut Session, p: &Value) -> Result<Value> {
    let dir = recovery_dir(s)?;
    match p.get("uid").and_then(Value::as_u64) {
        Some(uid) => crate::recovery::discard(&dir, uid),
        None => {
            for (uid, _) in crate::recovery::list(&dir) {
                crate::recovery::discard(&dir, uid);
            }
        }
    }
    ok()
}

#[cfg(test)]
#[path = "color_at_tests.rs"]
mod color_at_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::{parse_slide_range, write_file};

    #[test]
    fn broad_and_repeated_slide_ranges_expand_once() {
        // 200 copies of a 100,000-slide range: each index once, in order, without a scan per index.
        let text = vec!["1-100000"; 200].join(",");
        let v = parse_slide_range(&text, 100_000).unwrap();
        assert_eq!(v.len(), 100_000);
        assert!(v.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(parse_slide_range("3, 1-3, 2", 3).unwrap(), vec![2, 0, 1]);
    }

    #[test]
    fn slide_range_rejects_plus_sign() {
        assert!(parse_slide_range("+2", 3).is_err());
        assert!(parse_slide_range("+1-+3", 3).is_err());
        assert_eq!(parse_slide_range("1-3", 3).unwrap(), vec![0, 1, 2]);
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("deckcraft-write-file-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn write_file_does_not_touch_a_predictable_saving_sibling() {
        let dir = scratch("sibling");
        let dest = dir.join("deck.deckcraft");
        let dest_str = dest.to_str().unwrap();
        std::fs::write(&dest, b"old").unwrap();
        std::fs::write(dir.join("deck.deckcraft.saving"), b"precious").unwrap();
        write_file(dest_str, b"new").unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
        assert_eq!(std::fs::read(dir.join("deck.deckcraft.saving")).unwrap(), b"precious");
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 2, "no temporary file may be left behind: {names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_file_failed_rename_keeps_destination_and_cleans_up() {
        let dir = scratch("failed");
        let dest = dir.join("target");
        std::fs::create_dir(&dest).unwrap();
        assert!(write_file(dest.to_str().unwrap(), b"new").is_err());
        assert!(dest.is_dir());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Reads through the common validated transport callbacks and parses the presentation.
/// Maps transport failures to the engine error type.
pub fn read_presentation_file_with<M, R>(path: &str, metadata: M, read: R) -> crate::Result<LoadedFile>
where
    M: FnOnce(&str) -> std::result::Result<(bool, u64), String>,
    R: FnOnce(&str) -> std::result::Result<Vec<u8>, String>,
{
    let bytes = crate::io::read_file_with(path, metadata, read).map_err(EngineError::Other)?;
    load_presentation(path, &bytes, true)
}

/// Records the serialized snapshot as the saved state of its originating document.
/// Leaves later edits dirty and never switches or redirects a closed document.
pub fn mark_saved_snapshot(s: &mut Session, uid: u64, snapshot: std::sync::Arc<deckcraft_model::Presentation>, path: Option<String>) -> Result<()> {
    validate_presentation_save(path.as_deref(), None)?;
    let st = s.docs.iter_mut().find(|d| d.uid == uid).ok_or_else(|| EngineError::Other("the presentation is closed".into()))?;
    st.saved_doc = snapshot;
    if path.is_some() {
        st.path = path;
        st.opened_format = None;
    }
    st.revision += 1;
    if !st.is_dirty()
        && let Some(dir) = &s.recovery_dir
    {
        crate::recovery::discard(dir, uid);
    }
    Ok(())
}
