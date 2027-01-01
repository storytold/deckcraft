//! PPTX import and export: Office Open XML PresentationML / DrawingML, delegated to the shared
//! `craft-pptx` crate.
//!
//! [`import`] reads a package leniently (unknown parts are skipped, malformed parts are logged and
//! ignored, every size and depth is bounded) into the DeckCraft model; [`export`] writes a valid
//! package that PowerPoint opens without repair.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod cfb;
mod convert;
mod xml;

pub use craft_pptx::MAX_TAG_BYTES;
/// The bounded XML reader the importer uses, for callers that read kept fragments (a shape's
/// 3-D settings) instead of scanning strings.
pub use xml::{Doc as XmlDoc, El as XmlEl, parse as parse_xml};

use std::collections::HashMap;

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
    let is_auto_begin = |c: &craft_xml::El| {
        c.attr_local("evt") == Some("onBegin")
            && c.attr_local("delay").map(str::trim) == Some("0")
            && c.child(craft_xml::Local("tgtEl")).is_none()
            && c.child(craft_xml::Local("tn")).is_none()
            && c.child(craft_xml::Local("rtn")).is_none()
    };
    let has_on_begin = st.children(craft_xml::Local("cond")).any(is_auto_begin);
    st.children(craft_xml::Local("cond"))
        .any(|c| (c.attr_local("evt").is_some() && !is_auto_begin(c)) || (!has_on_begin && c.attr_local("delay").map(str::trim) != Some("0")))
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
        if node.attr_local("isNarration").is_some_and(|v| v == "1" || v == "true") {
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
            if c.attr_local("presetClass") == Some("mediacall")
                && c.attr_local("presetID").and_then(craft_xml::value::to_u32_lossy) == Some(1)
                && f.offset == 0
                && delay == 0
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

/// PowerPoint's Cameo marker: `alf:liveFeedProps` in `p:cNvPicPr/a:extLst`. The shared OOXML
/// reader writes an ordinary picture, so the marker is patched onto exported slides and read back
/// here, keeping the feed's raw settings so PowerPoint's background survives a save.
const LIVE_FEED_URI: &str = "{51228E76-BA90-4043-B771-695A4F85340A}";
const NS_ALF: &str = "http://schemas.microsoft.com/office/drawing/2021/livefeed";

fn collect_cameos(shapes: &[deckcraft_model::Shape], out: &mut Vec<(u32, deckcraft_model::Cameo)>) {
    assign_spids(shapes, |spid, s| {
        // Only a picture is a Cameo: a connector or shape converted from one can retain the
        // metadata, and patching its spid would hit the next picture's `p:cNvPicPr`.
        if s.is_cameo()
            && let Some(c) = s.cameo.clone()
        {
            out.push((spid, c));
        }
    });
}

fn set_cameo_by_id(shapes: &mut [deckcraft_model::Shape], id: u32, cameo: deckcraft_model::Cameo) -> bool {
    for s in shapes.iter_mut() {
        if s.id.0 == id {
            s.cameo = Some(cameo);
            return true;
        }
        if let deckcraft_model::ShapeKind::Group { children, .. } = &mut s.kind
            && set_cameo_by_id(children, id, cameo.clone())
        {
            return true;
        }
    }
    false
}

/// The package relationship namespace. A kept feed is written back as text, so an attribute in
/// this namespace would become a dangling reference in the exported package.
const NS_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// Whether the feed uses a package relationship reference. The shared helper matches any prefixed
/// attribute by local name, so an unrelated `x:href` would throw away the whole feed; resolve the
/// prefixes here and reject only attributes bound to the relationships namespace.
fn feed_has_rel_refs(el: &craft_xml::El) -> bool {
    fn rec(el: &craft_xml::El, scope: &mut Vec<(String, String)>) -> bool {
        // One shared stack: push this element's declarations, then truncate back to the caller's
        // scope instead of copying the declarations into every child.
        let base = scope.len();
        scope.extend(el.ns_decls().map(|(p, u)| (p.to_string(), u.to_string())));
        let found = el.attrs.iter().any(|(k, v)| {
            let Some((prefix, local)) = k.split_once(':') else { return false };
            if prefix == "xmlns" || v.is_empty() || !matches!(local, "id" | "embed" | "link" | "dm" | "lo" | "qs" | "cs" | "pict" | "href") {
                return false;
            }
            let bound = scope.iter().rev().find(|(p, _)| p == prefix).map(|(_, u)| u.as_str());
            // A feed read back from a slide inherits `r`/`rel` from the wrapper, outside the kept
            // fragment; those conventional prefixes are relationships even when unbound here.
            bound == Some(NS_REL) || (bound.is_none() && matches!(prefix, "r" | "rel"))
        });
        let found = found || el.elements().any(|c| rec(c, scope));
        scope.truncate(base);
        found
    }
    rec(el, &mut Vec::new())
}

/// Add the Cameo extension to the pictures that carry one, just inside `p:cNvPicPr`.
fn patch_slide_cameo(bytes: &[u8], cameos: &[(u32, deckcraft_model::Cameo)]) -> Vec<u8> {
    if cameos.is_empty() {
        return bytes.to_vec();
    }
    let mut xml = String::from_utf8_lossy(bytes).into_owned();
    for (id, cameo) in cameos {
        let marker = format!("<p:cNvPr id=\"{id}\"");
        let Some(at) = xml.find(&marker) else { continue };
        let Some(nv) = xml[at..].find("<p:cNvPicPr") else { continue };
        let open = at + nv;
        let Some(end) = xml[open..].find('>') else { continue };
        let close = open + end + 1;
        // Only this picture's non-visual properties matter: a marker written for an earlier
        // Cameo on the same slide must not suppress later ones.
        if xml[at..close].contains(":liveFeedProps") || xml[at..close].contains("<liveFeedProps") {
            continue;
        }
        let feed = cameo
            .raw
            .as_deref()
            .and_then(|raw| {
                let doc = craft_drawingml::xmlx::parse(raw.as_bytes()).ok()?;
                if doc.local() != "liveFeedProps" {
                    return None;
                }
                let xml = doc.to_xml();
                if feed_has_rel_refs(&doc) {
                    return None;
                }
                Some(xml)
            })
            .map(|feed| merge_background(feed, cameo.background.as_ref()))
            .unwrap_or_else(|| empty_feed(cameo.background.as_ref()));
        // A feed read from a slide whose `alf` prefix was declared on the enclosing `a:ext` has no
        // declaration of its own. Bind that prefix here: the patched slide must not carry an
        // unbound prefix just because the original generator put it on the wrapper.
        let feed = if let Some(prefix) = feed.strip_prefix('<').and_then(|s| s.split_once(':').map(|(p, _)| p))
            && !feed.contains(&format!("xmlns:{prefix}="))
        {
            feed.replacen(&format!("<{prefix}:liveFeedProps"), &format!("<{prefix}:liveFeedProps xmlns:{prefix}=\"{NS_ALF}\""), 1)
        } else {
            feed
        };
        let ext = format!("<a:extLst><a:ext uri=\"{LIVE_FEED_URI}\">{feed}</a:ext></a:extLst>");
        let close_tag = xml[open..].find("</p:cNvPicPr>").map(|o| open + o).unwrap_or(close);
        xml.insert_str(close_tag, &ext);
    }
    xml.into_bytes()
}

/// A feed for a Cameo that has no kept `alf:liveFeedProps`: write the structured mode when one is
/// set (Normal keeps PowerPoint's plain marker).
fn empty_feed(background: Option<&deckcraft_model::CameraBackground>) -> String {
    match background {
        Some(bg) if bg.mode != deckcraft_model::CameraBackgroundMode::Normal => format!(
            "<alf:liveFeedProps xmlns:alf=\"{NS_ALF}\"><alf:backgroundProps><alf:{}/></alf:backgroundProps></alf:liveFeedProps>",
            bg.mode.xml_name()
        ),
        _ => format!("<alf:liveFeedProps xmlns:alf=\"{NS_ALF}\"/>"),
    }
}

/// The qualified name of an element, without attributes, for string editing.
fn qname(prefix: &str, local: &str) -> String {
    if prefix.is_empty() { local.to_string() } else { format!("{prefix}:{local}") }
}

/// Split an opening tag (attributes included) into its prefix and local name.
fn open_tag_qname(tag: &str) -> (&str, &str) {
    let name = tag.split_whitespace().next().unwrap_or(tag).trim_end_matches('/');
    name.split_once(':').unwrap_or(("", name))
}

/// The namespace declarations written on one opening tag.
fn tag_ns_decls(tag: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    take_ns_decls(tag, &mut out);
    out
}

fn feed_ancestors(feed: &str, target: usize) -> Vec<(String, Vec<(String, String)>)> {
    let mut stack: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut i = 0;
    while i < target {
        let Some(rel) = feed[i..].find('<') else { break };
        let lt = i + rel;
        if lt >= target {
            break;
        }
        let Some(gt_rel) = feed[lt..].find('>') else { break };
        let gt = lt + gt_rel;
        let tag = &feed[lt + 1..gt];
        let trimmed = tag.trim();
        if trimmed.starts_with('/') {
            stack.pop();
        } else if !trimmed.ends_with('/') {
            let name = trimmed.split_whitespace().next().unwrap_or(trimmed).to_string();
            stack.push((name, tag_ns_decls(tag)));
        }
        i = gt + 1;
    }
    stack
}

/// Resolve `prefix` at `target` through the nearest enclosing declaration.
fn feed_binding(feed: &str, target: usize, prefix: &str) -> Option<String> {
    feed_ancestors(feed, target).into_iter().rev().find_map(|(_, decls)| decls.into_iter().rev().find(|(p, _)| p == prefix).map(|(_, uri)| uri))
}

/// Whether `prefix` on the element whose opening tag starts at `start` resolves to the livefeed
/// namespace. The element's own declarations win over its ancestors; the conventional `alf`
/// prefix without a declaration is accepted, as it is on import.
fn element_prefix_is_livefeed(feed: &str, start: usize, prefix: &str) -> bool {
    let own = feed[start..].strip_prefix('<').and_then(|tag| tag.split_once('>').map(|(t, _)| t)).map(tag_ns_decls).unwrap_or_default();
    let bound = own.into_iter().rev().find(|(p, _)| p == prefix).map(|(_, uri)| uri).or_else(|| feed_binding(feed, start, prefix));
    match bound {
        Some(uri) => uri.eq_ignore_ascii_case(NS_ALF),
        None => prefix == "alf",
    }
}

/// The prefix to use for elements generated inside this feed: a prefix that resolves to the
/// livefeed namespace in the root scope, else the conventional `alf`.
fn feed_livefeed_prefix(feed: &str) -> String {
    let gt = feed.find('>').unwrap_or(feed.len());
    let root_tag = feed.strip_prefix('<').and_then(|t| t.get(..gt.saturating_sub(1))).unwrap_or("");
    for (prefix, uri) in tag_ns_decls(root_tag) {
        if uri.eq_ignore_ascii_case(NS_ALF) {
            return prefix;
        }
    }
    "alf".to_string()
}

/// The end of an element named `name` whose opening tag ends at `start` (index just after `>`),
/// counting nested same-name elements so a nested child cannot terminate the replacement early.
fn balanced_element_end(rest: &str, start: usize, name: &str) -> Option<usize> {
    let mut depth = 1usize;
    let mut idx = start;
    while idx < rest.len() {
        let lt = rest[idx..].find('<')? + idx;
        let after = &rest[lt + 1..];
        let gt = after.find('>')?;
        let tag = after[..gt].trim();
        let is_close = tag.starts_with('/');
        let tag_name = tag.trim_start_matches('/').split_whitespace().next().unwrap_or("").trim_end_matches('/');
        if tag_name == name {
            if is_close {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(lt + 1 + gt + 1);
                }
            } else if !tag.ends_with('/') {
                depth += 1;
            }
        }
        idx = lt + 1 + gt + 1;
    }
    None
}

/// Replace the mode element inside a kept feed's `alf:backgroundProps` with the structured mode,
/// keeping unknown children. A self-closing feed or `backgroundProps` is expanded first.
fn merge_background(feed: String, background: Option<&deckcraft_model::CameraBackground>) -> String {
    let Some(bg) = background else { return feed };
    let Some(root_tag) = feed.strip_prefix('<').and_then(|s| s.split_once('>').map(|(t, _)| t)) else { return feed };
    let (root_prefix, root_local) = open_tag_qname(root_tag);
    let root_name = qname(root_prefix, root_local);
    let mode = bg.mode.xml_name();
    let generated_prefix = feed_livefeed_prefix(&feed);
    let bp_name = qname(&generated_prefix, "backgroundProps");
    let mode_name = qname(&generated_prefix, mode);
    // A feed imported with the plain Normal marker is self-closing: expand it, keeping its
    // attributes and namespace declarations, so the mode can live inside it.
    if feed.trim_end().ends_with("/>") && feed.rfind("</").is_none() {
        let Some(at) = feed.rfind("/>") else { return feed };
        return format!("{}><{bp_name}><{mode_name}/></{bp_name}></{root_name}>", &feed[..at]);
    }
    // Find the direct `backgroundProps` child whose namespace is the livefeed namespace; an
    // unprefixed vendor element or a prefixed element rebound on itself is not it.
    let mut bp_pos = None;
    for (i, _) in feed.match_indices("backgroundProps") {
        let prev = feed[..i].chars().next_back();
        if prev != Some(':') && prev != Some('<') {
            continue;
        }
        let start = feed[..i].rfind('<').unwrap_or(0);
        if feed[start..].starts_with("</") {
            continue;
        }
        let Some(gt_rel) = feed[start..].find('>') else { continue };
        let (prefix, local) = open_tag_qname(&feed[start + 1..start + gt_rel]);
        let direct_child = feed_ancestors(&feed, start).len() == 1;
        if local != "backgroundProps" {
            continue;
        }
        if direct_child && element_prefix_is_livefeed(&feed, start, prefix) {
            bp_pos = Some(i);
            break;
        }
    }
    let Some(bp_pos) = bp_pos else {
        let close = format!("</{root_name}>");
        let Some(end) = feed.rfind(&close) else { return feed };
        // `CT_LiveFeedProperties` orders `backgroundProps` before the root's direct `extLst`
        // child; inserting after `extLst` would break the schema order.
        let insert = direct_livefeed_child(&feed, "extLst").unwrap_or(end);
        return format!("{}<{bp_name}><{mode_name}/></{bp_name}>{}", &feed[..insert], &feed[insert..]);
    };
    let start = feed[..bp_pos].rfind('<').unwrap_or(0);
    let Some(tag_end) = feed[start..].find('>') else { return feed };
    let bp_open = &feed[start + 1..start + tag_end];
    let (bp_prefix, _) = open_tag_qname(bp_open);
    let bp_name = qname(bp_prefix, "backgroundProps");
    let mode_name = qname(bp_prefix, mode);
    // A self-closing `backgroundProps` is expanded keeping its opening tag and attributes.
    if feed[start..=start + tag_end].trim_end().ends_with("/>") {
        let open = feed[start..=start + tag_end].trim_end();
        let open = open.strip_suffix("/>").unwrap_or(open);
        return format!("{}{}><{mode_name}/></{bp_name}>{}", &feed[..start], open, &feed[start + tag_end + 1..]);
    }
    let inner_start = start + tag_end + 1;
    let Some(end) = balanced_element_end(&feed[inner_start..], 0, &bp_name) else { return feed };
    let close_len = bp_name.len() + 3; // `</` + name + `>`
    let inner_end = inner_start + end.saturating_sub(close_len);
    let inner = replace_mode_child(&feed, inner_start, inner_end, bp_prefix, mode);
    format!("{}{}{}", &feed[..inner_start], inner, &feed[inner_end..])
}

/// The start of the root's direct child named `local` in the livefeed namespace, if any.
fn direct_livefeed_child(feed: &str, local: &str) -> Option<usize> {
    for (i, _) in feed.match_indices(local) {
        let prev = feed[..i].chars().next_back();
        if prev != Some(':') && prev != Some('<') {
            continue;
        }
        let start = feed[..i].rfind('<')?;
        if feed[start..].starts_with("</") {
            continue;
        }
        let gt_rel = feed[start..].find('>')?;
        let (prefix, name) = open_tag_qname(&feed[start + 1..start + gt_rel]);
        if name == local && feed_ancestors(feed, start).len() == 1 && element_prefix_is_livefeed(feed, start, prefix) {
            return Some(start);
        }
    }
    None
}

#[cfg(test)]
mod background_merge_tests {
    use super::*;

    /// `CT_LiveFeedProperties` orders `backgroundProps` before the root's direct `extLst` child:
    /// a generated background must not be appended after it.
    #[test]
    fn generated_background_props_precedes_a_direct_ext_lst() {
        let feed = format!("<alf:liveFeedProps xmlns:alf=\"{NS_ALF}\"><alf:extLst><alf:ext uri=\"urn:x\"/></alf:extLst></alf:liveFeedProps>");
        let bg = deckcraft_model::CameraBackground::new(deckcraft_model::CameraBackgroundMode::Blur);
        let merged = merge_background(feed, Some(&bg));
        let bp = merged.find("backgroundProps>").expect("backgroundProps was written");
        let ext = merged.find("<alf:extLst>").expect("extLst stayed");
        assert!(bp < ext, "backgroundProps must precede extLst: {merged}");
        assert!(merged.contains("<alf:Blur/>"), "{merged}");
    }

    /// Without an `extLst` the generated background goes just before the root close.
    #[test]
    fn generated_background_props_lands_before_the_root_close() {
        let feed = format!("<alf:liveFeedProps xmlns:alf=\"{NS_ALF}\"><alf:foo/></alf:liveFeedProps>");
        let bg = deckcraft_model::CameraBackground::new(deckcraft_model::CameraBackgroundMode::Blur);
        let merged = merge_background(feed, Some(&bg));
        assert!(merged.ends_with("<alf:backgroundProps><alf:Blur/></alf:backgroundProps></alf:liveFeedProps>"), "{merged}");
    }
}

/// Replace the first direct `Normal`/`Removed`/`Blur`/`Custom` child of `backgroundProps` whose
/// prefix resolves to the livefeed namespace in its own scope with the mode, copying every other
/// child (including nested extension payloads and foreign-namespace elements) unchanged.
fn replace_mode_child(feed: &str, inner_start: usize, inner_end: usize, prefix: &str, mode: &str) -> String {
    const MODES: [&str; 4] = ["Normal", "Removed", "Blur", "Custom"];
    let inner = &feed[inner_start..inner_end];
    let mut out = String::new();
    let mut rest = inner;
    let mut depth = 0usize;
    let mut replaced = false;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let after = &rest[lt + 1..];
        let Some(gt) = after.find('>') else {
            out.push_str(&rest[lt..]);
            break;
        };
        let tag = &after[..gt];
        let trimmed = tag.trim();
        if trimmed.starts_with('/') {
            depth = depth.saturating_sub(1);
            out.push('<');
            out.push_str(tag);
            out.push('>');
            rest = &after[gt + 1..];
            continue;
        }
        let name = trimmed.split_whitespace().next().unwrap_or(trimmed).trim_end_matches('/');
        let self_close = trimmed.ends_with('/');
        let (tag_prefix, local) = name.split_once(':').unwrap_or(("", name));
        let livefeed = element_prefix_is_livefeed(feed, inner_start + (inner.len() - rest.len()) + lt, tag_prefix);
        if depth == 0 && !replaced && livefeed && MODES.contains(&local) {
            out.push_str(&format!("<{}/>", qname(prefix, mode)));
            replaced = true;
            if self_close {
                rest = &after[gt + 1..];
            } else {
                match balanced_element_end(rest, lt + gt + 2, name) {
                    Some(end) => rest = &rest[end..],
                    None => {
                        out.push_str(&rest[lt..]);
                        rest = "";
                    }
                }
            }
        } else {
            if !self_close {
                depth += 1;
            }
            out.push('<');
            out.push_str(tag);
            out.push('>');
            rest = &after[gt + 1..];
        }
    }
    out.push_str(rest);
    if !replaced {
        out.insert_str(0, &format!("<{}/>", qname(prefix, mode)));
    }
    out
}

/// Resolve a prefix through the declarations visible on the element and its enclosing feed/ext
/// (the document root is included by callers for inherited declarations).
fn resolves_to_livefeed(prefix: &str, chain: &[&craft_xml::El]) -> bool {
    for el in chain {
        for (declared, uri) in el.ns_decls() {
            if declared == prefix {
                return uri.eq_ignore_ascii_case(NS_ALF);
            }
        }
    }
    // PowerPoint's conventional prefix without a local declaration.
    prefix == "alf"
}

/// Read Cameo markers back and attach them to the shapes the shared importer produced.
/// Bounds on namespace bindings copied from ancestors onto a retained live-feed element.
const MAX_INHERITED_NAMESPACES: usize = 64;
const MAX_INHERITED_NAMESPACE_BYTES: usize = 8192;

fn set_cameo_nth_picture(shapes: &mut [deckcraft_model::Shape], counter: &mut usize, target: usize, cameo: &deckcraft_model::Cameo) -> bool {
    for s in shapes.iter_mut() {
        if matches!(
            s.kind,
            deckcraft_model::ShapeKind::Picture { .. } | deckcraft_model::ShapeKind::Media(_) | deckcraft_model::ShapeKind::Model3d { .. }
        ) {
            if *counter == target {
                s.cameo = Some(cameo.clone());
                return true;
            }
            *counter += 1;
        }
        if let deckcraft_model::ShapeKind::Group { children, .. } = &mut s.kind
            && set_cameo_nth_picture(children, counter, target, cameo)
        {
            return true;
        }
    }
    false
}

/// Paths from `root` down to every `liveFeedProps` descendant (inclusive), keyed by the element's
/// address, collected in one bounded traversal: one pass over the part instead of a fresh
/// depth-first search from the slide root for every Cameo.
fn feed_paths(root: &craft_xml::El) -> HashMap<usize, Vec<&craft_xml::El>> {
    fn walk<'a>(el: &'a craft_xml::El, path: &mut Vec<&'a craft_xml::El>, out: &mut HashMap<usize, Vec<&'a craft_xml::El>>, depth: usize) {
        if depth > 128 {
            return;
        }
        path.push(el);
        if el.local() == "liveFeedProps" {
            out.insert(el as *const craft_xml::El as usize, path.clone());
        }
        for child in el.elements() {
            walk(child, path, out, depth + 1);
        }
        path.pop();
    }
    let mut out = HashMap::new();
    walk(root, &mut Vec::new(), &mut out, 0);
    out
}

fn apply_cameo(bytes: &[u8], shapes: &mut [deckcraft_model::Shape]) {
    let Ok(el) = craft_drawingml::xmlx::parse(bytes) else { return };
    let feed_paths = feed_paths(&el);
    let all_shape_ids: Vec<Option<u32>> = el.find_all(craft_xml::Local("cNvPr")).take(10_000).map(|c| c.attr_u32("id")).collect();
    let pic_ids: Vec<Option<u32>> = el
        .find_all(craft_xml::Local("pic"))
        .take(10_000)
        .map(|pic| pic.child(craft_xml::Local("nvPicPr")).and_then(|n| n.child(craft_xml::Local("cNvPr"))).and_then(|c| c.attr_u32("id")))
        .collect();
    for (pic_index, pic) in el.find_all(craft_xml::Local("pic")).take(10_000).enumerate() {
        let id = pic.child(craft_xml::Local("nvPicPr")).and_then(|n| n.child(craft_xml::Local("cNvPr"))).and_then(|c| c.attr_u32("id"));
        // Only a live-feed extension under `p:cNvPicPr/a:extLst`, named by PowerPoint's URI or the
        // livefeed namespace, marks the picture: an unrelated extension with a local-name match
        // must not turn an ordinary picture into a Cameo.
        let Some(exts) = pic
            .child(craft_xml::Local("nvPicPr"))
            .and_then(|n| n.child(craft_xml::Local("cNvPicPr")))
            .and_then(|n| n.child(craft_xml::Local("extLst")))
        else {
            continue;
        };
        let mut matched: Option<(&craft_xml::El, &craft_xml::El)> = None;
        for ext in exts.find_all(craft_xml::Local("ext")) {
            let Some(uri) = ext.attr("uri") else { continue };
            if uri != LIVE_FEED_URI && !uri.eq_ignore_ascii_case(NS_ALF) {
                continue;
            }
            if let Some(feed) = ext.find_all(craft_xml::Local("liveFeedProps")).next() {
                matched = Some((feed, ext));
                break;
            }
        }
        let Some((feed_el, _)) = matched else { continue };
        let mut raw = feed_el.to_xml();
        // The kept fragment has no ancestors: carry every in-scope namespace binding its element,
        // descendants or attributes may use, nearest declaration first, onto liveFeedProps. The
        // chain is the real slide-root-to-feed path, so a declaration on any enclosing element
        // (a group, the shape tree, the common slide data) is included.
        let path = feed_paths.get(&(feed_el as *const craft_xml::El as usize)).cloned().unwrap_or_default();
        let mut scope: Vec<&craft_xml::El> = path.iter().rev().copied().collect();
        if scope.is_empty() {
            scope.push(&el);
        }
        let mut extra = String::new();
        let mut overflow = false;
        'ancestors: for &ancestor in &scope {
            for (p, u) in ancestor.ns_decls() {
                if p == "xml" {
                    continue;
                }
                // Keep only declarations the retained feed actually references (the default
                // namespace can still be needed by unprefixed names).
                if !p.is_empty() && !raw.contains(&format!("{p}:")) {
                    continue;
                }
                let root_end = raw.find('>').map_or(raw.len(), |i| i + 1);
                let root = &raw[..root_end];
                let declared = if p.is_empty() { root.contains("xmlns=") } else { root.contains(&format!("xmlns:{p}=")) };
                if declared || extra.contains(&format!(" xmlns:{p}=")) || (p.is_empty() && extra.contains(" xmlns=")) {
                    continue;
                }
                let escaped = u.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
                let decl = if p.is_empty() { format!(" xmlns=\"{escaped}\"") } else { format!(" xmlns:{p}=\"{escaped}\"") };
                if extra.len() + decl.len() > MAX_INHERITED_NAMESPACE_BYTES || extra.matches("xmlns").count() >= MAX_INHERITED_NAMESPACES {
                    // Truncating bindings would leave retained prefixes unbound; drop the raw feed
                    // instead of exporting malformed XML.
                    overflow = true;
                    break 'ancestors;
                }
                extra.push_str(&decl);
            }
        }
        if overflow {
            // Keep the Cameo marker valid instead of discarding it when inherited bindings exceed
            // the budget: keep the canonical empty live-feed extension only.
            raw = "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"/>".to_string();
            extra.clear();
        }
        if !extra.is_empty() {
            let prefix = feed_el.prefix();
            let open = if prefix.is_empty() { "<liveFeedProps".to_string() } else { format!("<{prefix}:liveFeedProps") };
            if let Some(at) = raw.find(&open) {
                let after = at + open.len();
                if let Some(rel) = raw[after..].find('>') {
                    let insert = after + rel;
                    let before_slash = if raw[..insert].ends_with('/') { insert - 1 } else { insert };
                    raw.insert_str(before_slash, &extra);
                }
            }
        }
        let chain_for = |nearest: &[_]| {
            let mut chain: Vec<&craft_xml::El> = nearest.to_vec();
            chain.extend(scope.iter().copied());
            chain
        };
        let background = feed_el.elements().filter(|props| props.local() == "backgroundProps").find_map(|props| {
            if !resolves_to_livefeed(props.prefix(), &chain_for(&[props])) {
                return None;
            }
            props.elements().find_map(|child| {
                let mode = deckcraft_model::CameraBackgroundMode::from_xml_name(child.local())?;
                resolves_to_livefeed(child.prefix(), &chain_for(&[child, props])).then(|| deckcraft_model::CameraBackground::new(mode))
            })
        });
        let cameo = deckcraft_model::Cameo { live: true, raw: Some(raw), background, ..Default::default() };
        let duplicate_id = id.is_some_and(|id| all_shape_ids.iter().filter(|other| **other == Some(id)).count() > 1);
        if id.is_none() || duplicate_id || !set_cameo_by_id(shapes, id.unwrap_or(0), cameo.clone()) {
            // The reader keeps a valid in-range cNvPr id, but assigns fresh model IDs when the
            // file id is 0/1, out of range or duplicated on the part. Pictures preserve XML
            // order, so restore by the picture's ordinal only when every p:pic maps to a
            // countable picture/media/model shape; a malformed plain shape breaks the alignment.
            let mut target_count = 0usize;
            deckcraft_model::walk(shapes, &mut |sh, _| {
                if matches!(
                    sh.kind,
                    deckcraft_model::ShapeKind::Picture { .. } | deckcraft_model::ShapeKind::Media(_) | deckcraft_model::ShapeKind::Model3d { .. }
                ) {
                    target_count += 1;
                }
            });
            if target_count == pic_ids.len() {
                let mut counter = 0usize;
                set_cameo_nth_picture(shapes, &mut counter, pic_index, &cameo);
            }
        }
    }
}

/// Private laser-trace extension: PowerPoint ignores it, DeckCraft reads the recording back.
const LASER_EXT_URI: &str = "{D3C4A571-1A5E-4E01-9C11-DEC0A7710001}";
const NS_DC: &str = "https://deckcraft.app/ns/laser";

fn patch_slide_laser(bytes: &[u8], trace: &deckcraft_model::LaserTrace) -> Vec<u8> {
    let mut xml = String::from_utf8_lossy(bytes).into_owned();
    let Some(at) = xml.find("<p:cSld") else { return xml.into_bytes() };
    let Some(end) = xml[at..].find('>') else { return xml.into_bytes() };
    let Some(csld_end) = xml[at..].find("</p:cSld>").map(|i| at + i) else { return xml.into_bytes() };
    let _ = end;
    if find_ns_tag(&xml[at..csld_end], &[], "laser", NS_DC).is_some() {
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
        "<p:ext uri=\"{LASER_EXT_URI}\"><dc:laser xmlns:dc=\"{NS_DC}\" r=\"{}\" g=\"{}\" b=\"{}\">{body}</dc:laser></p:ext>",
        trace.color.r, trace.color.g, trace.color.b
    );
    // `CT_CommonSlideData` keeps one `p:extLst` after `p:spTree`. Reuse it when it exists; only
    // create the list when the slide has none, and never write it before the shape tree.
    let Some(sp_tree) = xml[at..csld_end].find("</p:spTree>").map(|i| at + i) else { return xml.into_bytes() };
    let after = sp_tree + "</p:spTree>".len();
    let tail = &xml[after..csld_end];
    let (insert_at, text) = match tail.find("<p:extLst") {
        Some(i) => {
            let close = tail[i..].find("</p:extLst>").map(|j| i + j).unwrap_or(tail.len());
            (after + close, ext)
        }
        None => (csld_end, format!("<p:extLst>{ext}</p:extLst>")),
    };
    xml.insert_str(insert_at, &text);
    xml.into_bytes()
}

/// The index of the `>` closing the tag that starts at `start`, respecting quoted attribute values.
fn xml_tag_end(xml: &str, start: usize) -> Option<usize> {
    let bytes = xml.as_bytes();
    let mut quote = None;
    for (i, b) in bytes.iter().enumerate().skip(start + 1) {
        match *b {
            b'"' | b'\'' if quote == Some(*b) => quote = None,
            b'"' | b'\'' if quote.is_none() => quote = Some(*b),
            b'>' if quote.is_none() => return Some(i),
            _ => {}
        }
    }
    None
}

/// Record the `xmlns` declarations written on one start tag, returning how many were appended.
fn take_ns_decls(tag: &str, out: &mut Vec<(String, String)>) -> usize {
    let bytes = tag.as_bytes();
    let mut added = 0;
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' {
            break;
        }
        if bytes[i] == b'/' {
            break;
        }
        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let attr = &tag[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            if i < bytes.len() && bytes[i] == b'>' {
                break;
            }
            i = i.max(name_start + 1);
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let Some(quote) = bytes.get(i).copied().filter(|b| *b == b'"' || *b == b'\'') else {
            i = i.max(name_start + 1);
            continue;
        };
        i += 1;
        let value_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        let value = &tag[value_start..i];
        i = (i + 1).min(bytes.len());
        if let Some(prefix) = attr.strip_prefix("xmlns:") {
            out.push((prefix.to_string(), value.to_string()));
            added += 1;
        } else if attr == "xmlns" {
            out.push((String::new(), value.to_string()));
            added += 1;
        }
    }
    added
}

/// One XML attribute value, accepting whitespace around `=` and either quote style.
fn attr_value<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || matches!(bytes[i], b'<' | b'>') {
            if i < bytes.len() && bytes[i] == b'<' {
                i += 1;
                continue;
            }
            break;
        }
        if bytes[i] == b'/' {
            break;
        }
        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let attr = &tag[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            if i < bytes.len() && bytes[i] == b'>' {
                break;
            }
            i = i.max(name_start + 1);
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let Some(quote) = bytes.get(i).copied().filter(|b| *b == b'"' || *b == b'\'') else {
            i = i.max(name_start + 1);
            continue;
        };
        i += 1;
        let value_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        let value = &tag[value_start..i];
        i = (i + 1).min(bytes.len());
        if attr == name {
            return Some(value);
        }
    }
    None
}

fn ns_uri<'a>(scopes: &'a [(String, String)], prefix: &str) -> Option<&'a str> {
    scopes.iter().rev().find(|(p, _)| p == prefix).map(|(_, u)| u.as_str())
}

fn split_qname(qname: &str) -> (&str, &str) {
    qname.split_once(':').map_or(("", qname), |(p, n)| (p, n))
}

/// Find the first start tag whose local name is `local` and whose in-scope prefix resolves to
/// `ns`. Declarations are tracked per element, so a later sibling rebinding a prefix cannot change
/// an earlier element's namespace.
fn find_ns_tag(xml: &str, base: &[(String, String)], local: &str, ns: &str) -> Option<(usize, usize, String, Vec<(String, String)>)> {
    let mut scopes: Vec<(String, String)> = base.to_vec();
    let mut frames: Vec<usize> = Vec::new();
    let mut from = 0;
    while let Some(i) = xml[from..].find('<') {
        let start = from + i;
        let rest = &xml[start + 1..];
        if rest.starts_with("!--") {
            from = xml[start..].find("-->").map_or(xml.len(), |i| start + i + 3);
            continue;
        }
        if rest.starts_with("![CDATA[") {
            from = xml[start..].find("]]>").map_or(xml.len(), |i| start + i + 3);
            continue;
        }
        if rest.starts_with('/') {
            if let Some(n) = frames.pop() {
                scopes.truncate(scopes.len() - n);
            }
            from = start + 1;
            continue;
        }
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            from = start + 1;
            continue;
        }
        let end = xml_tag_end(xml, start)?;
        let inner = &xml[start + 1..end];
        let self_closing = inner.trim_end().ends_with('/');
        let qname = inner.split_whitespace().next().unwrap_or("").trim_end_matches('/');
        let (prefix, name) = split_qname(qname);
        let added = take_ns_decls(inner, &mut scopes);
        frames.push(added);
        if name == local && ns_uri(&scopes, prefix) == Some(ns) {
            return Some((start, end, prefix.to_string(), scopes.clone()));
        }
        if self_closing && let Some(n) = frames.pop() {
            scopes.truncate(scopes.len() - n);
        }
        from = end + 1;
    }
    None
}

/// The start of the end tag that closes `local` in `ns` at or after `from`, tracking element depth
/// and namespace scope: a nested element that rebinds the prefix (or nests another element with
/// the same local name) cannot be mistaken for the outer close.
fn find_ns_close(xml: &str, from: usize, base: &[(String, String)], local: &str, ns: &str) -> Option<usize> {
    let mut scopes: Vec<(String, String)> = base.to_vec();
    let mut frames: Vec<usize> = Vec::new();
    let mut depth = 0usize;
    let mut at = from;
    while let Some(i) = xml[at..].find('<') {
        let start = at + i;
        let rest = &xml[start + 1..];
        if rest.starts_with("!--") {
            at = xml[start..].find("-->").map_or(xml.len(), |i| start + i + 3);
            continue;
        }
        if rest.starts_with("![CDATA[") {
            at = xml[start..].find("]]>").map_or(xml.len(), |i| start + i + 3);
            continue;
        }
        if rest.starts_with('/') {
            let end = xml_tag_end(xml, start)?;
            let qname = xml[start + 2..end].split_whitespace().next().unwrap_or("").trim_end_matches('/');
            let (prefix, name) = split_qname(qname);
            if depth == 0 {
                if name == local && ns_uri(&scopes, prefix) == Some(ns) {
                    return Some(start);
                }
                at = start + 2;
                continue;
            }
            depth -= 1;
            if let Some(n) = frames.pop() {
                scopes.truncate(scopes.len() - n);
            }
            at = end + 1;
            continue;
        }
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            at = start + 1;
            continue;
        }
        let end = xml_tag_end(xml, start)?;
        let inner = &xml[start + 1..end];
        let self_closing = inner.trim_end().ends_with('/');
        let added = take_ns_decls(inner, &mut scopes);
        if self_closing {
            scopes.truncate(scopes.len() - added);
        } else {
            frames.push(added);
            depth += 1;
        }
        at = end + 1;
    }
    None
}

/// Every `pt` in `ns` inside the laser body `xml[..close]`, walking once with one namespace
/// stack: a wrapper inside the laser element that declares the prefix once stays in scope for
/// each of its points instead of being forgotten after the first match.
fn read_laser_points(xml: &str, body_start: usize, close: usize, base: &[(String, String)]) -> Vec<deckcraft_model::LaserSample> {
    let mut scopes: Vec<(String, String)> = base.to_vec();
    let mut frames: Vec<usize> = Vec::new();
    let mut points = Vec::new();
    let mut from = body_start;
    let body = &xml[..close.min(xml.len())];
    while from < body.len() {
        let Some(i) = body[from..].find('<') else { break };
        let start = from + i;
        let rest = &body[start + 1..];
        if rest.starts_with("!--") {
            from = body[start..].find("-->").map_or(body.len(), |i| start + i + 3);
            continue;
        }
        if rest.starts_with("![CDATA[") {
            from = body[start..].find("]]>").map_or(body.len(), |i| start + i + 3);
            continue;
        }
        if rest.starts_with('/') {
            if let Some(n) = frames.pop() {
                scopes.truncate(scopes.len() - n);
            }
            from = start + 1;
            continue;
        }
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            from = start + 1;
            continue;
        }
        let Some(end) = xml_tag_end(body, start) else { break };
        let inner = &body[start + 1..end];
        let self_closing = inner.trim_end().ends_with('/');
        let qname = inner.split_whitespace().next().unwrap_or("").trim_end_matches('/');
        let (prefix, name) = split_qname(qname);
        let added = take_ns_decls(inner, &mut scopes);
        if name == "pt" && ns_uri(&scopes, prefix) == Some(NS_DC) {
            let pt = &body[start..=end];
            let number = |name: &str| -> Option<f64> { attr_value(pt, name).and_then(|v| v.parse::<f64>().ok()) };
            if let (Some(x), Some(y)) = (number("x").filter(|v| v.is_finite()), number("y").filter(|v| v.is_finite())) {
                let t_ms = number("t").unwrap_or(0.0).min(3_600_000.0) as u32;
                points.push(deckcraft_model::LaserSample { x, y, t_ms });
            }
        }
        if self_closing {
            scopes.truncate(scopes.len() - added);
        } else {
            frames.push(added);
        }
        from = end + 1;
    }
    points
}

fn read_slide_laser(bytes: &[u8]) -> Option<deckcraft_model::LaserTrace> {
    let xml = String::from_utf8_lossy(bytes);
    // Match by namespace, not by a literal prefix: a processor may rename the prefix and keep the
    // extension's namespace URI, and a sibling may rebind `dc` for another URI.
    let (start, tag_end, _, scope) = find_ns_tag(&xml, &[], "laser", NS_DC)?;
    if xml[start..=tag_end].trim_end().ends_with("/>") {
        return None;
    }
    let tag = &xml[start..=tag_end];
    let attr = |name: &str| -> u8 { attr_value(tag, name).and_then(|v| v.parse::<u16>().ok()).map(|v| v.min(255) as u8).unwrap_or(255) };
    let color = deckcraft_model::Rgba::rgb(attr("r"), attr("g"), attr("b"));
    let body_start = tag_end + 1;
    let close = find_ns_close(&xml, body_start, &scope, "laser", NS_DC).unwrap_or(xml.len());
    let mut points = read_laser_points(&xml, body_start, close, &scope);
    points.sort_by_key(|p| p.t_ms);
    (!points.is_empty()).then_some(deckcraft_model::LaserTrace { color, points })
}

#[cfg(test)]
mod laser_read_tests {
    use super::*;

    /// A renamed namespace prefix keeps the stored recording readable; matching the literal `dc`
    /// prefix would silently drop the laser trace on import.
    #[test]
    fn the_laser_reader_matches_the_namespace_not_the_prefix() {
        let xml = format!(
            "<p:sld xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:zz=\"{NS_DC}\"><p:cSld><p:extLst><p:ext uri=\"{LASER_EXT_URI}\"><zz:laser r=\"12\" g=\"34\" b=\"56\"><zz:pt x=\"10.0\" y=\"20.0\" t=\"500\"/><zz:pt x=\"11.0\" y=\"21.0\" t=\"600\"/></zz:laser></p:ext></p:extLst></p:cSld></p:sld>"
        );
        let trace = read_slide_laser(xml.as_bytes()).expect("renamed prefix still imports");
        assert_eq!(trace.color, deckcraft_model::Rgba::rgb(12, 34, 56));
        assert_eq!(trace.points.len(), 2);
        assert_eq!(trace.points[1].t_ms, 600);
    }

    #[test]
    fn a_self_closing_laser_element_imports_no_trace() {
        let xml = format!(
            "<p:sld xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:dc=\"{NS_DC}\"><p:cSld><p:extLst><p:ext uri=\"{LASER_EXT_URI}\"><dc:laser r=\"1\" g=\"2\" b=\"3\"/><dc:laser><dc:pt x=\"1\" y=\"2\" t=\"3\"/></dc:laser></p:ext></p:extLst></p:cSld></p:sld>"
        );
        assert!(read_slide_laser(xml.as_bytes()).is_none());
    }

    /// A nested element that rebinds the laser prefix cannot end the outer laser early: the point
    /// after the wrapper still belongs to the recorded trace.
    #[test]
    fn a_nested_prefix_rebinding_does_not_end_the_laser() {
        let xml = format!(
            "<p:sld xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:cSld><p:extLst><p:ext uri=\"{LASER_EXT_URI}\"><dc:laser xmlns:dc=\"{NS_DC}\" r=\"1\" g=\"2\" b=\"3\"><wrap xmlns:dc=\"urn:vendor\"><dc:laser></dc:laser></wrap><dc:pt x=\"1\" y=\"2\" t=\"3\"/></dc:laser></p:ext></p:extLst></p:cSld></p:sld>"
        );
        let trace = read_slide_laser(xml.as_bytes()).expect("the genuine point still imports");
        assert_eq!(trace.points.len(), 1, "the outer laser kept its point");
        assert_eq!((trace.points[0].x, trace.points[0].y, trace.points[0].t_ms), (1.0, 2.0, 3));
    }

    /// A non-finite coordinate (NaN or an overflowing exponent) is skipped; the finite points of
    /// the same trace still import.
    #[test]
    fn non_finite_laser_points_are_skipped() {
        let xml = format!(
            "<p:sld xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:cSld><p:extLst><p:ext uri=\"{LASER_EXT_URI}\"><dc:laser xmlns:dc=\"{NS_DC}\" r=\"1\" g=\"2\" b=\"3\"><dc:pt x=\"NaN\" y=\"1\" t=\"1\"/><dc:pt x=\"1e400\" y=\"2\" t=\"2\"/><dc:pt x=\"3\" y=\"4\" t=\"3\"/></dc:laser></p:ext></p:extLst></p:cSld></p:sld>"
        );
        let trace = read_slide_laser(xml.as_bytes()).expect("the finite point imports");
        assert_eq!(trace.points.len(), 1, "non-finite points are skipped: {:?}", trace.points);
        assert_eq!((trace.points[0].x, trace.points[0].y, trace.points[0].t_ms), (3.0, 4.0, 3));
    }

    /// A namespace declared on a wrapper inside the laser element stays in scope for every point
    /// it contains, not just the first the scanner happens to match.
    #[test]
    fn a_wrapper_namespace_scope_covers_every_laser_point() {
        let xml = format!(
            "<p:sld xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:cSld><p:extLst><p:ext uri=\"{LASER_EXT_URI}\"><dc:laser xmlns:dc=\"{NS_DC}\" r=\"12\" g=\"34\" b=\"56\"><wrap xmlns:zz=\"{NS_DC}\"><zz:pt x=\"10.0\" y=\"20.0\" t=\"500\"/><zz:pt x=\"11.0\" y=\"21.0\" t=\"600\"/></wrap></dc:laser></p:ext></p:extLst></p:cSld></p:sld>"
        );
        let trace = read_slide_laser(xml.as_bytes()).expect("wrapper-scoped points still import");
        assert_eq!(trace.points.len(), 2, "both points inside the wrapper are imported");
        assert_eq!((trace.points[0].x, trace.points[1].t_ms), (10.0, 600));
    }
}
#[cfg(test)]
mod cameo_scope_tests {
    use super::*;

    /// A live-feed prefix declared on an enclosing group is in scope for the background mode and
    /// is copied onto the retained feed element so export keeps it bound.
    #[test]
    fn a_background_prefix_declared_on_an_enclosing_group_resolves() {
        let xml = format!(
            "<p:sld xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><p:cSld><p:spTree><p:grpSp xmlns:lf=\"{NS_ALF}\"><p:pic><p:nvPicPr><p:cNvPr id=\"2\" name=\"Camera 1\"/><p:cNvPicPr><a:extLst><a:ext uri=\"{LIVE_FEED_URI}\"><lf:liveFeedProps><lf:backgroundProps><lf:Blur/></lf:backgroundProps></lf:liveFeedProps></a:ext></a:extLst></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:spPr/></p:pic></p:grpSp></p:spTree></p:cSld></p:sld>"
        );
        let mut shapes = vec![deckcraft_model::Shape {
            id: deckcraft_model::ShapeId(2),
            kind: deckcraft_model::ShapeKind::Picture { fill: Default::default() },
            ..Default::default()
        }];
        apply_cameo(xml.as_bytes(), &mut shapes);
        let cameo = shapes[0].cameo.clone().expect("the live-feed marker is read");
        assert_eq!(
            cameo.background.map(|b| b.mode),
            Some(deckcraft_model::CameraBackgroundMode::Blur),
            "the prefix declared on the group resolves the background mode"
        );
        let raw = cameo.raw.expect("the retained feed");
        assert!(raw.contains("xmlns:lf="), "the inherited binding is kept on the retained feed: {raw}");
    }

    /// Two Cameos under different enclosing groups each resolve their own ancestor chain and
    /// namespace declaration from the single path collection.
    #[test]
    fn separate_cameo_groups_keep_their_own_ancestor_chains() {
        let pik = |id: u32, props: &str| {
            format!(
                r#"<p:pic><p:nvPicPr><p:cNvPr id="{id}" name="Camera {id}"/><p:cNvPicPr><a:extLst><a:ext uri="{LIVE_FEED_URI}"><lf:liveFeedProps><lf:backgroundProps><lf:{props}/></lf:backgroundProps></lf:liveFeedProps></a:ext></a:extLst></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:spPr/></p:pic>"#
            )
        };
        let xml = format!(
            r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:grpSp xmlns:lf="{NS_ALF}">{}</p:grpSp><p:grpSp><p:grpSp xmlns:lf="{NS_ALF}">{}</p:grpSp></p:grpSp></p:spTree></p:cSld></p:sld>"#,
            pik(2, "Blur"),
            pik(3, "Custom"),
        );
        let mut shapes: Vec<deckcraft_model::Shape> = [2u32, 3]
            .into_iter()
            .map(|id| deckcraft_model::Shape {
                id: deckcraft_model::ShapeId(id),
                kind: deckcraft_model::ShapeKind::Picture { fill: Default::default() },
                ..Default::default()
            })
            .collect();
        apply_cameo(xml.as_bytes(), &mut shapes);
        let first = shapes[0].cameo.clone().expect("the first Cameo is read");
        let second = shapes[1].cameo.clone().expect("the second Cameo is read");
        assert_eq!(first.background.as_ref().map(|b| b.mode), Some(deckcraft_model::CameraBackgroundMode::Blur));
        assert_eq!(second.background.as_ref().map(|b| b.mode), Some(deckcraft_model::CameraBackgroundMode::Custom));
        for cameo in [&first, &second] {
            let raw = cameo.raw.as_deref().expect("the retained feed");
            assert!(raw.contains("xmlns:lf="), "each Cameo keeps its own enclosing group's binding: {raw}");
        }
    }
}

fn post_import_timing(bytes: &[u8], pres: &mut Presentation) {
    let need_builds = has_unfolded_paragraph_builds(pres);
    let need_media = pres.slides.iter().any(|s| has_media_shapes(&s.shapes));
    let need_ole = pres.slides.iter().any(|s| has_unpreviewed_ole_shapes(&s.shapes));
    // Cameo markers live in `p:cNvPicPr/a:extLst`, which the shared reader does not interpret:
    // scan every slide for them even when no timing/ole patch is needed.
    let need_cameo = true;
    if !need_builds && !need_media && !need_ole && !need_cameo {
        return;
    }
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
    let Some(list) = pres_el.child(craft_xml::Local("sldIdLst")) else {
        return;
    };
    for (i, s) in list.children(craft_xml::Local("sldId")).take(MAX_SLIDE_ENTRIES).enumerate() {
        let Some(target) = s.attr_local("r:id").and_then(|rid| pres_rels.target(rid)).map(str::to_string) else { continue };
        let Ok(Some(sb)) = pkg.read_limited(&target, craft_pptx::MAX_XML_PART as u64) else { continue };
        let Ok(se) = craft_drawingml::xmlx::parse(&sb) else { continue };
        if need_ole && pres.slides.get(i).is_some_and(|sl| has_unpreviewed_ole_shapes(&sl.shapes)) {
            apply_ole_vml_previews(&mut pkg, &target, &se, pres, i);
        }
        let Some(slide_arc) = pres.slides.get_mut(i) else { break };
        if need_cameo {
            apply_cameo(&sb, &mut std::sync::Arc::make_mut(slide_arc).shapes);
        }
        if let Some(trace) = read_slide_laser(&sb) {
            std::sync::Arc::make_mut(slide_arc).laser = Some(trace);
        }
        let Some(timing) = se.child(craft_xml::Local("timing")) else { continue };
        if need_media && has_media_shapes(&slide_arc.shapes) {
            apply_media_timing(timing, &mut std::sync::Arc::make_mut(slide_arc).shapes);
        }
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
    if !clip.video && clip.narration {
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

fn patch_exported_slides(p: &Presentation, bytes: Vec<u8>) -> Result<Vec<u8>, PptxError> {
    let slide_media: Vec<Vec<(u32, &deckcraft_model::MediaClip)>> = p.slides.iter().map(|s| collect_export_media(&s.shapes)).collect();
    let slide_grp_pics: Vec<std::collections::HashSet<u32>> = p.slides.iter().map(|s| collect_grp_fill_pic_spids(&s.shapes)).collect();
    let slide_adjs: Vec<Vec<(u32, &[f64])>> = p.slides.iter().map(|s| collect_large_geom_adjs(&s.shapes)).collect();
    let slide_cameos: Vec<Vec<(u32, deckcraft_model::Cameo)>> = p
        .slides
        .iter()
        .map(|s| {
            let mut out = Vec::new();
            collect_cameos(&s.shapes, &mut out);
            out
        })
        .collect();
    if slide_media.iter().all(Vec::is_empty)
        && slide_grp_pics.iter().all(std::collections::HashSet::is_empty)
        && slide_adjs.iter().all(Vec::is_empty)
        && slide_cameos.iter().all(Vec::is_empty)
        && p.slides.iter().all(|s| s.laser.is_none())
    {
        return Ok(bytes);
    }
    let pkg = craft_opc::Package::open(&bytes, &craft_pptx::LIMITS).map_err(|e| PptxError::Write(e.to_string()))?;
    let root_rels = pkg.rels("");
    let pres_path = root_rels.first("officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "ppt/presentation.xml".into());
    let pres_rels = pkg.rels(&pres_path);
    let mut patches: std::collections::HashMap<String, Vec<u8>> = std::collections::HashMap::new();
    if let Some(pres_bytes) = pkg.get(&pres_path)
        && let Ok(pres_el) = craft_drawingml::xmlx::parse(pres_bytes)
        && let Some(list) = pres_el.child(craft_xml::Local("sldIdLst"))
    {
        for (i, s) in list.children(craft_xml::Local("sldId")).enumerate() {
            let media = slide_media.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let grp_pics = slide_grp_pics.get(i);
            let adjs = slide_adjs.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let need_grp = grp_pics.is_some_and(|g| !g.is_empty());
            if media.is_empty()
                && !need_grp
                && adjs.is_empty()
                && slide_cameos.get(i).is_none_or(Vec::is_empty)
                && p.slides.get(i).and_then(|sl| sl.laser.as_ref()).is_none()
            {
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
                let cameos = slide_cameos.get(i).map(Vec::as_slice).unwrap_or(&[]);
                if !cameos.is_empty() {
                    patched = patch_slide_cameo(&patched, cameos);
                }
                if let Some(trace) = p.slides.get(i).and_then(|sl| sl.laser.as_ref()) {
                    patched = patch_slide_laser(&patched, trace);
                }
                patches.insert(target.to_string(), patched);
            }
        }
    }
    if patches.is_empty() {
        return Ok(bytes);
    }
    let entries: Vec<(String, Vec<u8>)> = pkg
        .names()
        .filter_map(|name| {
            let data = patches.remove(name).or_else(|| pkg.get(name).map(<[u8]>::to_vec))?;
            Some((name.to_string(), data))
        })
        .collect();
    craft_opc::zip_entries(&entries).map_err(|e| PptxError::Write(e.to_string()))
}

/// Write a `.pptx` package.
pub fn export(p: &Presentation) -> Result<Vec<u8>, PptxError> {
    check_table_caps(p)?;
    let bytes = craft_pptx::export(&craft_presentation(p), &DeckDefaults)?;
    patch_exported_slides(p, bytes)
}

/// Write a package for `ext`: `potx` (template) and `ppsx` (slide show) differ from the main
/// part's content type.
pub fn export_as(p: &Presentation, ext: &str) -> Result<Vec<u8>, PptxError> {
    check_table_caps(p)?;
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    let bytes = craft_pptx::export_as(&craft_presentation(p), &DeckDefaults, &ext)?;
    patch_exported_slides(p, bytes)
}

/// The presentation as the shared writer takes it, with a Cameo's SVG placeholder marked so the
/// writer emits it as `asvg:svgBlip` instead of an ordinary picture.
fn craft_presentation(p: &Presentation) -> craft_pptx::Presentation {
    let mut craft = convert::pres_to_craft(p);
    convert::mark_cameo_svg(p, &mut craft);
    craft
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
mod group_fill_roundtrip_tests {
    use std::io::Read;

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
        let png = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        let media = p.add_media("t.png", "image/png", png.clone()).expect("media");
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
        let bytes = crate::export(&p).expect("export");
        // The markers themselves must be in the exported slide XML, not only in the
        // reimported model: an exporter writing a:noFill for the members could still
        // pass the round trip below if the importer reconstructed Fill::Group for them.
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.clone())).expect("exported package");
        let mut xml = String::new();
        z.by_name("ppt/slides/slide1.xml").expect("slide part").read_to_string(&mut xml).expect("slide xml");
        // Inspect the markers through the parsed XML tree, scoped to the group's
        // direct children: string splitting on exact tag spellings would miss a
        // member whose p:sp tag gained an attribute, and a slice running to the
        // end of the slide would count a later sibling shape as a member. The
        // slide's own root grpSpPr and its layout placeholders are not inside
        // the group element, so they cannot be mistaken for its fills.
        let doc = crate::parse_xml(xml.as_bytes()).expect("the slide XML parses");
        let sp_tree = doc.root.path(&["cSld", "spTree"]).expect("the slide has a spTree");
        let grp = sp_tree.children_named("grpSp").next().expect("the group is written as a grpSp child of the spTree");
        let grp_sp_pr = grp.child("grpSpPr").expect("the group's grpSpPr");
        assert!(grp_sp_pr.child("blipFill").is_some(), "the group's picture fill is a:blipFill in its grpSpPr: {}", grp_sp_pr.to_xml());
        assert!(grp_sp_pr.child("grpFill").is_none(), "the group's grpSpPr carries no a:grpFill: {}", grp_sp_pr.to_xml());
        let members: Vec<_> = grp.children_named("sp").collect();
        assert_eq!(members.len(), 2, "both members are direct p:sp children of the group: {xml}");
        for m in &members {
            let sp_pr = m.child("spPr").expect("a member's spPr");
            assert!(sp_pr.child("grpFill").is_some(), "each member's spPr carries a:grpFill: {}", sp_pr.to_xml());
        }
        let rt = crate::import(&bytes).expect("import");
        let g = rt.slides[0].shapes.iter().find(|s| matches!(s.kind, ShapeKind::Group { .. })).expect("the group survives");
        let Some(Fill::Picture(pic)) = &g.fill else { panic!("the group keeps its picture fill, got {:?}", g.fill) };
        assert!(matches!(pic.mode, PictureMode::Stretch { .. }), "the fill stays a stretch, not a tile");
        let item = rt.media.iter().find(|m| m.id == pic.media).expect("the media the fill names");
        assert_eq!(*item.data, png, "the media bytes survive the round trip");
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
