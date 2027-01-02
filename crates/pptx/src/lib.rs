//! PPTX import and export: Office Open XML PresentationML / DrawingML, delegated to the shared
//! `craft-pptx` crate.
//!
//! [`import`] reads a package leniently (unknown parts are skipped, malformed parts are logged and
//! ignored, every size and depth is bounded) into the DeckCraft model; [`export`] writes a valid
//! package that PowerPoint opens without repair.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod cameo;
mod cfb;
mod convert;
pub use cameo::cameo_poster;
mod xml;

pub use craft_pptx::MAX_TAG_BYTES;
/// The bounded XML reader the importer uses, for callers that read kept fragments (a shape's
/// 3-D settings) instead of scanning strings.
pub use xml::{Doc as XmlDoc, El as XmlEl, parse as parse_xml};

use deckcraft_model::{Presentation, Shape, ShapeKind, defaults};

#[derive(Debug, thiserror::Error)]
pub enum PptxError {
    #[error("not a PPTX file: {0}")]
    NotPptx(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("write failed: {0}")]
    Write(String),
    #[error("malformed XML: {0}")]
    Xml(String),
}

impl From<craft_pptx::Error> for PptxError {
    fn from(e: craft_pptx::Error) -> Self {
        match e {
            craft_pptx::Error::NotPptx(m) => PptxError::NotPptx(m),
            craft_pptx::Error::Unsupported(m) => PptxError::Unsupported(m),
            craft_pptx::Error::Write(m) => PptxError::Write(m),
            craft_pptx::Error::Xml(m) => PptxError::Xml(m),
        }
    }
}

struct DeckDefaults;

impl craft_pptx::Defaults for DeckDefaults {
    fn master(&self, size: deckcraft_geom::Size, after: u32) -> (craft_pptx::Master, u32) {
        let (m, last) = defaults::build_master(size, Default::default(), after);
        (convert::master_to_craft(&m), last)
    }

    fn theme(&self) -> craft_drawingml::theme::Theme {
        convert::theme_to_craft(&deckcraft_model::theme::Theme::default())
    }

    fn master_styles(&self) -> (craft_drawingml::text::ListStyle, craft_drawingml::text::ListStyle, craft_drawingml::text::ListStyle) {
        // An imported empty master style must stay empty on save; new decks already carry their
        // populated master styles in the model.
        Default::default()
    }

    fn application(&self) -> &str {
        "DeckCraft"
    }
}

/// Does this look like an OOXML package (zip with `[Content_Types].xml`)?
///
/// The part is looked up in the archive's central directory, not in the leading bytes: writers may
/// store it anywhere in the archive (recent PowerPoint builds put it last, megabytes in).
pub fn sniff(bytes: &[u8]) -> bool {
    craft_pptx::sniff(bytes)
}

/// Is this a password-protected presentation (an encrypted package inside a compound file)?
pub fn is_encrypted(bytes: &[u8]) -> bool {
    cfb::is_encrypted(bytes)
}

const MAX_SLIDE_ENTRIES: usize = 10_000;

/// Checks `ppt/presentation.xml` for > 10,000 slide-list entries (refused instead of truncated)
/// and collects any `sldId` entries whose relationship is missing so `import_checked` /
/// `import_report` report them as lost slides.
fn preflight_slides(bytes: &[u8]) -> Result<Vec<String>, PptxError> {
    let Ok(mut pkg) = craft_opc::LazyPackage::open(bytes, &craft_pptx::LIMITS) else {
        return Ok(vec![]);
    };
    let root_rels = pkg.rels("").unwrap_or_default();
    let pres_path = root_rels.first("officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "ppt/presentation.xml".into());
    let Ok(Some(pres_bytes)) = pkg.read_limited(&pres_path, craft_pptx::MAX_XML_PART as u64) else {
        return Ok(vec![]);
    };
    let Ok(pres_el) = craft_drawingml::xmlx::parse(&pres_bytes) else {
        return Ok(vec![]);
    };
    let pres_rels = pkg.rels(&pres_path).unwrap_or_default();
    let mut lost = Vec::new();
    if let Some(list) = pres_el.child(craft_xml::Local("sldIdLst")) {
        let mut count = 0usize;
        for s in list.children(craft_xml::Local("sldId")) {
            count += 1;
            if count > MAX_SLIDE_ENTRIES {
                return Err(PptxError::Unsupported(format!("presentation has more than {MAX_SLIDE_ENTRIES} slides")));
            }
            let rid = s.attr_local("r:id").unwrap_or("");
            if pres_rels.target(rid).is_none() {
                let id = s.attr_local("id").and_then(craft_xml::value::to_u32_lossy).unwrap_or(0);
                lost.push(format!("slide {id} (missing relationship {rid})"));
            }
        }
    }
    Ok(lost)
}

fn has_unfolded_paragraph_builds(p: &Presentation) -> bool {
    p.slides.iter().any(|s| s.animations.windows(2).any(|w| w[0].paragraph.is_some() && w[1].paragraph.is_some() && w[0].shape == w[1].shape))
}

#[derive(Default)]
struct SlideTimingInfo {
    opt_out: std::collections::HashSet<u32>,
    offsets: std::collections::HashMap<(u32, u32), u32>,
}

fn timing_ms(e: &craft_xml::El, name: &str) -> Option<u32> {
    let v = e.attr_local(name)?.trim();
    if v == "indefinite" {
        return None;
    }
    v.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0).map(|n| n.min(u32::MAX as f64) as u32)
}

fn collect_timing_offsets(e: &craft_xml::El, offset: u32, out: &mut std::collections::HashMap<(u32, u32), u32>, depth: usize) {
    if depth > 64 {
        return;
    }
    for c in e.elements() {
        if c.is(craft_xml::Local("cTn")) && c.attr_local("presetClass").is_some() {
            if let Some(sp) = c.find(craft_xml::Local("spTgt"))
                && let Some(spid) = sp.attr_local("spid").and_then(craft_xml::value::to_u32_lossy)
                && let Some(p) = sp
                    .path(&[craft_xml::Local("txEl"), craft_xml::Local("pRg")])
                    .and_then(|r| r.attr_local("st"))
                    .and_then(craft_xml::value::to_u32_lossy)
            {
                out.entry((spid, p)).or_insert(offset);
            }
            continue;
        }
        let mut next_offset = offset;
        if c.is(craft_xml::Local("cTn"))
            && let Some(cond) = c.path(&[craft_xml::Local("stCondLst"), craft_xml::Local("cond")])
        {
            if cond.attr_local("delay").map(str::trim) == Some("indefinite") {
                next_offset = 0;
            } else {
                next_offset = next_offset.saturating_add(timing_ms(cond, "delay").unwrap_or(0));
            }
        }
        collect_timing_offsets(c, next_offset, out, depth + 1);
    }
}

fn defers_start(st: &craft_xml::El) -> bool {
    let is_immediate = |c: &craft_xml::El| {
        matches!(c.attr_local("evt"), None | Some("onBegin"))
            && c.attr_local("delay").map(str::trim) == Some("0")
            && c.child(craft_xml::Local("tgtEl")).is_none()
            && c.child(craft_xml::Local("tn")).is_none()
            && c.child(craft_xml::Local("rtn")).is_none()
    };
    let conds: Vec<_> = st.children(craft_xml::Local("cond")).collect();
    !conds.is_empty()
        && !conds.iter().any(|c| is_immediate(c))
        && conds.iter().any(|c| c.attr_local("evt").is_some() || c.attr_local("delay").map(str::trim) != Some("0"))
}

fn is_main_seq_auto(st: &craft_xml::El, main_seq_id: Option<u32>) -> bool {
    let Some(ms_id) = main_seq_id else {
        return false;
    };
    let is_indefinite = |d: &craft_xml::El| {
        d.attr_local("evt").is_none()
            && d.attr_local("delay").map(str::trim) == Some("indefinite")
            && d.child(craft_xml::Local("tgtEl")).is_none()
            && d.child(craft_xml::Local("tn")).is_none()
            && d.child(craft_xml::Local("rtn")).is_none()
    };
    let is_main_seq_on_begin = |d: &craft_xml::El| {
        d.attr_local("evt") == Some("onBegin")
            && d.attr_local("delay").map(str::trim) == Some("0")
            && d.child(craft_xml::Local("tgtEl")).is_none()
            && d.child(craft_xml::Local("rtn")).is_none()
            && d.child(craft_xml::Local("tn")).and_then(|tn| tn.attr_local("val")).and_then(craft_xml::value::to_u32_lossy) == Some(ms_id)
    };
    st.children(craft_xml::Local("cond")).any(is_indefinite)
        && st.children(craft_xml::Local("cond")).any(is_main_seq_on_begin)
        && st.children(craft_xml::Local("cond")).all(|d| is_indefinite(d) || is_main_seq_on_begin(d))
}

fn collect_media_nodes<'a>(e: &'a craft_xml::El, deferred: bool, out: &mut Vec<(&'a craft_xml::El, bool)>, depth: usize) {
    if depth > 64 || out.len() >= 10_000 {
        return;
    }
    let mut deferred = deferred;
    if e.is(craft_xml::Local("cTn"))
        && let Some(st) = e.child(craft_xml::Local("stCondLst"))
        && defers_start(st)
    {
        deferred = true;
    }
    if e.is(craft_xml::Local("video")) || e.is(craft_xml::Local("audio")) {
        out.push((e, deferred));
        return;
    }
    for c in e.elements() {
        collect_media_nodes(c, deferred, out, depth + 1);
    }
}

#[derive(Clone, Copy)]
struct MediaPlayAt {
    trigger: Option<u32>,
    main_seq_id: Option<u32>,
    offset: u32,
    deferred: bool,
}

fn collect_media_plays<'a>(e: &'a craft_xml::El, at: MediaPlayAt, out: &mut Vec<(&'a craft_xml::El, MediaPlayAt)>, depth: usize) {
    if depth > 64 || out.len() > 10_000 {
        return;
    }
    for c in e.elements() {
        if c.is(craft_xml::Local("cTn")) && c.attr_local("presetClass").is_some() {
            let deferred = at.deferred || c.child(craft_xml::Local("stCondLst")).is_some_and(defers_start);
            out.push((c, MediaPlayAt { deferred, ..at }));
            continue;
        }
        let mut next = at;
        if c.is(craft_xml::Local("seq"))
            && let Some(ctn) = c.child(craft_xml::Local("cTn"))
            && ctn.attr_local("nodeType") == Some("interactiveSeq")
        {
            next.trigger = ctn
                .path(&[craft_xml::Local("stCondLst"), craft_xml::Local("cond"), craft_xml::Local("tgtEl"), craft_xml::Local("spTgt")])
                .and_then(|s| s.attr_local("spid"))
                .and_then(craft_xml::value::to_u32_lossy);
            next.main_seq_id = None;
        }
        if c.is(craft_xml::Local("cTn")) {
            let is_main_seq = c.attr_local("nodeType") == Some("mainSeq");
            if let Some(st) = c.child(craft_xml::Local("stCondLst")) {
                if !(!is_main_seq && !next.deferred && is_main_seq_auto(st, next.main_seq_id)) && defers_start(st) {
                    next.deferred = true;
                }
                if let Some(cond) = st.child(craft_xml::Local("cond")) {
                    if cond.attr_local("delay").map(str::trim) == Some("indefinite") {
                        next.offset = 0;
                    } else {
                        next.offset = next.offset.saturating_add(timing_ms(cond, "delay").unwrap_or(0));
                    }
                }
            }
            next.main_seq_id = if is_main_seq && !next.deferred { c.attr_local("id").and_then(craft_xml::value::to_u32_lossy) } else { None };
        }
        collect_media_plays(c, next, out, depth + 1);
    }
}

fn apply_media_timing(timing: &craft_xml::El, shapes: &mut [Shape]) {
    let mut nodes = Vec::new();
    collect_media_nodes(timing, false, &mut nodes, 0);
    for (node, deferred) in nodes {
        let Some(cm) = node.child(craft_xml::Local("cMediaNode")) else { continue };
        let Some(spid) = cm
            .path(&[craft_xml::Local("tgtEl"), craft_xml::Local("spTgt")])
            .and_then(|t| t.attr_local("spid"))
            .and_then(craft_xml::value::to_u32_lossy)
        else {
            continue;
        };
        let Some(ShapeKind::Media(clip)) = deckcraft_model::find_shape_mut(shapes, deckcraft_model::ShapeId(spid)).map(|s| &mut s.kind) else {
            continue;
        };
        if cm.child(craft_xml::Local("cTn")).and_then(|c| c.attr_local("fill")) == Some("remove") {
            clip.rewind = true;
        }
        if [node.attr_local("isNarration"), cm.attr_local("isNarration"), cm.attr_local("narration")]
            .into_iter()
            .flatten()
            .any(|v| craft_xml::value::to_bool(v) == Some(true))
        {
            clip.narration = true;
        }
        if cm.attr_local("numSld").and_then(craft_xml::value::to_u32_lossy).is_some_and(|n| n > 1) {
            clip.play_across_slides = true;
        }
        if !deferred
            && cm
                .path(&[craft_xml::Local("cTn"), craft_xml::Local("stCondLst"), craft_xml::Local("cond")])
                .is_some_and(|c| c.attr_local("evt").is_none() && c.attr_local("delay").map(str::trim) == Some("0"))
        {
            clip.autoplay = true;
        }
    }
    let root_deferred = timing
        .path(&[craft_xml::Local("tnLst"), craft_xml::Local("par"), craft_xml::Local("cTn"), craft_xml::Local("stCondLst")])
        .is_some_and(defers_start);
    if !root_deferred && let Some(tn) = timing.child(craft_xml::Local("tnLst")) {
        let mut found = Vec::new();
        collect_media_plays(tn, MediaPlayAt { trigger: None, main_seq_id: None, offset: 0, deferred: false }, &mut found, 0);
        for (c, f) in found.into_iter().filter(|(_, f)| f.trigger.is_none()) {
            if c.attr_local("nodeType") == Some("clickEffect") || f.deferred {
                break;
            }
            let delay = c.path(&[craft_xml::Local("stCondLst"), craft_xml::Local("cond")]).and_then(|d| timing_ms(d, "delay")).unwrap_or(0);
            let command_deferred = c
                .find(craft_xml::Local("cmd"))
                .and_then(|cmd| cmd.path(&[craft_xml::Local("cBhvr"), craft_xml::Local("cTn"), craft_xml::Local("stCondLst")]))
                .is_some_and(defers_start);
            if c.attr_local("presetClass") == Some("mediacall")
                && c.attr_local("presetID").and_then(craft_xml::value::to_u32_lossy) == Some(1)
                && f.offset == 0
                && delay == 0
                && !command_deferred
                && let Some(spid) = c.find(craft_xml::Local("spTgt")).and_then(|t| t.attr_local("spid")).and_then(craft_xml::value::to_u32_lossy)
                && let Some(ShapeKind::Media(clip)) = deckcraft_model::find_shape_mut(shapes, deckcraft_model::ShapeId(spid)).map(|s| &mut s.kind)
            {
                clip.autoplay = true;
            }
        }
    }
}

fn has_media_shapes(shapes: &[Shape]) -> bool {
    shapes.iter().any(|s| match &s.kind {
        ShapeKind::Media(_) => true,
        ShapeKind::Group { children, .. } => has_media_shapes(children),
        _ => false,
    })
}

fn has_unpreviewed_ole_shapes(shapes: &[Shape]) -> bool {
    shapes.iter().any(|s| match &s.kind {
        ShapeKind::Opaque { preview: None, .. } => true,
        ShapeKind::Group { children, .. } => has_unpreviewed_ole_shapes(children),
        _ => false,
    })
}

/// The VML part with Office conditional-comment markers (`<!--[if …]>`, `<![if …]>`, `<![endif]-->`) removed, so shapes wrapped in them are parsed.
fn strip_vml_conditionals(bytes: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    let mut changed = false;
    while at < bytes.len() {
        let rest = &bytes[at..];
        let marker = rest.iter().position(|b| *b == b'<').map(|i| at + i);
        let Some(start) = marker else {
            out.extend_from_slice(rest);
            break;
        };
        out.extend_from_slice(&bytes[at..start]);
        let rest = &bytes[start..];
        let conditional = rest.starts_with(b"<!--[if") || rest.starts_with(b"<![if") || rest.starts_with(b"<![endif");
        if conditional {
            let Some(end) = rest.iter().position(|b| *b == b'>') else {
                out.extend_from_slice(rest);
                break;
            };
            let mut next = start + end + 1;
            if bytes.get(next..next + 3) == Some(b"-->") {
                next += 3;
            }
            at = next;
            changed = true;
            continue;
        }
        out.push(b'<');
        at = start + 1;
    }
    if changed { std::borrow::Cow::Owned(out) } else { std::borrow::Cow::Borrowed(bytes) }
}

fn collect_vml_shapes<'a>(e: &'a craft_xml::El, out: &mut Vec<&'a craft_xml::El>, depth: usize) {
    if depth > 64 || out.len() >= 10_000 {
        return;
    }
    if e.is(craft_xml::Local("shape")) {
        out.push(e);
    }
    for c in e.elements() {
        collect_vml_shapes(c, out, depth + 1);
    }
}

fn vml_index(pkg: &mut craft_opc::LazyPackage, vml: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    let Ok(Some(raw)) = pkg.read_limited(vml, craft_pptx::MAX_XML_PART as u64) else {
        return out;
    };
    let cleaned = strip_vml_conditionals(&raw);
    let Ok(root) = craft_drawingml::xmlx::parse(&cleaned) else {
        return out;
    };
    let rels = pkg.rels(vml).unwrap_or_default();
    let mut shapes = Vec::new();
    collect_vml_shapes(&root, &mut shapes, 0);
    for s in shapes {
        let Some(img) = s.find(craft_xml::Local("imagedata")) else { continue };
        let Some(rid) = img.attr_local("relid").or_else(|| img.attr_local("id")) else { continue };
        let Some(target) = rels.target(rid) else { continue };
        let keys = [s.attr_local("spid"), s.attr_local("id")];
        for key in keys.into_iter().flatten().filter(|k| !k.is_empty()) {
            out.entry(key.to_string()).or_insert_with(|| target.to_string());
        }
    }
    out
}

fn collect_ole_spids(e: &craft_xml::El, out: &mut Vec<(u32, String)>, depth: usize) {
    if depth > 64 || out.len() >= 10_000 {
        return;
    }
    if e.is(craft_xml::Local("graphicFrame"))
        && let Some(id) = e
            .path(&[craft_xml::Local("nvGraphicFramePr"), craft_xml::Local("cNvPr")])
            .and_then(|c| c.attr_local("id"))
            .and_then(craft_xml::value::to_u32_lossy)
        && let Some(ole) = e.find(craft_xml::Local("oleObj"))
        && let Some(spid) = ole.attr_local("spid").filter(|s| !s.is_empty())
    {
        out.push((id, spid.to_string()));
    }
    for c in e.elements() {
        collect_ole_spids(c, out, depth + 1);
    }
}

fn media_content_type(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("") {
        e if e.eq_ignore_ascii_case("png") => "image/png",
        e if e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg") => "image/jpeg",
        e if e.eq_ignore_ascii_case("gif") => "image/gif",
        e if e.eq_ignore_ascii_case("svg") => "image/svg+xml",
        e if e.eq_ignore_ascii_case("emf") => "image/x-emf",
        e if e.eq_ignore_ascii_case("wmf") => "image/x-wmf",
        _ => "application/octet-stream",
    }
}

fn apply_ole_vml_previews(pkg: &mut craft_opc::LazyPackage, slide_path: &str, se: &craft_xml::El, pres: &mut Presentation, slide_idx: usize) {
    let mut ole_spids = Vec::new();
    collect_ole_spids(se, &mut ole_spids, 0);
    if ole_spids.is_empty() {
        return;
    }
    let slide_rels = pkg.rels(slide_path).unwrap_or_default();
    let vml_targets: Vec<String> = slide_rels.all("vmlDrawing").filter(|r| !r.external).map(|r| r.target.clone()).collect();
    if vml_targets.is_empty() {
        return;
    }
    let mut indices = Vec::new();
    for vml in &vml_targets {
        indices.push(vml_index(pkg, vml));
    }
    for (shape_id, spid) in ole_spids {
        let needs_preview = pres
            .slides
            .get(slide_idx)
            .and_then(|sl| deckcraft_model::find_shape(&sl.shapes, deckcraft_model::ShapeId(shape_id)))
            .is_some_and(|sh| matches!(&sh.kind, ShapeKind::Opaque { preview: None, .. }));
        if !needs_preview {
            continue;
        }
        let Some(img_target) = indices.iter().find_map(|idx| idx.get(&spid)).cloned() else {
            continue;
        };
        let Ok(Some(img_bytes)) = pkg.read_limited(&img_target, 64 << 20) else {
            continue;
        };
        let name = img_target.rsplit_once('/').map_or(img_target.as_str(), |(_, n)| n).to_string();
        let ct = media_content_type(&name);
        let Some(media_id) = pres.add_media(&name, ct, img_bytes) else {
            continue;
        };
        if let Some(slide_arc) = pres.slides.get_mut(slide_idx)
            && let Some(sh) = deckcraft_model::find_shape_mut(&mut std::sync::Arc::make_mut(slide_arc).shapes, deckcraft_model::ShapeId(shape_id))
            && let ShapeKind::Opaque { preview, .. } = &mut sh.kind
        {
            *preview = Some(media_id);
        }
    }
}

fn post_import_timing(bytes: &[u8], pres: &mut Presentation) {
    let need_builds = has_unfolded_paragraph_builds(pres);
    let need_media = pres.slides.iter().any(|s| has_media_shapes(&s.shapes));
    let need_ole = pres.slides.iter().any(|s| has_unpreviewed_ole_shapes(&s.shapes));
    let Ok(mut pkg) = craft_opc::LazyPackage::open(bytes, &craft_pptx::LIMITS) else {
        return;
    };
    let root_rels = pkg.rels("").unwrap_or_default();
    let pres_path = root_rels.first("officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "ppt/presentation.xml".into());
    let Ok(Some(pres_bytes)) = pkg.read_limited(&pres_path, craft_pptx::MAX_XML_PART as u64) else {
        return;
    };
    let Ok(pres_el) = craft_drawingml::xmlx::parse(&pres_bytes) else {
        return;
    };
    let pres_rels = pkg.rels(&pres_path).unwrap_or_default();
    if let Some(target) = pres_rels.first("presProps").map(|r| r.target.clone())
        && let Ok(Some(pb)) = pkg.read_limited(&target, craft_pptx::MAX_XML_PART as u64)
        && let Some(color) = read_show_laser_color(&pb)
    {
        pres.show.laser_color = color;
    }
    let Some(list) = pres_el.child(craft_xml::Local("sldIdLst")) else {
        return;
    };
    let mut imported = 0usize;
    let mut seen_targets = std::collections::HashSet::new();
    for s in list.children(craft_xml::Local("sldId")).take(MAX_SLIDE_ENTRIES) {
        let Some(target) = s.attr_local("r:id").and_then(|rid| pres_rels.target(rid)).map(str::to_string) else { continue };
        if !seen_targets.insert(target.trim_start_matches('/').to_ascii_lowercase()) {
            continue;
        }
        let Ok(Some(sb)) = pkg.read_limited(&target, craft_pptx::MAX_XML_PART as u64) else { continue };
        let Ok(se) = craft_drawingml::xmlx::parse(&sb) else { continue };
        let i = imported;
        imported += 1;
        let Some(slide_arc) = pres.slides.get_mut(i) else { break };
        if need_ole && has_unpreviewed_ole_shapes(&slide_arc.shapes) {
            apply_ole_vml_previews(&mut pkg, &target, &se, pres, i);
        }
        // The media timing is applied before the Cameo marks: a recorded Cameo is a media
        // shape that the marks turn into a picture, and its timing values (the rewind of
        // `fill="remove"`, the narration) belong to the clip the marks copy into playback.
        let timing = se.child(craft_xml::Local("timing"));
        if let Some(timing) = timing
            && need_media
            && let Some(slide_arc) = pres.slides.get_mut(i)
            && has_media_shapes(&slide_arc.shapes)
        {
            apply_media_timing(timing, &mut std::sync::Arc::make_mut(slide_arc).shapes);
        }
        apply_cameo_marks(&mut pkg, &target, &se, pres, i);
        let laser = read_slide_laser(&sb);
        let Some(slide_arc) = pres.slides.get_mut(i) else { break };
        if let Some(trace) = laser {
            std::sync::Arc::make_mut(slide_arc).laser = Some(trace);
        }
        let Some(timing) = timing else { continue };
        if need_builds {
            let mut info = SlideTimingInfo::default();
            collect_timing_offsets(timing, 0, &mut info.offsets, 0);
            if let Some(bld_lst) = timing.child(craft_xml::Local("bldLst")) {
                for b in bld_lst.children(craft_xml::Local("bldP")) {
                    if b.attr_local("build").unwrap_or("") != "p"
                        && let Some(spid) = b.attr_local("spid").and_then(craft_xml::value::to_u32_lossy)
                    {
                        info.opt_out.insert(spid);
                    }
                }
            }
            fold_slide_paragraph_builds(std::sync::Arc::make_mut(slide_arc), &info);
        }
    }
}

/// What the slide XML says about one Cameo picture: its id, the kept `liveFeedProps` element, and
/// the parts a recording and an SVG placeholder live in (resolved to part names via the rels).
struct CameoMark {
    spid: u32,
    name: Option<String>,
    raw: String,
    recorded: Option<String>,
    svg: Option<String>,
}

fn cameo_shape_by_name(shapes: &[deckcraft_model::Shape], name: &str) -> Option<deckcraft_model::ShapeId> {
    fn collect(shapes: &[deckcraft_model::Shape], name: &str, out: &mut Vec<deckcraft_model::ShapeId>) {
        for shape in shapes {
            if shape.name == name {
                out.push(shape.id);
            }
            if let ShapeKind::Group { children, .. } = &shape.kind {
                collect(children, name, out);
            }
        }
    }
    let mut found = Vec::new();
    collect(shapes, name, &mut found);
    (found.len() == 1).then(|| found[0])
}

/// The part a relationship points at. [`craft_opc::Rel::target`] is already resolved against the
/// owning part's folder (and `%hh`-decoded), so it is a package part name, not a relative reference.
fn rel_part(rels: &craft_opc::Rels, rid: Option<&str>) -> Option<String> {
    let rid = rid?.trim();
    if rid.is_empty() {
        return None;
    }
    let rel = rels.by_id(rid)?;
    if rel.external {
        return None;
    }
    Some(craft_opc::normalize(&rel.target))
}

/// The kept Cameo feed must travel with the bindings from the picture down to the feed. Those
/// inner declarations take precedence over the slide root when the same prefix is rebound.
fn cameo_feed_xml(props: &craft_xml::El, inner_ns: &[(String, String)], outer_ns: &[(String, String)]) -> String {
    craft_drawingml::xmlx::keep_with(props, &[inner_ns, outer_ns], None)
}

fn cameo_marks(se: &craft_xml::El, rels: &craft_opc::Rels) -> Vec<CameoMark> {
    fn apply_ns(ns: &mut Vec<(String, String)>, el: &craft_xml::El) {
        for (k, v) in &el.attrs {
            if k == "xmlns" || k.starts_with("xmlns:") {
                if let Some(existing) = ns.iter_mut().find(|(name, _)| name == k) {
                    existing.1 = v.clone();
                } else {
                    ns.push((k.clone(), v.clone()));
                }
            }
        }
    }
    fn walk(el: &craft_xml::El, rels: &craft_opc::Rels, outer_ns: &[(String, String)], out: &mut Vec<CameoMark>, group_depth: usize) {
        if group_depth > 32 || out.len() >= 10_000 {
            return;
        }
        if el.is(craft_xml::Local("pic")) {
            let nvp = el.child(craft_xml::Local("nvPicPr"));
            if let Some((props, inner_ns)) = crate::cameo::live_feed_props(Some(el))
                && let Some(spid) = nvp.and_then(|n| n.child(craft_xml::Local("cNvPr"))).and_then(|c| c.attr_u32("id"))
            {
                let nvpr = nvp.and_then(|n| n.child(craft_xml::Local("nvPr")));
                let recorded = nvpr
                    .and_then(|n| n.child(craft_xml::Local("extLst")))
                    .and_then(|x| x.find(craft_xml::Local("media")))
                    .and_then(|m| m.attr("r:embed"))
                    .or_else(|| nvpr.and_then(|n| n.child(craft_xml::Local("videoFile"))).and_then(|f| f.attr("r:link")))
                    .and_then(|rid| rel_part(rels, Some(rid)));
                let svg = el
                    .child(craft_xml::Local("blipFill"))
                    .and_then(|bf| bf.child(craft_xml::Local("blip")))
                    .and_then(|b| b.child(craft_xml::Local("extLst")))
                    .and_then(|x| x.find(craft_xml::Local("svgBlip")))
                    .and_then(|bl| {
                        const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
                        fn collect(el: &craft_xml::El, bindings: &mut std::collections::HashMap<String, String>) {
                            for (k, v) in &el.attrs {
                                if let Some(p) = k.strip_prefix("xmlns:") {
                                    bindings.insert(p.to_string(), v.clone());
                                }
                            }
                            for c in el.elements() {
                                if c.is(craft_xml::Local("svgBlip")) || c.find(craft_xml::Local("svgBlip")).is_some() {
                                    collect(c, bindings);
                                }
                            }
                        }
                        let mut bindings: std::collections::HashMap<String, String> =
                            outer_ns.iter().filter_map(|(k, v)| k.strip_prefix("xmlns:").map(|p| (p.to_string(), v.clone()))).collect();
                        collect(el, &mut bindings);
                        let rid = bindings
                            .iter()
                            .filter(|(_, ns)| ns.as_str() == REL_NS)
                            .find_map(|(p, _)| bl.attr(&format!("{p}:embed")))
                            .or_else(|| bl.attr("r:embed"));
                        rid.and_then(|rid| rel_part(rels, Some(rid)))
                    });
                let name = nvp.and_then(|n| n.child(craft_xml::Local("cNvPr"))).and_then(|c| c.attr("name")).map(str::to_owned);
                out.push(CameoMark { spid, name, raw: cameo_feed_xml(&props, &inner_ns, outer_ns), recorded, svg });
            }
        }
        let mut child_ns = outer_ns.to_vec();
        apply_ns(&mut child_ns, el);
        let child_group_depth = group_depth + usize::from(el.is(craft_xml::Local("grpSp")));
        for child in el.elements() {
            walk(child, rels, &child_ns, out, child_group_depth);
        }
    }
    let mut out = Vec::new();
    walk(se, rels, &[], &mut out, 0);
    out
}

fn media_by_part(pres: &Presentation, part: &str) -> Option<deckcraft_model::MediaId> {
    let file = part.rsplit('/').next().unwrap_or(part);
    pres.media.iter().find(|m| m.name == file && m.link.is_none()).map(|m| m.id)
}

/// The raster camera placeholder, registered once per import and reused by content (an imported
/// deck may hold an unrelated `cameo-poster.png`).
fn ensure_cameo_poster(pres: &mut Presentation) -> Option<deckcraft_model::MediaId> {
    use std::sync::Arc;
    let data = Arc::new(crate::cameo::cameo_poster());
    if let Some(m) = pres.media.iter().find(|m| m.content_type == "image/png" && m.data == data) {
        return Some(m.id);
    }
    let id = deckcraft_model::MediaId(pres.alloc_id()?);
    pres.media.push(deckcraft_model::MediaItem { id, name: "cameo-poster.png".into(), content_type: "image/png".into(), data, link: None });
    Some(id)
}

/// An SVG placeholder the shared importer could not read (PowerPoint embeds it as `asvg:svgBlip`
/// with no `r:embed` on the blip): register the part as image media, bounded like any XML part.
fn register_svg(pkg: &mut craft_opc::LazyPackage, pres: &mut Presentation, part: &str) -> Option<deckcraft_model::MediaId> {
    if !part.to_ascii_lowercase().ends_with(".svg") {
        return media_by_part(pres, part);
    }
    let Ok(Some(bytes)) = pkg.read_limited(part, craft_pptx::MAX_XML_PART as u64) else {
        return None;
    };
    if let Some(item) = pres.media.iter().find(|m| m.link.is_none() && m.content_type == "image/svg+xml" && m.data.as_ref() == bytes.as_slice()) {
        return Some(item.id);
    }
    let id = deckcraft_model::MediaId(pres.alloc_id()?);
    pres.media.push(deckcraft_model::MediaItem {
        id,
        name: part.rsplit('/').next().unwrap_or(part).to_string(),
        content_type: "image/svg+xml".into(),
        data: std::sync::Arc::new(bytes),
        link: None,
    });
    Some(id)
}

/// Does this time node wait for a click? Every condition in its start list must: a list that also
/// names `onBegin` (or a zero delay) starts on its own.
fn starts_on_click(e: &craft_xml::El) -> bool {
    let Some(conds) = e.child(craft_xml::Local("stCondLst")) else { return false };
    let conds: Vec<craft_xml::El> = conds.elements().filter(|c| c.is(craft_xml::Local("cond"))).cloned().collect();
    !conds.is_empty() && conds.iter().all(|c| c.attr("delay").is_some_and(|d| d.trim() == "indefinite") || c.attr("evt") == Some("onClick"))
}

/// A time node that only waits: every alternative in its start list is a click or a measured
/// delay. One immediate alternative (`delay="0"`, `onBegin`) makes it part of the slide's entry.
fn starts_late(e: &craft_xml::El) -> bool {
    e.child(craft_xml::Local("stCondLst")).is_some_and(defers_start)
}

/// Shapes a slide-entry media call starts (`p:cmd type="call" cmd="playFrom(0.0)"`), which is how
/// PowerPoint writes an automatic video. A call inside a click step is not the slide's entry.
fn entry_media_calls(e: &craft_xml::El, out: &mut std::collections::HashSet<u32>, click: bool, depth: usize) {
    entry_media_calls_with(e, out, click, depth, None);
}

fn entry_media_calls_with(e: &craft_xml::El, out: &mut std::collections::HashSet<u32>, click: bool, depth: usize, main_seq: Option<u32>) {
    if depth > 64 || out.len() >= 10_000 {
        return;
    }
    let mut click = click;
    let mut main_seq = main_seq;
    if e.is(craft_xml::Local("cTn")) {
        if e.attr("nodeType") == Some("mainSeq") && !click {
            main_seq = e.attr("id").and_then(craft_xml::value::to_u32_lossy);
        }
        if let Some(st) = e.child(craft_xml::Local("stCondLst"))
            && !(main_seq.is_some_and(|id| is_main_seq_auto(st, Some(id))) && !starts_on_click(e))
            && defers_start(st)
        {
            click = true;
        }
    }
    if e.is(craft_xml::Local("cmd"))
        && !click
        && !e
            .path(&[craft_xml::Local("cBhvr"), craft_xml::Local("cTn"), craft_xml::Local("stCondLst")])
            .is_some_and(|st| !main_seq.is_some_and(|id| is_main_seq_auto(st, Some(id))) && defers_start(st))
        && e.attr("cmd").is_some_and(|c| c.trim().starts_with("playFrom"))
        && let Some(spid) =
            e.path(&[craft_xml::Local("cBhvr"), craft_xml::Local("tgtEl"), craft_xml::Local("spTgt")]).and_then(|t| t.attr_u32("spid"))
    {
        out.insert(spid);
    }
    for c in e.elements() {
        entry_media_calls_with(c, out, click, depth + 1, main_seq);
    }
}

/// The `p:video`/`p:audio` node targeting `spid`, with whether an enclosing time node waits for a
/// click.
fn media_node_for(e: &craft_xml::El, click: bool, spid: u32, depth: usize) -> Option<(&craft_xml::El, bool)> {
    if depth > 64 {
        return None;
    }
    let click = click || starts_on_click(e) || starts_late(e);
    if e.is(craft_xml::Local("video")) || e.is(craft_xml::Local("audio")) {
        // The target sits under the media node: `<p:video><p:cMediaNode><p:tgtEl><p:spTgt spid=…>`.
        let hit = e
            .child(craft_xml::Local("cMediaNode"))
            .and_then(|m| m.path(&[craft_xml::Local("tgtEl"), craft_xml::Local("spTgt")]))
            .or_else(|| e.path(&[craft_xml::Local("tgtEl"), craft_xml::Local("spTgt")]))
            .and_then(|t| t.attr_u32("spid"))
            == Some(spid);
        if hit {
            return Some((e, click));
        }
    }
    e.elements().find_map(|c| media_node_for(c, click, spid, depth + 1))
}

/// Read the Cameo markers out of a slide's XML back into the model the shared importer produced:
/// a recorded clip arrives as a media shape (PowerPoint's own form) or as a picture whose video
/// the importer ignored; both become `ShapeKind::Picture` with a [`deckcraft_model::Cameo`], so
/// cropping, formatting and the show's click behaviour keep working.
fn apply_cameo_marks(pkg: &mut craft_opc::LazyPackage, slide_path: &str, se: &craft_xml::El, pres: &mut Presentation, slide_idx: usize) {
    let Ok(rels) = pkg.rels(slide_path) else { return };
    let marks = cameo_marks(se, &rels);
    if marks.is_empty() {
        return;
    }
    let timing = se.child(craft_xml::Local("timing"));
    let mut started = std::collections::HashSet::new();
    if let Some(timing) = timing {
        entry_media_calls(timing, &mut started, false, 0);
    }
    let mut poster: Option<deckcraft_model::MediaId> = None;
    let mut svg_parts: std::collections::HashMap<String, deckcraft_model::MediaId> = std::collections::HashMap::new();
    for mark in marks {
        let mark_id = deckcraft_model::ShapeId(mark.spid);
        let id = if pres.slides.get(slide_idx).and_then(|sl| sl.shape(mark_id)).is_some() {
            mark_id
        } else {
            mark.name.as_deref().and_then(|name| pres.slides.get(slide_idx).and_then(|sl| cameo_shape_by_name(&sl.shapes, name))).unwrap_or(mark_id)
        };
        // Resolve every media id before the mutable shape pass below borrows the document.
        let recorded = mark.recorded.as_deref().and_then(|part| media_by_part(pres, part));
        let svg = mark.svg.as_deref().and_then(|part| {
            if let Some(id) = svg_parts.get(part) {
                return Some(*id);
            }
            let id = register_svg(pkg, pres, part)?;
            svg_parts.insert(part.to_string(), id);
            Some(id)
        });
        let needs_poster = match pres.slides.get(slide_idx).and_then(|sl| sl.shape(id)) {
            Some(sh) => match &sh.kind {
                ShapeKind::Media(clip) => clip.poster.is_none(),
                ShapeKind::Picture { .. } => false,
                _ => true,
            },
            None => continue,
        };
        if needs_poster && poster.is_none() {
            poster = ensure_cameo_poster(pres);
        }
        let Some(slide_arc) = pres.slides.get_mut(slide_idx) else { break };
        let Some(shape) = std::sync::Arc::make_mut(slide_arc).shape_mut(id) else { continue };
        let stored_clip = shape
            .tags
            .iter()
            .position(|(name, _)| name == "deckcraft.cameo.clip")
            .map(|at| shape.tags.remove(at).1)
            .and_then(|value| serde_json::from_str::<deckcraft_model::MediaClip>(&value).ok());
        let mut recorded = recorded;
        let mut playback = stored_clip;
        // Built as a value so the shape's kind is free to be replaced afterwards.
        let new_kind = match &shape.kind {
            // The recording as a media shape: its blipFill poster (or a fallback for a file whose
            // poster part is gone) becomes the picture's fill.
            ShapeKind::Media(clip) => {
                let media = clip.poster.or(svg).or(poster);
                let Some(media) = media else { continue };
                recorded = Some(clip.media);
                playback = Some(clip.clone());
                // The pinned importer keeps only the poster media id and crop, so formatting
                // defaults here; the slide XML is not re-read during export.
                let (alpha, adjust, upright, mode) = (
                    None,
                    deckcraft_model::style::PictureAdjust {
                        brightness: 0.0,
                        contrast: 0.0,
                        saturation: None,
                        grayscale: false,
                        duotone: None,
                        clear_color: None,
                        sharpen: 0.0,
                        bilevel: None,
                        alpha_inv: false,
                    },
                    false,
                    deckcraft_model::style::PictureMode::Stretch { fill_rect: [0.0; 4] },
                );
                let fill_mode = match mode {
                    deckcraft_model::style::PictureMode::Stretch { fill_rect } => deckcraft_model::style::PictureMode::Stretch { fill_rect },
                    deckcraft_model::style::PictureMode::Tile { tx, ty, sx, sy, flip, align } => {
                        deckcraft_model::style::PictureMode::Tile { tx, ty, sx, sy, flip, align }
                    }
                };
                Some(ShapeKind::Picture {
                    fill: deckcraft_model::style::PictureFill {
                        media,
                        crop: clip.crop,
                        mode: fill_mode,
                        alpha,
                        adjust,
                        upright,
                        ..Default::default()
                    },
                })
            }
            ShapeKind::Picture { .. } => None,
            // A picture the importer could not fill (an `asvg:svgBlip`-only placeholder, or a
            // stripped poster): keep it a picture, with the SVG art or the raster fallback.
            _ => svg.or(poster).map(|media| ShapeKind::Picture { fill: deckcraft_model::style::PictureFill { media, ..Default::default() } }),
        };
        if let Some(kind) = new_kind {
            shape.kind = kind;
        }
        let c = shape.cameo.get_or_insert_with(deckcraft_model::Cameo::default);
        c.raw = Some(mark.raw);
        c.playback = playback;
        if let Some(rec) = recorded {
            c.live = false;
            c.recorded = Some(rec);
            if let Some(timing) = timing
                && let Some((node, click)) = media_node_for(timing, false, mark.spid, 0)
            {
                {
                    let cm = node.child(craft_xml::Local("cMediaNode"));
                    // It autoplays only when its own condition starts at slide entry and no
                    // enclosing step waits for a click or delay; a referenced or delayed condition
                    // defers the start even with delay="0".
                    let conds = cm.and_then(|m| m.path(&[craft_xml::Local("cTn"), craft_xml::Local("stCondLst")]));
                    let own = conds.is_some_and(|conds| {
                        !defers_start(conds)
                            && conds.children(craft_xml::Local("cond")).any(|cond| {
                                cond.attr("delay") == Some("0")
                                    && cond.attr("evt") != Some("onClick")
                                    && cond.attr("evt").is_none_or(|evt| evt == "onBegin")
                            })
                    });
                    c.autoplay = (own && !click) || started.contains(&mark.spid);
                    c.duration_ms = cm.and_then(|m| m.child(craft_xml::Local("cTn"))).and_then(|t| t.attr_u32("dur")).filter(|ms| *ms > 0);
                    c.volume = match cm {
                        Some(m) if m.attr_bool("mute") == Some(true) => Some(0.0),
                        Some(m) => m.attr_f64("vol").map(|v| (v / 100_000.0).clamp(0.0, 1.0)),
                        None => None,
                    };
                }
            }
        } else {
            c.live = true;
        }
    }
}

fn span_ms(a: &deckcraft_model::anim::Animation) -> u32 {
    let iterations = if a.repeat == u32::MAX || a.repeat <= 1 { 1 } else { a.repeat.min(1_000) };
    a.duration_ms.saturating_mul(if a.auto_reverse { 2 } else { 1 }).saturating_mul(iterations)
}

fn flat_starts(anims: &[&deckcraft_model::anim::Animation]) -> Vec<u32> {
    let (mut begin, mut end) = (0u32, 0u32);
    anims
        .iter()
        .map(|a| {
            if a.start == deckcraft_model::anim::AnimStart::AfterPrevious {
                begin = end;
            }
            let start = begin.saturating_add(a.delay_ms);
            end = end.max(start.saturating_add(span_ms(a)));
            start
        })
        .collect()
}

fn plays_as_build(effects: &[&deckcraft_model::anim::Animation], offsets: &[u32], text: &deckcraft_model::text::TextBody) -> bool {
    use deckcraft_model::anim::{AnimStart, Animation, BuildRole, build_filled, paragraph_build_roles};
    let Some(first) = effects.first() else { return false };
    let off0 = offsets.first().copied().unwrap_or(0);
    let flat = flat_starts(effects);
    let parent_starts_match = offsets
        .iter()
        .zip(effects.iter())
        .zip(flat.iter())
        .all(|((&off, a), &ft)| off == off0 || off.saturating_add(a.delay_ms) == off0.saturating_add(ft));
    if !parent_starts_match || (first.start != AnimStart::OnClick && (span_ms(first) != 500 || first.delay_ms != 0 || off0 != 0)) {
        return false;
    }
    let roles = paragraph_build_roles(text);
    let expected = roles.iter().enumerate().filter(|(i, r)| match r {
        BuildRole::Top => true,
        BuildRole::Member(_) => text.paragraphs.get(*i).is_some_and(build_filled),
        BuildRole::Unowned => false,
    });
    let settings = |a: &Animation| Animation { start: AnimStart::OnClick, paragraph: None, ..a.clone() };
    let base = settings(first);
    let mut matched = 0;
    for (k, (i, role)) in expected.enumerate() {
        let Some(a) = effects.get(k) else { return false };
        let start_ok = match role {
            BuildRole::Top if k == 0 => true,
            BuildRole::Top if first.start == AnimStart::OnClick => a.start == AnimStart::OnClick,
            BuildRole::Top => a.start == AnimStart::AfterPrevious,
            _ => a.start == AnimStart::WithPrevious,
        };
        if a.paragraph != u32::try_from(i).ok() || !start_ok || settings(a) != base {
            return false;
        }
        matched = k + 1;
    }
    matched == effects.len()
}

fn fold_slide_paragraph_builds(slide: &mut deckcraft_model::Slide, info: &SlideTimingInfo) {
    use deckcraft_model::anim::{Animation, TextBuild};
    let same = |x: &Animation, y: &Animation| {
        x.paragraph.is_some()
            && y.paragraph.is_some()
            && x.text_build == TextBuild::AsOne
            && y.text_build == TextBuild::AsOne
            && x.shape == y.shape
            && x.trigger == y.trigger
            && !info.opt_out.contains(&x.shape.0)
    };
    let mut folded = Vec::with_capacity(slide.animations.len());
    for run in slide.animations.chunk_by(same) {
        let effects: Vec<&Animation> = run.iter().collect();
        let offsets: Vec<u32> = run.iter().map(|a| a.paragraph.and_then(|p| info.offsets.get(&(a.shape.0, p)).copied()).unwrap_or(0)).collect();
        let text = effects.first().and_then(|a| deckcraft_model::find_shape(&slide.shapes, a.shape)).and_then(|s| s.text.as_ref());
        if run.len() > 1
            && let (Some(first), Some(text)) = (effects.first(), text)
            && !info.opt_out.contains(&first.shape.0)
            && plays_as_build(&effects, &offsets, text)
        {
            folded.push(Animation { text_build: TextBuild::ByParagraph, paragraph: None, ..(*first).clone() });
        } else {
            folded.extend(run.iter().cloned());
        }
    }
    slide.animations = folded;
}

/// Read a `.pptx` / `.potx` / `.ppsx` package.
pub fn import(bytes: &[u8]) -> Result<Presentation, PptxError> {
    preflight_slides(bytes)?;
    let mut pres = craft_pptx::import(bytes, &DeckDefaults).map(convert::pres_from_craft)?;
    post_import_timing(bytes, &mut pres);
    Ok(pres)
}

/// [`import`], plus the part names of slides the file lists but that couldn't be read and were
/// left out.
/// Files with more than 10,000 slide-list entries return [`PptxError::Unsupported`] instead of a truncated presentation.
pub fn import_checked(bytes: &[u8]) -> Result<(Presentation, Vec<String>), PptxError> {
    let (p, lost, _) = import_report(bytes)?;
    Ok((p, lost))
}

/// [`import_checked`], plus warnings for content cut to fit a limit (a table past the cell cap
/// keeps its leading rows); the file still opens.
pub fn import_report(bytes: &[u8]) -> Result<(Presentation, Vec<String>, Vec<String>), PptxError> {
    let mut missing = preflight_slides(bytes)?;
    let (p, lost, warnings) = craft_pptx::import_report(bytes, &DeckDefaults)?;
    missing.extend(lost);
    let mut pres = convert::pres_from_craft(p);
    post_import_timing(bytes, &mut pres);
    Ok((pres, missing, warnings))
}

/// [`import`] with a lower presentation-wide chart point budget, so tests reach the over-budget
/// path without a multi-million-point chart.
#[doc(hidden)]
pub fn import_with_chart_budget(bytes: &[u8], points: usize) -> Result<Presentation, PptxError> {
    preflight_slides(bytes)?;
    let mut pres = craft_pptx::import_with_chart_budget(bytes, &DeckDefaults, points).map(convert::pres_from_craft)?;
    post_import_timing(bytes, &mut pres);
    Ok(pres)
}

/// Read the theme of a `.thmx` file, or of a `.pptx` / `.potx`'s first master, with its media.
pub fn import_theme(bytes: &[u8]) -> Result<(deckcraft_model::theme::Theme, Vec<deckcraft_model::MediaItem>), PptxError> {
    let (theme, media) = craft_pptx::import_theme(bytes)?;
    Ok((convert::theme_from_craft(theme), media.into_iter().map(convert::media_item_from_craft).collect()))
}

fn shapes_have_over_cap_table(shapes: &[Shape]) -> bool {
    shapes.iter().any(|s| match &s.kind {
        ShapeKind::Table(t) => t.over_cap(),
        ShapeKind::Group { children, .. } => shapes_have_over_cap_table(children),
        _ => false,
    })
}

fn check_table_caps(p: &Presentation) -> Result<(), PptxError> {
    let over = p.slides.iter().any(|s| shapes_have_over_cap_table(&s.shapes))
        || p.masters.iter().any(|m| shapes_have_over_cap_table(&m.shapes) || m.layouts.iter().any(|l| shapes_have_over_cap_table(&l.shapes)))
        || p.notes_master.as_ref().is_some_and(|m| shapes_have_over_cap_table(&m.shapes))
        || p.handout_master.as_ref().is_some_and(|m| shapes_have_over_cap_table(&m.shapes));
    if over {
        return Err(PptxError::Unsupported(format!(
            "a table has more than {} cells; export refused rather than drop rows",
            deckcraft_model::table::MAX_CELLS
        )));
    }
    Ok(())
}

fn media_needs_timing(clip: &deckcraft_model::MediaClip) -> bool {
    clip.autoplay
        || (clip.volume - 1.0).abs() > 1e-6
        || clip.hide_while_not_playing
        || clip.loop_play
        || clip.rewind
        || clip.play_across_slides
        || (clip.video && clip.full_screen)
        || clip.narration
}

fn assign_spids<'a>(shapes: &'a [Shape], mut visit: impl FnMut(u32, &'a Shape)) {
    let mut used = std::collections::HashSet::new();
    let mut max = 1u32;
    deckcraft_model::walk(shapes, &mut |s, _| {
        if s.id.0 >= 2 && s.id.0 < i32::MAX as u32 {
            max = max.max(s.id.0);
        }
    });
    let mut next = max;
    deckcraft_model::walk(shapes, &mut |s, _| {
        let spid = if s.id.0 >= 2 && s.id.0 < i32::MAX as u32 && !used.contains(&s.id.0) {
            s.id.0
        } else {
            next = next.saturating_add(1);
            next
        };
        used.insert(spid);
        visit(spid, s);
    });
}

fn collect_export_media(shapes: &[Shape]) -> Vec<(u32, &deckcraft_model::MediaClip)> {
    let mut media = Vec::new();
    assign_spids(shapes, |spid, s| {
        if let ShapeKind::Media(clip) = &s.kind
            && media_needs_timing(clip)
        {
            media.push((spid, clip));
        }
    });
    media
}

fn collect_grp_fill_pic_spids(shapes: &[Shape]) -> std::collections::HashSet<u32> {
    let mut spids = std::collections::HashSet::new();
    assign_spids(shapes, |spid, s| {
        if s.fill == Some(deckcraft_model::style::Fill::Group)
            && matches!(s.kind, ShapeKind::Picture { .. } | ShapeKind::Opaque { preview: Some(_), .. })
        {
            spids.insert(spid);
        }
    });
    spids
}

fn write_media_node(w: &mut craft_xml::Writer, id: &mut u32, spid: u32, clip: &deckcraft_model::MediaClip) {
    let tag = if clip.video { "p:video" } else { "p:audio" };
    let mut t = w.tag(tag);
    if clip.video && clip.full_screen {
        t = t.attr("fullScrn", "1");
    }
    if clip.narration && !clip.video {
        t = t.attr("isNarration", "1");
    }
    t.open();
    let vol = (clip.volume.clamp(0.0, 1.0) * 100_000.0).round() as u32;
    let mut cm = w.tag("p:cMediaNode").attr("vol", vol);
    if clip.volume <= 1e-6 {
        cm = cm.attr("mute", "1");
    }
    if clip.hide_while_not_playing {
        cm = cm.attr("showWhenStopped", "0");
    }
    if clip.play_across_slides {
        cm = cm.attr("numSld", "999");
    }
    cm.open();
    *id = id.saturating_add(1);
    let mut ctn = w.tag("p:cTn").attr("id", *id).attr("fill", if clip.rewind { "remove" } else { "hold" }).attr("display", "0");
    if clip.loop_play {
        ctn = ctn.attr("repeatCount", "indefinite");
    }
    ctn.open();
    w.open("p:stCondLst", &[]);
    w.tag("p:cond").attr("delay", if clip.autoplay { "0" } else { "indefinite" }).empty();
    w.close();
    w.close();
    w.open("p:tgtEl", &[]);
    w.tag("p:spTgt").attr("spid", spid).empty();
    w.close();
    w.close();
    w.close();
}

fn max_ctn_id(e: &craft_xml::El, max_id: &mut u32, depth: usize) {
    if depth > 64 {
        return;
    }
    if e.is(craft_xml::Local("cTn"))
        && let Some(id) = e.attr_local("id").and_then(craft_xml::value::to_u32_lossy)
    {
        *max_id = (*max_id).max(id);
    }
    for c in e.elements() {
        max_ctn_id(c, max_id, depth + 1);
    }
}

fn patch_slide_media_timing(xml_bytes: &[u8], media: &[(u32, &deckcraft_model::MediaClip)]) -> Vec<u8> {
    let Ok(mut xml) = String::from_utf8(xml_bytes.to_vec()) else {
        return xml_bytes.to_vec();
    };
    let mut next_id = 1u32;
    if let Ok(el) = craft_drawingml::xmlx::parse(xml_bytes) {
        max_ctn_id(&el, &mut next_id, 0);
    }
    let mut w = craft_xml::Writer::new();
    for &(spid, clip) in media {
        write_media_node(&mut w, &mut next_id, spid, clip);
    }
    let nodes = w.finish();
    if let Some(tn_end) = xml.rfind("</p:tnLst>")
        && let Some(pos) = xml[..tn_end].rfind("</p:childTnLst>")
    {
        xml.insert_str(pos, &nodes);
    } else if let Some(pos) = xml.rfind("</p:sld>") {
        let timing = format!(
            r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst>{nodes}</p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>"#
        );
        xml.insert_str(pos, &timing);
    }
    xml.into_bytes()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShapeOwner {
    Sp,
    CxnSp,
    Pic,
}

/// Returns the owning shape kind and closing-tag byte offset for a `<p:cNvPr id="…">` at
/// `start..after`, or `None` if it belongs to a non-shape container (`<p:grpSp>`,
/// `<p:graphicFrame>`) or would cross into another shape.
fn owning_shape_end(xml: &str, start: usize, after: usize) -> Option<(ShapeOwner, usize)> {
    let before = &xml[..start];
    let (nv_pos, owner) = [(ShapeOwner::Sp, "<p:nvSpPr>"), (ShapeOwner::CxnSp, "<p:nvCxnSpPr>"), (ShapeOwner::Pic, "<p:nvPicPr>")]
        .into_iter()
        .filter_map(|(owner, tag)| before.rfind(tag).map(|pos| (pos, owner)))
        .max_by_key(|(pos, _)| *pos)?;
    let between = &before[nv_pos..];
    if ["<p:nvGrpSpPr>", "<p:nvGraphicFramePr>", "</p:nvSpPr>", "</p:nvCxnSpPr>", "</p:nvPicPr>"].iter().any(|t| between.contains(t)) {
        return None;
    }
    let close_tag = match owner {
        ShapeOwner::Sp => "</p:sp>",
        ShapeOwner::CxnSp => "</p:cxnSp>",
        ShapeOwner::Pic => "</p:pic>",
    };
    let end_rel = xml[after..].find(close_tag)?;
    let span = &xml[after..after + end_rel];
    if ["<p:sp>", "<p:sp ", "<p:cxnSp>", "<p:cxnSp ", "<p:pic>", "<p:pic ", "<p:grpSp>", "<p:grpSp ", "<p:graphicFrame>", "<p:graphicFrame "]
        .iter()
        .any(|t| span.contains(t))
    {
        return None;
    }
    Some((owner, after + end_rel))
}

fn patch_pic_grp_fill(xml_bytes: &[u8], spids: &std::collections::HashSet<u32>) -> Vec<u8> {
    let Ok(mut xml) = String::from_utf8(xml_bytes.to_vec()) else {
        return xml_bytes.to_vec();
    };
    for &spid in spids {
        let needle = format!(r#"<p:cNvPr id="{spid}""#);
        let mut search_from = 0;
        while let Some(rel) = xml[search_from..].find(&needle) {
            let start = search_from + rel;
            let after = start + needle.len();
            let boundary_ok = xml.as_bytes().get(after).is_some_and(|b| matches!(b, b' ' | b'/' | b'>'));
            if boundary_ok
                && let Some((ShapeOwner::Pic, pic_end)) = owning_shape_end(&xml, start, after)
                && let Some(sp_pr_rel) = xml[after..pic_end].find("<p:spPr>")
            {
                let sp_pr_start = after + sp_pr_rel + "<p:spPr>".len();
                if let Some(sp_pr_end_rel) = xml[sp_pr_start..pic_end].find("</p:spPr>") {
                    let sp_pr_end = sp_pr_start + sp_pr_end_rel;
                    let inner = &xml[sp_pr_start..sp_pr_end];
                    if !inner.contains("<a:grpFill") {
                        let insert_rel = ["<a:ln", "<a:effectLst", "<a:effectDag", "<a:scene3d", "<a:sp3d", "<a:extLst"]
                            .iter()
                            .filter_map(|tag| inner.find(tag))
                            .min()
                            .unwrap_or(sp_pr_end_rel);
                        xml.insert_str(sp_pr_start + insert_rel, "<a:grpFill/>");
                    }
                    break;
                }
            }
            search_from = after;
        }
    }
    xml.into_bytes()
}

/// One Cameo the export must mark on a slide, keyed by the shape id the writer assigned.
struct CameoOut {
    spid: u32,
    /// The built `a:extLst` (liveFeedProps) fragment, kept feed or plain.
    feed: String,
    recorded: Option<deckcraft_model::MediaId>,
    /// The clip the Cameo retained on import: its trim, fades and bookmarks belong in `p14:media`.
    playback: Option<deckcraft_model::MediaClip>,
    autoplay: bool,
    dur: Option<u32>,
    vol: Option<f64>,
    /// A clip that waits for a click gets the shape's PlayMedia action.
    click_wait: bool,
    /// The fill is an embedded SVG placeholder: PowerPoint keeps it as `asvg:svgBlip`.
    svg_fill: bool,
}

fn is_svg_item(m: &deckcraft_model::MediaItem) -> bool {
    m.content_type == "image/svg+xml" || m.name.to_ascii_lowercase().ends_with(".svg")
}

fn collect_export_cameos(p: &Presentation, shapes: &[Shape]) -> Vec<CameoOut> {
    let mut out = Vec::new();
    assign_spids(shapes, |spid, sh| {
        let Some(c) = &sh.cameo else { return };
        let (svg_fill, recorded) = match &sh.kind {
            ShapeKind::Picture { fill } => {
                let svg = p.media(fill.media).is_some_and(|m| is_svg_item(m) && !(m.data.is_empty() && m.link.is_some()));
                (svg, c.recorded)
            }
            _ => (false, c.recorded),
        };
        out.push(CameoOut {
            spid,
            feed: crate::cameo::feed_ext(c.raw.as_deref()),
            recorded,
            playback: c.playback.clone(),
            autoplay: c.autoplay,
            dur: c.duration_ms,
            vol: c.volume,
            click_wait: c.recorded.is_some() && !c.autoplay,
            svg_fill,
        });
    });
    out
}

/// Package-level state the Cameo patches share: media item names to part names, new parts, and
/// the (once-patched) content types.
struct CameoPkg<'a> {
    pres: &'a Presentation,
    names: Vec<String>,
    by_id: std::collections::HashMap<u32, String>,
    extra: Vec<(String, Vec<u8>)>,
    ct: String,
    ct_dirty: bool,
}

/// The `ppt/media/mediaN.ext` part holding a recording, added once per media item; if the writer
/// left its extension undeclared it gets a `Default`, and if the extension already has a `Default`
/// for another type (a `*.png`-named recording) the part gets an `Override` instead.
fn cameo_media_part(cp: &mut CameoPkg<'_>, id: deckcraft_model::MediaId) -> Option<String> {
    if let Some(part) = cp.by_id.get(&id.0) {
        return Some(part.clone());
    }
    let item = cp.pres.media(id)?;
    let stem = item.name.rfind('.').filter(|i| *i + 1 < item.name.len());
    let ext = match stem {
        Some(i) if item.name[i + 1..].len() <= 5 && item.name[i + 1..].chars().all(|c| c.is_ascii_alphanumeric()) => {
            item.name[i + 1..].to_ascii_lowercase()
        }
        _ => match item.content_type.as_str() {
            "video/mp4" | "audio/mp4" | "audio/x-m4a" => "mp4",
            "video/quicktime" => "mov",
            _ => "bin",
        }
        .to_string(),
    };
    let mut n = 1u32;
    for name in &cp.names {
        if let Some(rest) = name.strip_prefix("ppt/media/media") {
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if let Ok(k) = digits.parse::<u32>() {
                n = n.max(k + 1);
            }
        }
    }
    let target_ext = if ext == "bin" { "mp4".to_string() } else { ext.clone() };
    let part = format!("ppt/media/media{n}.{target_ext}");
    cp.extra.push((part.clone(), item.data.to_vec()));
    cp.names.push(part.clone());
    cp.by_id.insert(id.0, part.clone());
    if !cp.ct.is_empty() {
        let ctype = if item.content_type.is_empty() { "video/mp4".to_string() } else { item.content_type.clone() };
        let ctype = ctype.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;");
        if let Some(pos) = cp.ct.rfind("</Types>") {
            if cp.ct.contains(&format!("Extension=\"{target_ext}\"")) {
                // The extension's `Default` names another type (a recording part named `.png`
                // inherits the poster's `image/png`); an `Override` for this part wins.
                cp.ct.insert_str(pos, &format!("<Override PartName=\"/{part}\" ContentType=\"{ctype}\"/>"));
            } else {
                cp.ct.insert_str(pos, &format!("<Default Extension=\"{target_ext}\" ContentType=\"{ctype}\"/>"));
            }
            cp.ct_dirty = true;
        }
    }
    Some(part)
}

/// The next free `rIdN` in a rels part.
fn next_rid(rels: &str, taken: &mut Vec<u32>) -> u32 {
    let mut max = taken.iter().copied().chain(rels_match_ids(rels)).max().unwrap_or(0);
    max += 1;
    taken.push(max);
    max
}

fn rels_match_ids(rels: &str) -> impl Iterator<Item = u32> + '_ {
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        let rel = rels[pos..].find("Id=\"rId")?;
        let start = pos + rel + "Id=\"rId".len();
        let end = rels[start..].find('"')?;
        pos = start + end;
        rels[start..start + end].parse::<u32>().ok()
    })
}

/// Mark a slide's Cameo pictures in the exported XML: the `liveFeedProps` extension, the recorded
/// clip's video and media relationships (and its part), the SVG placeholder blip form, the
/// PlayMedia click, and the `p:video` timing nodes. Shapes the writer itself dropped (past its
/// depth cap) are absent and get no timing either.
fn patch_slide_cameo(xml_bytes: &[u8], cameos: &[CameoOut], rels: &mut String, cp: &mut CameoPkg<'_>) -> Vec<u8> {
    let Ok(mut xml) = String::from_utf8(xml_bytes.to_vec()) else {
        return xml_bytes.to_vec();
    };
    let mut next_id = 1u32;
    if let Ok(el) = craft_drawingml::xmlx::parse(xml.as_bytes()) {
        max_ctn_id(&el, &mut next_id, 0);
    }
    let mut taken: Vec<u32> = Vec::new();
    let mut nodes = craft_xml::Writer::new();
    for cam in cameos {
        let needle = format!(r#"<p:cNvPr id="{}""#, cam.spid);
        // Every insertion below shifts offsets: re-locate the anchor and the picture's end before
        // each edit rather than reusing stale positions.
        let locate = |xml: &str| -> Option<(usize, usize, usize)> {
            let anchor = xml.find(&needle)?;
            let after = anchor + needle.len();
            let (_, pic_end) = owning_shape_end(xml, anchor, after)?;
            Some((anchor, after, pic_end))
        };
        if cam.click_wait {
            let Some((anchor, _, pic_end)) = locate(&xml) else { continue };
            // Replace any existing click hyperlink with the PlayMedia action.
            if let Some(pos) = xml[anchor..pic_end].find("<a:hlinkClick") {
                let start = anchor + pos;
                let rest = &xml[start..pic_end];
                let end = if let Some(close) = rest.find("</a:hlinkClick>") {
                    start + close + "</a:hlinkClick>".len()
                } else if let Some(sc) = rest.find("/>") {
                    start + sc + 2
                } else {
                    start
                };
                xml.replace_range(start..end, "");
            }
            let Some((anchor, _, _)) = locate(&xml) else { continue };
            if let Some(gt) = xml[anchor..].find('>') {
                let gt = anchor + gt;
                if xml.as_bytes().get(gt.wrapping_sub(1)) == Some(&b'/') {
                    xml.replace_range(gt - 1..gt + 1, &format!(">{}</p:cNvPr>", crate::cameo::play_media_link()));
                } else {
                    xml.insert_str(gt + 1, &crate::cameo::play_media_link());
                }
            }
        }
        if let Some((anchor, _, pic_end)) = locate(&xml)
            && let Some(fc) = xml[anchor..pic_end].find("<p:cNvPicPr").map(|o| anchor + o)
        {
            let closed = xml[fc..pic_end].find("/>").map(|o| fc + o);
            let opened = xml[fc..pic_end].find(">").map(|o| fc + o);
            if let Some(end) = closed.filter(|c| opened == Some(c + 1)) {
                xml.replace_range(fc..end + 2, &format!("<p:cNvPicPr>{}</p:cNvPicPr>", cam.feed));
            } else if let Some(re) = xml[fc..pic_end].find("</p:cNvPicPr>") {
                xml.insert_str(fc + re, &cam.feed);
            }
        }
        if let Some(media) = cam.recorded {
            let Some((_, after, pic_end)) = locate(&xml) else { continue };
            let link = cp.pres.media(media).and_then(|m| m.link.clone());
            let (target, embed) = if let Some(link) = link {
                (link, false)
            } else {
                let Some(part) = cameo_media_part(&mut *cp, media) else { continue };
                (format!("../{}", &part[part.find("media/").unwrap_or(0)..]), true)
            };
            let target_xml = target.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
            let r1 = next_rid(rels, &mut taken);
            let r2 = embed.then(|| next_rid(rels, &mut taken));
            if let Some(pos) = rels.rfind("</Relationships>") {
                let rel = if let Some(r2) = r2 {
                    format!(
                        "<Relationship Id=\"rId{r1}\" Type=\"{}\" Target=\"{target_xml}\"/><Relationship Id=\"rId{r2}\" Type=\"{}\" Target=\"{target_xml}\"/>",
                        crate::cameo::RT_VIDEO,
                        crate::cameo::RT_MEDIA
                    )
                } else {
                    format!("<Relationship Id=\"rId{r1}\" Type=\"{}\" Target=\"{target_xml}\" TargetMode=\"External\"/>", crate::cameo::RT_VIDEO)
                };
                rels.insert_str(pos, &rel);
            }
            let vf = format!(r#"<a:videoFile r:link="rId{r1}"/>"#);
            let ext_frag = r2.map_or_else(String::new, |r2| {
                let children = p14_media_children(cam.playback.as_ref());
                let media = if children.is_empty() {
                    format!(r#"<p14:media xmlns:p14="{}" r:embed="rId{r2}"/>"#, crate::cameo::NS_P14)
                } else {
                    format!(r#"<p14:media xmlns:p14="{}" r:embed="rId{r2}">{children}</p14:media>"#, crate::cameo::NS_P14)
                };
                format!(r#"<p:extLst><p:ext uri="{}">{media}</p:ext></p:extLst>"#, crate::cameo::P14_MEDIA_URI)
            });
            if let Some(nv) = xml.get(after..pic_end).and_then(|r| r.find("<p:nvPr")).map(|o| o + after)
                && let Some(open) = xml[nv..].find('>').map(|o| nv + o)
            {
                if xml.as_bytes().get(open - 1) == Some(&b'/') {
                    // `<p:nvPr/>`: expand the self-close.
                    xml.replace_range(nv..open + 1, &format!("<p:nvPr>{vf}{ext_frag}</p:nvPr>"));
                } else {
                    insert_nv_pr_video(&mut xml, open + 1, &vf, &ext_frag);
                }
            }
            write_cameo_video_node(&mut nodes, &mut next_id, cam.spid, cam.autoplay, cam.dur, cam.vol, cam.playback.as_ref());
        }
        if cam.svg_fill {
            let needle2 = r#"<a:blip r:embed="rId"#;
            if let Some((_, after, pic_end)) = locate(&xml)
                && let Some(bl) = xml[after..pic_end].find(needle2).map(|o| after + o)
            {
                // The relationship id starts right after `r:embed="`, before the `rId` the
                // needle already contains.
                let val_start = bl + "<a:blip r:embed=\"".len();
                if let Some(re) = xml[val_start..].find('"').map(|o| val_start + o) {
                    let rid = xml[val_start..re].to_string();
                    if let Some(gt) = xml[re..].find('>').map(|o| re + o) {
                        if xml.as_bytes().get(gt - 1) == Some(&b'/') {
                            xml.replace_range(bl..gt + 1, &crate::cameo::svg_blip(&rid));
                        } else if let Some(close) = xml[gt..].find("</a:blip>").map(|o| gt + o) {
                            let extension = format!(
                                "<a:extLst><a:ext uri=\"{}\"><asvg:svgBlip xmlns:asvg=\"{}\" r:embed=\"{}\"/></a:ext></a:extLst>",
                                crate::cameo::SVG_BLIP_URI,
                                crate::cameo::NS_ASVG,
                                rid
                            );
                            xml.insert_str(close, &extension);
                        }
                    }
                }
            }
        }
    }
    let timing = nodes.finish();
    if !timing.is_empty() {
        if let Some(tn_end) = xml.rfind("</p:tnLst>")
            && let Some(pos) = xml[..tn_end].rfind("</p:childTnLst>")
        {
            xml.insert_str(pos, &timing);
        } else if let Some(mut pos) = xml.rfind("</p:sld>") {
            let root_start = xml.rfind("</p:cSld>").map_or(0, |at| at + "</p:cSld>".len());
            if let Some(rel) = xml[root_start..pos].find("<p:extLst") {
                pos = root_start + rel;
            }
            let syn = format!(
                r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst>{timing}</p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>"#
            );
            xml.insert_str(pos, &syn);
        }
    }
    xml.into_bytes()
}

/// The retained playback settings inside a recorded Cameo's `p14:media`: the trimmed interval, the
/// fades and the bookmarks, in the order and attribute spelling `craft-pptx` writes for a media
/// shape. Empty when the clip has none of them.
fn p14_media_children(clip: Option<&deckcraft_model::MediaClip>) -> String {
    use std::fmt::Write as _;
    let Some(clip) = clip else { return String::new() };
    let mut out = String::new();
    if clip.trim_start_ms > 0 || clip.trim_end_ms > 0 {
        out.push_str("<p14:trim");
        if clip.trim_start_ms > 0 {
            let _ = write!(out, " st=\"{}\"", clip.trim_start_ms);
        }
        if clip.trim_end_ms > 0 {
            let _ = write!(out, " end=\"{}\"", clip.trim_end_ms);
        }
        out.push_str("/>");
    }
    if clip.fade_in_ms > 0 || clip.fade_out_ms > 0 {
        out.push_str("<p14:fade");
        if clip.fade_in_ms > 0 {
            let _ = write!(out, " in=\"{}\"", clip.fade_in_ms);
        }
        if clip.fade_out_ms > 0 {
            let _ = write!(out, " out=\"{}\"", clip.fade_out_ms);
        }
        out.push_str("/>");
    }
    if !clip.bookmarks.is_empty() {
        out.push_str("<p14:bmkLst>");
        for (name, time) in clip.bookmarks.iter().take(1000) {
            let name = xml_attribute_text(name);
            let _ = write!(out, "<p14:bmk name=\"{name}\" time=\"{time}\"/>");
        }
        out.push_str("</p14:bmkLst>");
    }
    out
}

/// An attribute value in well-formed XML: the characters XML 1.0 forbids are dropped, and the
/// markup characters plus TAB, LF and CR become character references (a raw TAB, LF or CR in an
/// attribute is normalized to a space when the file is read back).
fn xml_attribute_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if !matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}') {
            continue;
        }
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            _ => out.push(c),
        }
    }
    out
}

/// Where `a:videoFile` goes inside a `p:nvPr` element's content. PresentationML orders the children
/// `p:ph`, the media element, `p:custDataLst`, `p:extLst`: a placeholder Cameo (a picture with
/// `Shape.ph` set, which the writer emits as `<p:ph …/>` inside `p:nvPr`) keeps `p:ph` first and
/// the video link follows it; without `p:ph` it goes first.
fn video_file_insert_offset(inner: &str) -> usize {
    let mut pos = 0;
    while let Some(off) = inner[pos..].find("<p:ph") {
        let at = pos + off;
        if !matches!(inner.as_bytes().get(at + 5).copied(), Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r')) {
            pos = at + 5;
            continue;
        }
        let Some(gt) = inner[at..].find('>').map(|o| at + o) else { return 0 };
        let after_open = gt + 1;
        if inner.as_bytes().get(gt - 1) == Some(&b'/') {
            return after_open;
        }
        return match inner[after_open..].find("</p:ph>") {
            Some(close) => after_open + close + "</p:ph>".len(),
            None => 0,
        };
    }
    0
}

/// Insert the recorded Cameo's `a:videoFile` and its trailing `p:extLst` into the `p:nvPr` whose
/// content starts at `open`: the video link after `p:ph` (before `p:custDataLst`), the `p:extLst`
/// last, as PresentationML orders `CT_ApplicationNonVisualDrawingProps`.
fn insert_nv_pr_video(xml: &mut String, open: usize, vf: &str, ext_frag: &str) {
    let Some(close) = xml[open..].find("</p:nvPr>").map(|o| open + o) else {
        xml.insert_str(open, vf);
        return;
    };
    let at = open + video_file_insert_offset(&xml[open..close]);
    xml.insert_str(close, ext_frag);
    xml.insert_str(at, vf);
}

/// One `p:video` time node for a recorded Cameo. `entry` starts it with the slide (and adds the
/// media-call step PowerPoint writes for automatic videos); otherwise it waits for a click and
/// keeps the poster visible until it starts. `dur` limits playback; `vol` is an imported level.
fn write_cameo_video_node(
    w: &mut craft_xml::Writer,
    id: &mut u32,
    spid: u32,
    entry: bool,
    dur: Option<u32>,
    vol: Option<f64>,
    playback: Option<&deckcraft_model::MediaClip>,
) {
    let level = vol.map(|v| (v.clamp(0.0, 1.0) * 100_000.0).round() as u32).unwrap_or(100_000).to_string();
    let spid_s = spid.to_string();
    let delay = if entry { "0" } else { "indefinite" };
    // Retained playback keeps the poster's visibility it was imported with; a new recording
    // without retained settings hides it while autoplaying and shows it while waiting for a click.
    let show = match playback {
        Some(clip) => {
            if clip.hide_while_not_playing {
                "0"
            } else {
                "1"
            }
        }
        None => {
            if entry {
                "0"
            } else {
                "1"
            }
        }
    };
    let full_screen = playback.is_some_and(|clip| clip.full_screen);
    let video_attrs: &[(&str, &str)] = if full_screen { &[("fullScrn", "1")] } else { &[] };
    w.open("p:video", video_attrs);
    w.open("p:cMediaNode", &[("vol", level.as_str()), ("showWhenStopped", show)]);
    *id = id.saturating_add(1);
    let node_id = id.to_string();
    let dur_s = dur.filter(|d| *d > 0).map(|d| d.to_string());
    // A clip that rewinds shows its first frame again instead of holding the last one, and a
    // looping clip repeats: both are the clip's own playback settings.
    let (loop_play, rewind) = playback.map_or((false, false), |c| (c.loop_play, c.rewind));
    let mut ctn_attrs: Vec<(&str, &str)> = vec![("id", node_id.as_str()), ("fill", if rewind { "remove" } else { "hold" }), ("display", "0")];
    if loop_play {
        ctn_attrs.push(("repeatCount", "indefinite"));
    }
    if let Some(d) = dur_s.as_deref() {
        ctn_attrs.push(("dur", d));
    }
    w.open("p:cTn", &ctn_attrs);
    w.open("p:stCondLst", &[]);
    w.empty("p:cond", &[("delay", delay)]);
    w.close();
    if entry {
        w.open("p:childTnLst", &[]);
        w.open("p:cmd", &[("type", "call"), ("cmd", "playFrom(0.0)")]);
        w.open("p:cBhvr", &[]);
        *id = id.saturating_add(1);
        let call_id = id.to_string();
        w.empty("p:cTn", &[("id", call_id.as_str()), ("dur", "1"), ("fill", "hold")]);
        w.open("p:tgtEl", &[]);
        w.empty("p:spTgt", &[("spid", spid_s.as_str())]);
        w.close();
        w.close();
        w.close();
        w.close();
    }
    w.close();
    w.open("p:tgtEl", &[]);
    w.empty("p:spTgt", &[("spid", spid_s.as_str())]);
    w.close();
    w.close();
    w.close();
}

fn collect_large_geom_adjs(shapes: &[Shape]) -> Vec<(u32, &[f64])> {
    let mut out = Vec::new();
    assign_spids(shapes, |spid, s| {
        if let deckcraft_model::Geom::Preset { adj, .. } = &s.geom
            && adj.iter().any(|v| v.is_finite() && (v.round() < -2.0e9 || v.round() > 2.0e9))
        {
            out.push((spid, adj.as_slice()));
        }
    });
    out
}

fn patch_shape_av_lst(xml: &mut String, after: usize, shape_end: usize, adj: &[f64]) {
    let Some(av_rel) = xml[after..shape_end].find("<a:avLst>") else { return };
    let av_start = after + av_rel + "<a:avLst>".len();
    let Some(av_end_rel) = xml[av_start..shape_end].find("</a:avLst>") else { return };
    let mut av_end = av_start + av_end_rel;
    for (i, &v) in adj.iter().take(16).enumerate() {
        if !v.is_finite() || (v.round() >= -2.0e9 && v.round() <= 2.0e9) {
            continue;
        }
        let clamped = v.round().clamp(-2.0e9, 2.0e9) as i64;
        let actual = v.round() as i64;
        let single_name = format!(r#"<a:gd name="adj" fmla="val {clamped}"/>"#);
        let idx_name = format!(r#"<a:gd name="adj{}" fmla="val {clamped}"/>"#, i + 1);
        let (target, repl) = if i == 0 && xml[av_start..av_end].contains(&single_name) {
            (single_name, format!(r#"<a:gd name="adj" fmla="val {actual}"/>"#))
        } else {
            (idx_name, format!(r#"<a:gd name="adj{}" fmla="val {actual}"/>"#, i + 1))
        };
        if let Some(rel) = xml[av_start..av_end].find(&target) {
            let pos = av_start + rel;
            xml.replace_range(pos..pos + target.len(), &repl);
            av_end = av_end + repl.len() - target.len();
        }
    }
}

fn patch_large_geom_adjs(xml_bytes: &[u8], adjs: &[(u32, &[f64])]) -> Vec<u8> {
    let Ok(mut xml) = String::from_utf8(xml_bytes.to_vec()) else {
        return xml_bytes.to_vec();
    };
    for &(spid, adj) in adjs {
        let needle = format!(r#"<p:cNvPr id="{spid}""#);
        let mut search_from = 0;
        while let Some(rel) = xml[search_from..].find(&needle) {
            let start = search_from + rel;
            let after = start + needle.len();
            if xml.as_bytes().get(after).is_some_and(|b| matches!(b, b' ' | b'/' | b'>'))
                && let Some((_, shape_end)) = owning_shape_end(&xml, start, after)
            {
                patch_shape_av_lst(&mut xml, after, shape_end, adj);
                break;
            }
            search_from = after;
        }
    }
    xml.into_bytes()
}

/// Private laser-trace extension: PowerPoint ignores it, DeckCraft reads the recording back.
const LASER_EXT_URI: &str = "{D3C4A571-1A5E-4E01-9C11-DEC0A7710001}";
const NS_DC: &str = "https://deckcraft.app/ns/laser";

/// PowerPoint 2010 laser-pointer colour (`p14:laserClr` inside `p:showPr`'s `p:extLst`).
/// [MS-PPTX] 2.3.1.16; `craft-pptx` does not carry it.
const LASER_CLR_URI: &str = "{EC167BDD-8182-4AB7-AECC-EB403E3ABB37}";

/// Write `p14:laserClr` into `ppt/presProps.xml`'s `p:showPr`, sharing its single `p:extLst`
/// with the Show Media Controls extension when that one is present.
fn patch_show_laser_color(bytes: &[u8], color: deckcraft_model::Rgba) -> Vec<u8> {
    let mut xml = String::from_utf8_lossy(bytes).into_owned();
    let Some(open_at) = xml.find("<p:showPr") else { return xml.into_bytes() };
    let Some(open_end) = xml[open_at..].find('>').map(|i| open_at + i) else { return xml.into_bytes() };
    if xml.as_bytes().get(open_end.wrapping_sub(1)) == Some(&b'/') {
        return xml.into_bytes();
    }
    let Some(close_rel) = xml[open_end..].find("</p:showPr>") else { return xml.into_bytes() };
    let close = open_end + close_rel;
    if xml[open_end..close].contains(LASER_CLR_URI) {
        return xml.into_bytes();
    }
    let ext = format!(
        r#"<p:ext uri="{LASER_CLR_URI}"><p14:laserClr xmlns:p14="{}"><a:srgbClr val="{}"/></p14:laserClr></p:ext>"#,
        crate::cameo::NS_P14,
        color.hex()
    );
    if let Some(rel) = xml[open_end..close].find("</p:extLst>") {
        let at = open_end + rel;
        xml.insert_str(at, &ext);
    } else {
        let lst = format!("<p:extLst>{ext}</p:extLst>");
        xml.insert_str(close, &lst);
    }
    xml.into_bytes()
}

/// The laser-pointer colour an earlier DeckCraft save wrote into `presProps.xml`, if any.
fn read_show_laser_color(bytes: &[u8]) -> Option<deckcraft_model::Rgba> {
    let root = craft_drawingml::xmlx::parse(bytes).ok()?;
    let show = root.child(craft_xml::Local("showPr"))?;
    let ext = show.child(craft_xml::Local("extLst"))?.children(craft_xml::Local("ext")).find(|e| e.attr_local("uri") == Some(LASER_CLR_URI))?;
    let clr = ext.child(craft_xml::Local("laserClr"))?;
    if let Some(v) = clr.child(craft_xml::Local("srgbClr")).and_then(|c| c.attr_local("val")) {
        return deckcraft_model::Rgba::from_hex(v);
    }
    let sys = clr.child(craft_xml::Local("sysClr"))?;
    deckcraft_model::Rgba::from_hex(sys.attr_local("lastClr")?)
}

fn patch_slide_laser(bytes: &[u8], trace: &deckcraft_model::LaserTrace) -> Vec<u8> {
    let mut xml = String::from_utf8_lossy(bytes).into_owned();
    let Some(at) = xml.find("<p:cSld") else { return xml.into_bytes() };
    let Some(end) = xml[at..].find("</p:cSld>") else { return xml.into_bytes() };
    let close = at + end;
    if xml[..close].contains("<dc:laser") {
        return xml.into_bytes();
    }
    let mut body = String::new();
    for p in trace.points.iter().take(4096) {
        if !p.x.is_finite() || !p.y.is_finite() {
            continue;
        }
        let x = p.x.clamp(-1.0e7, 1.0e7);
        let y = p.y.clamp(-1.0e7, 1.0e7);
        use std::fmt::Write as _;
        let _ = write!(body, "<dc:pt x=\"{x:.3}\" y=\"{y:.3}\" t=\"{}\"/>", p.t_ms.min(3_600_000));
    }
    if body.is_empty() {
        return xml.into_bytes();
    }
    let ext = format!(
        "<p:extLst><p:ext uri=\"{LASER_EXT_URI}\"><dc:laser xmlns:dc=\"{NS_DC}\" r=\"{}\" g=\"{}\" b=\"{}\">{body}</dc:laser></p:ext></p:extLst>",
        trace.color.r, trace.color.g, trace.color.b
    );
    xml.insert_str(close, &ext);
    xml.into_bytes()
}

fn read_slide_laser(bytes: &[u8]) -> Option<deckcraft_model::LaserTrace> {
    let xml = String::from_utf8_lossy(bytes);
    let at = xml.find("<dc:laser")?;
    let tag_end = xml[at..].find('>')? + at;
    let tag = &xml[at..=tag_end];
    let attr = |name: &str| -> u8 {
        let marker = format!("{name}=\"");
        tag.find(&marker)
            .and_then(|i| tag[i + marker.len()..].find('"').map(|j| &tag[i + marker.len()..i + marker.len() + j]))
            .and_then(|v| v.parse::<u16>().ok())
            .map(|v| v.min(255) as u8)
            .unwrap_or(255)
    };
    let color = deckcraft_model::Rgba::rgb(attr("r"), attr("g"), attr("b"));
    let laser_end = xml[tag_end..].find("</dc:laser>").map_or(xml.len(), |i| tag_end + i);
    let mut points = Vec::new();
    let mut rest = &xml[tag_end..laser_end];
    while let Some(i) = rest.find("<dc:pt") {
        let Some(end) = rest[i..].find("/>") else { break };
        let pt = &rest[i..i + end];
        let number = |name: &str| -> Option<f64> {
            let marker = format!("{name}=\"");
            pt.find(&marker)
                .and_then(|j| pt[j + marker.len()..].find('"').map(|k| &pt[j + marker.len()..j + marker.len() + k]))
                .and_then(|v| v.parse::<f64>().ok())
        };
        if let (Some(x), Some(y)) = (number("x"), number("y")) {
            let t_ms = number("t").unwrap_or(0.0).min(3_600_000.0) as u32;
            points.push(deckcraft_model::LaserSample { x, y, t_ms });
        }
        rest = &rest[i + end + 2..];
    }
    points.sort_by_key(|p| p.t_ms);
    (!points.is_empty()).then_some(deckcraft_model::LaserTrace { color, points })
}

fn patch_exported_slides(p: &Presentation, bytes: Vec<u8>) -> Result<Vec<u8>, PptxError> {
    let slide_media: Vec<Vec<(u32, &deckcraft_model::MediaClip)>> = p.slides.iter().map(|s| collect_export_media(&s.shapes)).collect();
    let slide_grp_pics: Vec<std::collections::HashSet<u32>> = p.slides.iter().map(|s| collect_grp_fill_pic_spids(&s.shapes)).collect();
    let slide_adjs: Vec<Vec<(u32, &[f64])>> = p.slides.iter().map(|s| collect_large_geom_adjs(&s.shapes)).collect();
    let slide_cameos: Vec<Vec<CameoOut>> = p.slides.iter().map(|s| collect_export_cameos(p, &s.shapes)).collect();
    let has_cameos = slide_cameos.iter().any(|c| !c.is_empty());
    let show_laser = p.show.laser_color != deckcraft_model::ShowSettings::default().laser_color;
    if slide_media.iter().all(Vec::is_empty)
        && slide_grp_pics.iter().all(std::collections::HashSet::is_empty)
        && slide_adjs.iter().all(Vec::is_empty)
        && !has_cameos
        && !show_laser
        && p.slides.iter().all(|s| s.laser.is_none())
    {
        return Ok(bytes);
    }
    let pkg = craft_opc::Package::open(&bytes, &craft_pptx::LIMITS).map_err(|e| PptxError::Write(e.to_string()))?;
    let root_rels = pkg.rels("");
    let pres_path = root_rels.first("officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "ppt/presentation.xml".into());
    let pres_rels = pkg.rels(&pres_path);
    let mut patches: std::collections::HashMap<String, Vec<u8>> = std::collections::HashMap::new();
    if show_laser
        && let Some(target) = pres_rels.first("presProps").map(|r| r.target.clone())
        && let Some(pb) = pkg.get(&target)
    {
        patches.insert(target, patch_show_laser_color(pb, p.show.laser_color));
    }
    let mut extra: Vec<(String, Vec<u8>)> = Vec::new();
    if let Some(pres_bytes) = pkg.get(&pres_path)
        && let Ok(pres_el) = craft_drawingml::xmlx::parse(pres_bytes)
        && let Some(list) = pres_el.child(craft_xml::Local("sldIdLst"))
    {
        let mut cameo_pkg = CameoPkg {
            pres: p,
            names: pkg.names().map(str::to_string).collect(),
            by_id: std::collections::HashMap::new(),
            extra: Vec::new(),
            ct: pkg.get("[Content_Types].xml").map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default(),
            ct_dirty: false,
        };
        for (i, s) in list.children(craft_xml::Local("sldId")).enumerate() {
            let media = slide_media.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let grp_pics = slide_grp_pics.get(i);
            let adjs = slide_adjs.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let cameos = slide_cameos.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let need_grp = grp_pics.is_some_and(|g| !g.is_empty());
            let laser = p.slides.get(i).and_then(|sl| sl.laser.as_ref());
            if media.is_empty() && !need_grp && adjs.is_empty() && cameos.is_empty() && laser.is_none() {
                continue;
            }
            if let Some(target) = s.attr_local("r:id").and_then(|rid| pres_rels.target(rid))
                && let Some(sb) = pkg.get(target)
            {
                let mut patched = if media.is_empty() { sb.to_vec() } else { patch_slide_media_timing(sb, media) };
                if let Some(g) = grp_pics
                    && !g.is_empty()
                {
                    patched = patch_pic_grp_fill(&patched, g);
                }
                if !adjs.is_empty() {
                    patched = patch_large_geom_adjs(&patched, adjs);
                }
                if !cameos.is_empty() {
                    let rels_name = craft_opc::rels_path(target);
                    let mut rels = pkg
                        .get(&rels_name)
                        .map(|b| String::from_utf8_lossy(b).into_owned())
                        .unwrap_or_else(|| {
                            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"></Relationships>"#.to_string()
                        });
                    patched = patch_slide_cameo(&patched, cameos, &mut rels, &mut cameo_pkg);
                    patches.insert(rels_name, rels.into_bytes());
                }
                if let Some(trace) = laser {
                    patched = patch_slide_laser(&patched, trace);
                }
                patches.insert(target.to_string(), patched);
            }
        }
        if cameo_pkg.ct_dirty && !cameo_pkg.ct.is_empty() {
            patches.insert("[Content_Types].xml".to_string(), cameo_pkg.ct.clone().into_bytes());
        }
        extra.extend(std::mem::take(&mut cameo_pkg.extra));
    }
    if patches.is_empty() && extra.is_empty() {
        return Ok(bytes);
    }
    let mut entries: Vec<(String, Vec<u8>)> = pkg
        .names()
        .filter_map(|name| {
            let data = patches.remove(name).or_else(|| pkg.get(name).map(<[u8]>::to_vec))?;
            Some((name.to_string(), data))
        })
        .collect();
    entries.extend(extra);
    craft_opc::zip_entries(&entries).map_err(|e| PptxError::Write(e.to_string()))
}

/// Write a `.pptx` package.
pub fn export(p: &Presentation) -> Result<Vec<u8>, PptxError> {
    check_table_caps(p)?;
    let bytes = craft_pptx::export(&convert::pres_to_craft(p), &DeckDefaults)?;
    patch_exported_slides(p, bytes)
}

/// Write a package for `ext`: `potx` (template) and `ppsx` (slide show) differ from `pptx` only in
/// the main part's content type.
pub fn export_as(p: &Presentation, ext: &str) -> Result<Vec<u8>, PptxError> {
    check_table_caps(p)?;
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    let bytes = craft_pptx::export_as(&convert::pres_to_craft(p), &DeckDefaults, &ext)?;
    patch_exported_slides(p, bytes)
}

#[cfg(test)]
mod import_theme_tests {
    use std::io::{Read, Write};

    use deckcraft_model::Presentation;

    fn custom() -> Presentation {
        let mut p = Presentation::default();
        let m = std::sync::Arc::make_mut(&mut p.masters[0]);
        m.theme.name = "Harbour".into();
        m.theme.fonts.major.latin = "Lato".into();
        m.theme.fonts.minor.latin = "Source Sans 3".into();
        m.theme.colors.set(deckcraft_color::SchemeSlot::Accent1, deckcraft_color::Rgba::rgb(0x12, 0x34, 0x56));
        p
    }

    /// A `.thmx`: the deck's theme part as the package's main document.
    fn thmx(pptx: &[u8]) -> Vec<u8> {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(pptx)).unwrap();
        let mut theme = String::new();
        z.by_name("ppt/theme/theme1.xml").unwrap().read_to_string(&mut theme).unwrap();
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        out.start_file("[Content_Types].xml", o).unwrap();
        out.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/theme/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/></Types>"#).unwrap();
        out.start_file("_rels/.rels", o).unwrap();
        out.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="theme/theme/theme1.xml"/></Relationships>"#).unwrap();
        out.start_file("theme/theme/theme1.xml", o).unwrap();
        out.write_all(theme.as_bytes()).unwrap();
        out.finish().unwrap().into_inner()
    }

    #[test]
    fn reads_the_theme_of_a_pptx_and_of_a_thmx() {
        let pptx = crate::export(&custom()).unwrap();
        for bytes in [pptx.clone(), thmx(&pptx)] {
            let (t, _) = crate::import_theme(&bytes).unwrap();
            assert_eq!(t.name, "Harbour");
            assert_eq!(t.fonts.major.latin, "Lato");
            assert_eq!(t.fonts.minor.latin, "Source Sans 3");
            assert_eq!(t.colors.get(deckcraft_color::SchemeSlot::Accent1), deckcraft_color::Rgba::rgb(0x12, 0x34, 0x56));
        }
    }

    #[test]
    fn non_theme_packages_are_errors() {
        assert!(crate::import_theme(b"not a zip").is_err());
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        out.start_file("[Content_Types].xml", zip::write::SimpleFileOptions::default()).unwrap();
        out.write_all(b"<Types/>").unwrap();
        assert!(crate::import_theme(&out.finish().unwrap().into_inner()).is_err());
    }
}

#[cfg(test)]
mod table_direction_tests {
    use deckcraft_model::table::{Cell, Table};
    use deckcraft_model::{Presentation, Shape, ShapeId, ShapeKind, defaults};
    use std::sync::Arc;

    fn table(p: &Presentation) -> &Table {
        p.slides[0]
            .shapes
            .iter()
            .find_map(|shape| match &shape.kind {
                ShapeKind::Table(table) => Some(table),
                _ => None,
            })
            .expect("table shape")
    }

    #[test]
    fn table_direction_and_column_order_survive_two_pptx_saves() {
        for rtl in [Some(true), Some(false), None] {
            let mut p = defaults::new_presentation(None);
            let mut t = Table::new(1, 2, 200.0, 30.0);
            t.rtl = rtl;
            t.rows[0].cells[0] = Cell::new("First column");
            t.rows[0].cells[1] = Cell::new("Second column");
            let shape = Shape { id: ShapeId(p.alloc_id().expect("id")), kind: ShapeKind::Table(t), ..Default::default() };
            Arc::make_mut(&mut p.slides[0]).shapes.push(shape);

            let mut roundtrip = crate::import(&crate::export(&p).expect("export")).expect("import");
            for _ in 0..2 {
                let t = table(&roundtrip);
                assert_eq!(t.rtl, rtl);
                assert_eq!(t.rows[0].cells[0].text.paragraphs[0].runs[0].text, "First column");
                assert_eq!(t.rows[0].cells[1].text.paragraphs[0].runs[0].text, "Second column");
                roundtrip = crate::import(&crate::export(&roundtrip).expect("export again")).expect("import again");
            }
        }
    }

    #[test]
    fn over_cap_table_export_is_refused() {
        let mut p = defaults::new_presentation(None);
        let mut t = Table::new(1, 2, 200.0, 30.0);
        t.rows.resize_with(deckcraft_model::table::MAX_CELLS / 2 + 1, || deckcraft_model::table::Row {
            height: 20.0,
            cells: vec![Cell::new("x"), Cell::new("y")],
        });
        let shape = Shape { id: ShapeId(p.alloc_id().expect("id")), kind: ShapeKind::Table(t), ..Default::default() };
        Arc::make_mut(&mut p.slides[0]).shapes.push(shape);
        let err = crate::export(&p).expect_err("over-cap table must be refused");
        assert!(matches!(err, crate::PptxError::Unsupported(_)));
    }

    #[test]
    fn over_cap_table_on_notes_and_handout_master_is_refused() {
        let mut t = Table::new(1, 2, 200.0, 30.0);
        t.rows.resize_with(deckcraft_model::table::MAX_CELLS / 2 + 1, || deckcraft_model::table::Row {
            height: 20.0,
            cells: vec![Cell::new("x"), Cell::new("y")],
        });
        let mut p_notes = defaults::new_presentation(None);
        let shape = Shape { id: ShapeId(p_notes.alloc_id().expect("id")), kind: ShapeKind::Table(t.clone()), ..Default::default() };
        p_notes.notes_master = Some(Arc::new(deckcraft_model::Master { name: "Notes".into(), shapes: vec![shape], ..Default::default() }));
        assert!(matches!(crate::export(&p_notes), Err(crate::PptxError::Unsupported(_))));

        let mut p_handout = defaults::new_presentation(None);
        let shape = Shape { id: ShapeId(p_handout.alloc_id().expect("id")), kind: ShapeKind::Table(t), ..Default::default() };
        p_handout.handout_master = Some(Arc::new(deckcraft_model::Master { name: "Handout".into(), shapes: vec![shape], ..Default::default() }));
        assert!(matches!(crate::export(&p_handout), Err(crate::PptxError::Unsupported(_))));
    }
}

#[cfg(test)]
mod shape_owner_scoping_tests {
    use std::collections::HashSet;

    #[test]
    fn patch_pic_grp_fill_does_not_cross_into_following_pic() {
        let xml = concat!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="5" name="Box"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/></p:sp>"#,
            r#"<p:pic><p:nvPicPr><p:cNvPr id="6" name="Pic"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:spPr><a:ln/></p:spPr></p:pic>"#,
        );
        let spids = HashSet::from([5]);
        let out = String::from_utf8(super::patch_pic_grp_fill(xml.as_bytes(), &spids)).expect("utf8");
        assert!(!out.contains("<a:grpFill/>"), "non-pic owner id=5 must not patch pic id=6: {out}");
    }

    #[test]
    fn patch_large_geom_adjs_does_not_leak_from_group_into_child_shape() {
        let xml = concat!(
            r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="10" name="Group"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>"#,
            r#"<p:sp><p:nvSpPr><p:cNvPr id="11" name="Child"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>"#,
            r#"<p:spPr><a:prstGeom prst="roundRect"><a:avLst><a:gd name="adj" fmla="val 2000000000"/></a:avLst></a:prstGeom></p:spPr></p:sp>"#,
            r#"</p:grpSp>"#,
        );
        let adjs = [(10_u32, &[3_000_000_000.0_f64][..])];
        let out = String::from_utf8(super::patch_large_geom_adjs(xml.as_bytes(), &adjs)).expect("utf8");
        assert!(out.contains(r#"fmla="val 2000000000""#), "group id=10 must not patch child id=11: {out}");

        let child_adjs = [(11_u32, &[3_000_000_000.0_f64][..])];
        let patched = String::from_utf8(super::patch_large_geom_adjs(xml.as_bytes(), &child_adjs)).expect("utf8");
        assert!(patched.contains(r#"fmla="val 3000000000""#), "child id=11 should be patched: {patched}");
    }
}

#[cfg(test)]
mod cameo_feed_xml_tests {
    use craft_xml::El;

    #[test]
    fn a_group_namespace_reaches_a_nested_cameo_feed_but_not_its_sibling() {
        let feed = El::new("alf:liveFeedProps").with_attr("foo:id", "42");
        let ext = El::new("a:ext").with_attr("uri", super::cameo::LIVE_FEED_URI).with_child(feed);
        let pic = |id: &str| {
            El::new("p:pic").with_child(
                El::new("p:nvPicPr")
                    .with_child(El::new("p:cNvPr").with_attr("id", id))
                    .with_child(El::new("p:cNvPicPr").with_child(El::new("a:extLst").with_child(ext.clone()))),
            )
        };
        let slide = El::new("p:sld")
            .with_attr("xmlns:p", "http://schemas.openxmlformats.org/presentationml/2006/main")
            .with_attr("xmlns:a", "http://schemas.openxmlformats.org/drawingml/2006/main")
            .with_child(El::new("p:grpSp").with_attr("xmlns:foo", "urn:group").with_child(pic("7")))
            .with_child(El::new("p:grpSp").with_child(pic("8")));
        let marks = super::cameo_marks(&slide, &craft_opc::Rels::default());
        assert_eq!(marks.len(), 2);
        assert!(marks[0].raw.contains("xmlns:foo=\"urn:group\""), "group binding travels: {}", marks[0].raw);
        assert!(!marks[1].raw.contains("xmlns:foo"), "sibling group binding stays isolated: {}", marks[1].raw);
    }

    #[test]
    fn inner_namespace_binding_wins_over_the_slide_root() {
        let props = El::new("alf:liveFeedProps").with_attr("foo:id", "42");
        let inner = [("xmlns:foo".to_string(), "urn:inner".to_string())];
        let outer = [("xmlns:foo".to_string(), "http://schemas.openxmlformats.org/officeDocument/2006/relationships".to_string())];

        let xml = super::cameo_feed_xml(&props, &inner, &outer);
        assert!(xml.contains("xmlns:foo=\"urn:inner\""), "the inner binding must be serialized: {xml}");
        assert!(super::cameo::feed_ext(Some(&xml)).contains("foo:id=\"42\""), "an unrelated id stays: {xml}");
    }
}

#[cfg(test)]
mod nv_pr_video_tests {
    fn patched(inner: &str) -> String {
        let mut xml = format!("<p:pic><p:nvPicPr><p:cNvPr id=\"4\" name=\"Cameo\"/><p:nvPr>{inner}</p:nvPr></p:nvPicPr></p:pic>");
        let open = xml.find("<p:nvPr>").map(|o| o + "<p:nvPr>".len()).expect("nvPr");
        super::insert_nv_pr_video(&mut xml, open, r#"<a:videoFile r:link="rId7"/>"#, "<p:extLst/>");
        xml
    }

    #[test]
    fn a_placeholder_cameo_keeps_p_ph_first_in_its_nv_pr() {
        let xml = patched("");
        let vf = xml.find("<a:videoFile").expect("video file");
        let ext = xml.find("<p:extLst").expect("ext");
        assert!(
            xml.find("<p:nvPr>").expect("open") < vf && vf < ext && ext < xml.find("</p:nvPr>").expect("close"),
            "video link precedes the extension list: {xml}"
        );

        let ph = r#"<p:ph type="obj" idx="1"/>"#;
        let xml = patched(ph);
        let ph_end = xml.find(ph).expect("ph") + ph.len();
        let vf = xml.find("<a:videoFile").expect("video file");
        let ext = xml.find("<p:extLst").expect("ext");
        let close = xml.find("</p:nvPr>").expect("close");
        assert!(ph_end <= vf && vf < ext && ext < close, "video link follows p:ph: {xml}");
        assert_eq!(xml.matches("<p:ph").count(), 1, "p:ph is not duplicated: {xml}");
    }

    #[test]
    fn a_tagged_placeholder_takes_the_video_link_after_its_close_before_cust_data() {
        let mut xml = String::from(r#"<p:nvPr><p:ph type="body"><a:extLst/></p:ph><p:custDataLst/></p:nvPr>"#);
        super::insert_nv_pr_video(&mut xml, "<p:nvPr>".len(), "<a:videoFile/>", "<p:extLst/>");
        assert_eq!(xml, r#"<p:nvPr><p:ph type="body"><a:extLst/></p:ph><a:videoFile/><p:custDataLst/><p:extLst/></p:nvPr>"#);
    }
}

#[cfg(test)]
mod group_fill_roundtrip_tests {
    use deckcraft_model::style::{Fill, PictureFill, PictureMode};
    use deckcraft_model::{Shape, ShapeId, ShapeKind, Xfrm, defaults};
    use std::sync::Arc;

    #[test]
    fn group_picture_fill_survives_a_pptx_round_trip() {
        // Regression coverage for #1798: the group's own picture fill (a:blipFill in its p:grpSpPr)
        // and its members' grpFill markers (a:grpFill in each member's p:spPr) must survive a
        // save/reload unchanged. The media bytes are opaque to the round trip; the PNG signature
        // is enough for the content type.
        let mut p = defaults::new_presentation(None);
        let media = p.add_media("t.png", "image/png", vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]).expect("media");
        let member =
            |id: u32, x: f64| Shape { id: ShapeId(id), xfrm: Some(Xfrm::new(x, 0.0, 120.0, 60.0)), fill: Some(Fill::Group), ..Default::default() };
        let group = Shape {
            id: ShapeId(21),
            xfrm: Some(Xfrm::new(100.0, 100.0, 240.0, 60.0)),
            fill: Some(Fill::Picture(PictureFill { media, mode: PictureMode::Stretch { fill_rect: [0.0; 4] }, ..Default::default() })),
            kind: ShapeKind::Group { children: vec![member(22, 0.0), member(23, 120.0)], child: Xfrm::new(0.0, 0.0, 240.0, 60.0) },
            ..Default::default()
        };
        Arc::make_mut(&mut p.slides[0]).shapes.push(group);
        let rt = crate::import(&crate::export(&p).expect("export")).expect("import");
        let g = rt.slides[0].shapes.iter().find(|s| matches!(s.kind, ShapeKind::Group { .. })).expect("the group survives");
        assert!(matches!(g.fill, Some(Fill::Picture(_))), "the group keeps its picture fill, got {:?}", g.fill);
        if let Some(Fill::Picture(pf)) = &g.fill {
            assert!(matches!(pf.mode, PictureMode::Stretch { .. }), "the fill stays stretch, got {:?}", pf.mode);
            let media_item = rt.media.iter().find(|m| m.id == pf.media).expect("the fill's media survives");
            assert_eq!(media_item.data.as_ref(), &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A], "the media bytes survive");
        }
        if let ShapeKind::Group { children, .. } = &g.kind {
            assert_eq!(children.len(), 2, "both members survive");
            assert!(
                children.iter().all(|c| c.fill == Some(Fill::Group)),
                "the members keep grpFill: {:?}",
                children.iter().map(|c| &c.fill).collect::<Vec<_>>()
            );
        }
    }
}
