//! PPTX import and export: Office Open XML PresentationML / DrawingML, delegated to the shared
//! `craft-pptx` crate.
//!
//! [`import`] reads a package leniently (unknown parts are skipped, malformed parts are logged and
//! ignored, every size and depth is bounded) into the DeckCraft model; [`export`] writes a valid
//! package that PowerPoint opens without repair.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod audio;
mod cfb;
mod convert;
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

fn apply_media_timing(timing: &craft_xml::El, shapes: &mut [Shape], ids: &std::collections::HashMap<u32, deckcraft_model::ShapeId>) {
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
        let shape_id = ids.get(&spid).copied().unwrap_or(deckcraft_model::ShapeId(spid));
        let Some(ShapeKind::Media(clip)) = deckcraft_model::find_shape_mut(shapes, shape_id).map(|s| &mut s.kind) else {
            continue;
        };
        if !clip.video && node.attr_local("isNarration").is_some_and(|v| v == "1" || v == "true") {
            clip.narration = true;
        }
        if cm.child(craft_xml::Local("cTn")).and_then(|c| c.attr_local("fill")) == Some("remove") {
            clip.rewind = true;
        }
        if cm.attr_local("numSld").and_then(craft_xml::value::to_u32_lossy).is_some_and(|n| n > 1) {
            clip.play_across_slides = true;
        }
        if !deferred
            && let Some(cond) = cm.path(&[craft_xml::Local("cTn"), craft_xml::Local("stCondLst"), craft_xml::Local("cond")])
            && cond.attr_local("evt").is_none()
            && let Some(delay) = timing_ms(cond, "delay")
        {
            clip.autoplay = true;
            clip.start_delay_ms = Some(delay);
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
                && let Some(ShapeKind::Media(clip)) =
                    deckcraft_model::find_shape_mut(shapes, ids.get(&spid).copied().unwrap_or(deckcraft_model::ShapeId(spid))).map(|s| &mut s.kind)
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
        ShapeKind::Opaque { xml, preview: None, .. } => opaque_xml_has_ole_object(xml),
        ShapeKind::Group { children, .. } => has_unpreviewed_ole_shapes(children),
        _ => false,
    })
}

fn opaque_xml_has_ole_object(xml: &str) -> bool {
    craft_drawingml::xmlx::parse(xml.as_bytes()).is_ok_and(|element| {
        element.name.rsplit_once(':').map_or(element.name.as_str(), |(_, local)| local) == "oleObj"
            || element.find(craft_xml::Local("oleObj")).is_some()
    })
}

#[cfg(test)]
mod ole_reparse_guard_tests {
    use super::opaque_xml_has_ole_object;

    #[test]
    fn identifies_ole_by_local_element_name_across_prefixes_and_nesting() {
        assert!(opaque_xml_has_ole_object(r#"<p:graphicFrame xmlns:p="urn:p"><p:graphic><q:oleObj xmlns:q="urn:q"/></p:graphic></p:graphicFrame>"#));
        assert!(opaque_xml_has_ole_object(r#"<q:oleObj xmlns:q="urn:q"/>"#));
    }

    #[test]
    fn ignores_other_opaque_xml_and_text_that_mentions_oleobj() {
        assert!(!opaque_xml_has_ole_object(r#"<dgm:relIds xmlns:dgm="urn:dgm"/>"#));
        assert!(!opaque_xml_has_ole_object(r#"<shape title="oleObj"/>"#));
        assert!(!opaque_xml_has_ole_object(r#"<shape>oleObj</shape>"#));
    }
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
    // The conditional markers are ASCII only after the XML encoding has been normalized.
    let utf8 = craft_xml::to_utf8(&raw);
    let cleaned = strip_vml_conditionals(&utf8);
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

/// The content type for a media part: the package's `[Content_Types].xml` declaration when it has
/// one, else the extension's image type, else `application/octet-stream`. The fallback mirrors the
/// image entries of `craft-pptx`'s `mime_for`, which is not public.
fn media_content_type<'a>(part: &str, declared: Option<&'a str>) -> &'a str {
    if let Some(ct) = declared.filter(|ct| !ct.is_empty()) {
        return ct;
    }
    match part.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("") {
        e if e.eq_ignore_ascii_case("png") => "image/png",
        e if e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg") || e.eq_ignore_ascii_case("jpe") => "image/jpeg",
        e if e.eq_ignore_ascii_case("gif") => "image/gif",
        e if e.eq_ignore_ascii_case("bmp") => "image/bmp",
        e if e.eq_ignore_ascii_case("tif") || e.eq_ignore_ascii_case("tiff") => "image/tiff",
        e if e.eq_ignore_ascii_case("svg") => "image/svg+xml",
        e if e.eq_ignore_ascii_case("emf") => "image/x-emf",
        e if e.eq_ignore_ascii_case("wmf") => "image/x-wmf",
        e if e.eq_ignore_ascii_case("webp") => "image/webp",
        _ => "application/octet-stream",
    }
}

fn apply_ole_vml_previews(
    pkg: &mut craft_opc::LazyPackage,
    types: &craft_opc::ContentTypes,
    slide_path: &str,
    se: &craft_xml::El,
    pres: &mut Presentation,
    slide_idx: usize,
    ids: &std::collections::HashMap<u32, deckcraft_model::ShapeId>,
) {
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
    for (source_id, spid) in ole_spids {
        let model_id = ids.get(&source_id).copied().unwrap_or(deckcraft_model::ShapeId(source_id));
        let needs_preview = pres
            .slides
            .get(slide_idx)
            .and_then(|sl| deckcraft_model::find_shape(&sl.shapes, model_id))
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
        let ct = media_content_type(&img_target, types.of(&img_target));
        let Some(media_id) = pres.add_media(&name, ct, img_bytes) else {
            continue;
        };
        if let Some(slide_arc) = pres.slides.get_mut(slide_idx)
            && let Some(sh) = deckcraft_model::find_shape_mut(&mut std::sync::Arc::make_mut(slide_arc).shapes, model_id)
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

/// PowerPoint 2010 laser-pointer colour (`p14:laserClr` in `p:showPr/p:extLst`).
const LASER_CLR_URI: &str = "{EC167BDD-8182-4AB7-AECC-EB403E3ABB37}";
const NS_P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";

const DRAWINGML_NS: [&str; 2] = ["http://schemas.openxmlformats.org/drawingml/2006/main", "http://purl.oclc.org/ooxml/drawingml/main"];
const REL_NS: [&str; 2] =
    ["http://schemas.openxmlformats.org/officeDocument/2006/relationships", "http://purl.oclc.org/ooxml/officeDocument/relationships"];
const SVG_NS: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";
const PRESENTATIONML_NS: [&str; 2] = ["http://schemas.openxmlformats.org/presentationml/2006/main", "http://purl.oclc.org/ooxml/presentationml/main"];

fn in_ns(uri: Option<&str>, namespaces: &[&str]) -> bool {
    uri.is_some_and(|u| namespaces.contains(&u))
}

fn split_name(name: &str) -> (&str, &str) {
    name.split_once(':').unwrap_or(("", name))
}

/// Namespace declarations in scope while walking XML events.
#[derive(Default)]
struct XmlNamespaces {
    scopes: Vec<Vec<(String, String)>>,
}

impl XmlNamespaces {
    fn push(&mut self, attrs: &[(String, String)]) {
        let mut decls = Vec::new();
        for (key, value) in attrs {
            if key == "xmlns" {
                decls.push((String::new(), value.clone()));
            } else if let Some(prefix) = key.strip_prefix("xmlns:") {
                decls.push((prefix.to_string(), value.clone()));
            }
        }
        self.scopes.push(decls);
    }

    fn pop(&mut self) {
        self.scopes.pop();
    }

    fn uri<'a>(&'a self, prefix: &str) -> Option<&'a str> {
        if prefix == "xml" {
            return Some(craft_xml::XML_NS);
        }
        // Innermost scope first: a wrapper that rebinds a prefix shadows the root's binding.
        let mut found = None;
        for scope in self.scopes.iter().rev() {
            for (declared, uri) in scope {
                if declared == prefix {
                    found = Some(uri.as_str());
                }
            }
            if found.is_some() {
                break;
            }
        }
        found
    }

    /// The prefix bound to one of `namespaces` in the innermost scope that binds it; an attribute
    /// cannot use the default namespace, so an empty prefix never counts.
    fn prefix_for<'a>(&'a self, namespaces: &[&str]) -> Option<&'a str> {
        for scope in self.scopes.iter().rev() {
            for (declared, uri) in scope {
                if !declared.is_empty() && namespaces.contains(&uri.as_str()) {
                    return Some(declared.as_str());
                }
            }
        }
        None
    }
}

/// The shared DrawingML reader requires the picture's media on `a:blip`; a Cameo SVG keeps it
/// only in `asvg:svgBlip` inside the blip's extension list. Copy the reference onto `a:blip`
/// before handing the package to the shared importer. A token walk skips comments and CDATA,
/// resolves prefixes by namespace, and builds the patched slide in one pass.
fn normalize_cameo_svg_blips(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut pkg = craft_opc::LazyPackage::open(bytes, &craft_pptx::LIMITS).ok()?;
    let root_rels = pkg.rels("").unwrap_or_default();
    let pres_path = root_rels.first("officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "ppt/presentation.xml".into());
    let pres_bytes = pkg.read_limited(&pres_path, craft_pptx::MAX_XML_PART as u64).ok()??;
    let pres_el = craft_drawingml::xmlx::parse(&pres_bytes).ok()?;
    let pres_rels = pkg.rels(&pres_path).unwrap_or_default();
    let list = pres_el.child(craft_xml::Local("sldIdLst"))?;
    let mut patches: std::collections::HashMap<String, Vec<u8>> = std::collections::HashMap::new();
    for s in list.children(craft_xml::Local("sldId")).take(MAX_SLIDE_ENTRIES) {
        let Some(target) = s.attr_local("r:id").and_then(|rid| pres_rels.target(rid)).map(str::to_string) else { continue };
        let Ok(Some(sb)) = pkg.read_limited(&target, craft_pptx::MAX_XML_PART as u64) else { continue };
        let Ok(xml) = std::str::from_utf8(&sb) else { continue };
        let Some(patched) = normalize_slide_cameo_blips(xml) else { continue };
        if patched.as_bytes() != sb.as_slice() {
            patches.insert(target, patched.into_bytes());
        }
    }
    if patches.is_empty() {
        return None;
    }
    let full = craft_opc::Package::open(bytes, &craft_pptx::LIMITS).ok()?;
    let entries: Vec<(String, Vec<u8>)> = full
        .names()
        .filter_map(|name| {
            let data = patches.remove(name).or_else(|| full.get(name).map(<[u8]>::to_vec))?;
            Some((name.to_string(), data))
        })
        .collect();
    craft_opc::zip_entries(&entries).ok()
}

fn normalize_slide_cameo_blips(xml: &str) -> Option<String> {
    struct Blip {
        insert_at: Option<usize>,
        has_reference: bool,
        svg_reference: Option<(String, String)>,
        /// The prefix the relationships namespace has in this blip's own scope.
        rel_prefix: Option<String>,
    }
    let mut events = craft_xml::Options::default().events(xml.as_bytes());
    let mut namespaces = XmlNamespaces::default();
    let mut blips: Vec<Blip> = Vec::new();
    let mut edits: Vec<(usize, String)> = Vec::new();
    loop {
        let event = match events.next() {
            Ok(Some(event)) => event,
            Ok(None) => break,
            Err(_) => return None,
        };
        let span = events.span();
        match event {
            craft_xml::Event::Start { name, attrs } => {
                namespaces.push(&attrs);
                let (prefix, local) = split_name(&name);
                let uri = namespaces.uri(prefix);
                if in_ns(uri, &DRAWINGML_NS) && local == "blip" {
                    let raw = xml.get(span.clone())?;
                    let self_closing = raw.trim_end().ends_with("/>");
                    let has_reference = attrs.iter().any(|(key, _)| {
                        let (ap, alocal) = split_name(key);
                        in_ns(namespaces.uri(ap), &REL_NS) && matches!(alocal, "embed" | "link")
                    });
                    let insert_at = (!self_closing && raw.ends_with('>')).then_some(span.end - 1);
                    let rel_prefix = namespaces.prefix_for(&REL_NS).map(str::to_string);
                    blips.push(Blip { insert_at, has_reference, svg_reference: None, rel_prefix });
                } else if uri == Some(SVG_NS)
                    && local == "svgBlip"
                    && let Some(blip) = blips.last_mut()
                {
                    for (key, value) in &attrs {
                        let (ap, alocal) = split_name(key);
                        if in_ns(namespaces.uri(ap), &REL_NS) && matches!(alocal, "embed" | "link") && !value.is_empty() {
                            blip.svg_reference = Some((key.clone(), value.clone()));
                            break;
                        }
                    }
                }
            }
            craft_xml::Event::End { name } => {
                let (prefix, local) = split_name(&name);
                let uri = namespaces.uri(prefix);
                if in_ns(uri, &DRAWINGML_NS)
                    && local == "blip"
                    && let Some(blip) = blips.pop()
                    && let Some(insert_at) = blip.insert_at
                    && !blip.has_reference
                    && let Some((key, value)) = blip.svg_reference
                {
                    // The reference is copied onto the parent `a:blip`, where the prefix the
                    // `asvg:svgBlip` used may not be bound: name it with one that is in scope there.
                    let name = match (&blip.rel_prefix, split_name(&key)) {
                        (Some(prefix), (_, local)) => format!("{prefix}:{local}"),
                        (None, _) => key,
                    };
                    edits.push((insert_at, format!(" {name}=\"{}\"", craft_xml::esc_attr(&value))));
                }
                namespaces.pop();
            }
            _ => {}
        }
    }
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|(at, _)| *at);
    let mut out = String::with_capacity(xml.len() + edits.iter().map(|(_, insert)| insert.len()).sum::<usize>());
    let mut last = 0;
    for (at, insert) in edits {
        let mut at = at.min(xml.len());
        if !xml.is_char_boundary(at) {
            at = xml.floor_char_boundary(at);
        }
        out.push_str(&xml[last..at]);
        out.push_str(&insert);
        last = at;
    }
    out.push_str(&xml[last..]);
    Some(out)
}

/// A Cameo SVG blip is written without an `r:embed` on `a:blip` itself: PowerPoint keeps the
/// placeholder in `asvg:svgBlip` inside the blip's extension list.
fn strip_cameo_svg_blip_embed(xml: &mut String, id: u32) {
    let marker = format!("<p:cNvPr id=\"{id}\"");
    let Some(at) = xml.find(&marker) else { return };
    let Some(pic_open) = xml[..at].rfind("<p:pic") else { return };
    let Some(pic_close) = xml[at..].find("</p:pic>").map(|i| at + i) else { return };
    let mut from = pic_open;
    while from < pic_close {
        let Some(rel) = xml[from..pic_close].find("<a:blip") else { return };
        let start = from + rel;
        let name_end = start + "<a:blip".len();
        if !xml.as_bytes().get(name_end).is_some_and(|b| matches!(b, b' ' | b'>' | b'/')) {
            from = name_end;
            continue;
        }
        let Some(open_rel) = xml[start..pic_close].find('>') else { return };
        let open_end = start + open_rel;
        let open = xml[start..=open_end].to_string();
        if open.trim_end().ends_with("/>") {
            from = open_end + 1;
            continue;
        }
        let Some(close_rel) = xml[open_end + 1..pic_close].find("</a:blip>") else { return };
        let close = open_end + 1 + close_rel;
        if !xml[open_end + 1..close].contains("svgBlip") {
            from = close + "</a:blip>".len();
            continue;
        }
        if let Some(attr_rel) = open.find("r:embed=\"") {
            let val_start = attr_rel + "r:embed=\"".len();
            if let Some(q) = open[val_start..].find('"') {
                let attr_start = if attr_rel > 0 && open.as_bytes()[attr_rel - 1] == b' ' { attr_rel - 1 } else { attr_rel };
                let attr_end = val_start + q + 1;
                xml.replace_range(start + attr_start..start + attr_end, "");
            }
        }
        return;
    }
}

fn collect_cameos(shapes: &[deckcraft_model::Shape], out: &mut Vec<(u32, deckcraft_model::Cameo)>) {
    for s in shapes {
        if let Some(c) = s.cameo.clone() {
            out.push((s.id.0, c));
        }
        if let deckcraft_model::ShapeKind::Group { children, .. } = &s.kind {
            collect_cameos(children, out);
        }
    }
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

/// Whether every prefix a kept feed uses is declared inside the feed itself. A raw feed is only
/// safe to splice when it parses as one `liveFeedProps` root, carries those declarations, has no
/// relationship reference and no markup that could close the wrapping `a:ext`.
fn safe_feed(raw: &str) -> bool {
    if raw.contains("a:ext") {
        return false;
    }
    let Ok(doc) = craft_drawingml::xmlx::parse(raw.as_bytes()) else {
        return false;
    };
    if doc.local() != "liveFeedProps" || craft_drawingml::xmlx::has_rel_refs(&doc) {
        return false;
    }
    fn scoped(e: &craft_xml::El, scope: &mut std::collections::HashSet<String>, depth: usize) -> bool {
        if depth > 64 {
            return false;
        }
        let mut added = Vec::new();
        for (k, _) in &e.attrs {
            if k.starts_with("xmlns:") && scope.insert(k.clone()) {
                added.push(k.clone());
            }
        }
        if let Some((p, _)) = e.name.split_once(':')
            && !scope.contains(&format!("xmlns:{p}"))
        {
            return false;
        }
        for (k, _) in &e.attrs {
            if !k.starts_with("xmlns")
                && let Some((p, _)) = k.split_once(':')
                && !scope.contains(&format!("xmlns:{p}"))
            {
                return false;
            }
        }
        let ok = e.elements().all(|child| scoped(child, scope, depth + 1));
        for name in added {
            scope.remove(&name);
        }
        ok
    }
    scoped(&doc, &mut std::collections::HashSet::new(), 0)
}

/// Add the Cameo extension to the pictures that carry one: the last child of `p:cNvPicPr`, after
/// any `a:picLocks`, because the schema orders one extension list last.
fn patch_slide_cameo(bytes: &[u8], cameos: &[(u32, deckcraft_model::Cameo)]) -> Vec<u8> {
    if cameos.is_empty() {
        return bytes.to_vec();
    }
    let mut xml = String::from_utf8_lossy(bytes).into_owned();
    for (id, cameo) in cameos {
        strip_cameo_svg_blip_embed(&mut xml, *id);
        let marker = format!("<p:cNvPr id=\"{id}\"");
        let Some(at) = xml.find(&marker) else { continue };
        let Some(nv) = xml[at..].find("<p:cNvPicPr") else { continue };
        let open = at + nv;
        let Some(end) = xml[open..].find('>') else { continue };
        let tag_end = open + end + 1;
        let self_closing = xml[open..tag_end].trim_end().ends_with("/>");
        // The element's own text: a marker written for an earlier Cameo on the same slide must not
        // suppress this one, and an existing marker means there is nothing to add.
        let (elem_end, close_at) = if self_closing {
            (tag_end, None)
        } else {
            let Some(close) = xml[tag_end..].find("</p:cNvPicPr>") else { continue };
            let close_at = tag_end + close;
            (close_at + "</p:cNvPicPr>".len(), Some(close_at))
        };
        if xml[open..elem_end].contains("liveFeedProps") {
            continue;
        }
        let feed = cameo
            .raw
            .as_deref()
            .filter(|raw| safe_feed(raw))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("<alf:liveFeedProps xmlns:alf=\"{NS_ALF}\"/>"));
        let ext = format!("<a:ext uri=\"{LIVE_FEED_URI}\">{feed}</a:ext>");
        if let Some(lst) = xml[open..elem_end].find("<a:extLst") {
            let lst_open = open + lst;
            let Some(close) = xml[lst_open..elem_end].find("</a:extLst>") else { continue };
            xml.insert_str(lst_open + close, &ext);
            continue;
        }
        let lst = format!("<a:extLst>{ext}</a:extLst>");
        match close_at {
            // `a:picLocks` precedes the extension list, so inserting before the close keeps the
            // schema order.
            Some(close_at) => xml.insert_str(close_at, &lst),
            None => {
                let Some(slash) = xml[open..tag_end].rfind("/>") else { continue };
                let slash = open + slash;
                xml.replace_range(slash..tag_end, &format!(">{lst}</p:cNvPicPr>"));
            }
        }
    }
    xml.into_bytes()
}

/// Namespace declarations on the ancestor path from `root` to `target`, closest first, with the
/// closest declaration of each prefix winning. This keeps a redeclaration on the wrapper even when
/// the slide root binds the same prefix to another URI.
fn ancestor_ns_decls(root: &craft_xml::El, target: &craft_xml::El) -> Vec<(String, String)> {
    fn walk<'a>(e: &'a craft_xml::El, target: &craft_xml::El, out: &mut Vec<&'a craft_xml::El>) -> bool {
        if std::ptr::eq(e, target) {
            out.push(e);
            return true;
        }
        for c in e.elements() {
            if walk(c, target, out) {
                out.push(e);
                return true;
            }
        }
        false
    }
    let mut ancestors = Vec::new();
    if !walk(root, target, &mut ancestors) {
        return Vec::new();
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for e in ancestors {
        for (k, v) in &e.attrs {
            if k.starts_with("xmlns") && seen.insert(k.clone()) {
                out.push((k.clone(), v.clone()));
            }
        }
    }
    out
}

/// Source file shape ids to the model ids the shared importer assigned them. The reader keeps ids
/// in `2..1 << 30`, but reassigns larger ones (and duplicates): pairing the slide tree element by
/// element with the imported shapes recovers the mapping for both metadata paths.
fn source_shape_id(el: &craft_xml::El) -> Option<u32> {
    use craft_xml::Local;
    let nv = match el.local() {
        "sp" => el.path(&[Local("nvSpPr"), Local("cNvPr")]),
        "pic" => el.path(&[Local("nvPicPr"), Local("cNvPr")]),
        "grpSp" => el.path(&[Local("nvGrpSpPr"), Local("cNvPr")]),
        "cxnSp" => el.path(&[Local("nvCxnSpPr"), Local("cNvPr")]),
        "graphicFrame" => el.path(&[Local("nvGraphicFramePr"), Local("cNvPr")]),
        "contentPart" => el.path(&[Local("nvContentPartPr"), Local("cNvPr")]),
        _ => None,
    };
    nv.and_then(|e| e.attr_local("id")).and_then(craft_xml::value::to_u32_lossy)
}

fn alternate_shape_id(el: &craft_xml::El, model: &deckcraft_model::Shape) -> Option<u32> {
    use craft_xml::Local;
    if matches!(model.kind, deckcraft_model::ShapeKind::Model3d { .. }) {
        let content = el.child(Local("Choice"))?.find(Local("contentPart"))?;
        return content.path(&[Local("nvContentPartPr"), Local("cNvPr")]).and_then(|e| e.attr_local("id")).and_then(craft_xml::value::to_u32_lossy);
    }
    let pic = el.child(Local("Fallback"))?.elements().find(|c| c.is(Local("pic")))?;
    pic.path(&[Local("nvPicPr"), Local("cNvPr")]).and_then(|e| e.attr_local("id")).and_then(craft_xml::value::to_u32_lossy)
}

/// Whether the shared reader produced a shape for this `AlternateContent` element: a supported
/// branch, told by the kind it imports as. A branch it cannot import produces nothing and must
/// leave the shape index unchanged.
fn alternate_shape_produced(el: &craft_xml::El, model: &deckcraft_model::Shape) -> bool {
    use craft_xml::Local;
    let choice = el.child(Local("Choice")).is_some_and(|c| c.find(Local("contentPart")).is_some())
        && matches!(model.kind, deckcraft_model::ShapeKind::Model3d { .. });
    let fallback = el.child(Local("Fallback")).is_some_and(|f| f.elements().any(|c| c.is(Local("pic"))))
        && matches!(model.kind, deckcraft_model::ShapeKind::Picture { .. });
    choice || fallback
}

fn pair_shapes(
    tree: &craft_xml::El,
    models: &[deckcraft_model::Shape],
    ids: &mut std::collections::HashMap<u32, deckcraft_model::ShapeId>,
    depth: usize,
) {
    if depth > 64 {
        return;
    }
    let mut next = 0usize;
    for e in tree.elements() {
        let Some(model) = models.get(next) else { break };
        match e.local() {
            "sp" | "pic" | "cxnSp" | "graphicFrame" => {
                if let Some(id) = source_shape_id(e) {
                    ids.entry(id).or_insert(model.id);
                }
                next += 1;
            }
            "grpSp" => {
                if let Some(id) = source_shape_id(e) {
                    ids.entry(id).or_insert(model.id);
                }
                if let deckcraft_model::ShapeKind::Group { children, .. } = &model.kind {
                    pair_shapes(e, children, ids, depth + 1);
                }
                next += 1;
            }
            "contentPart" => {
                if matches!(model.kind, deckcraft_model::ShapeKind::Model3d { .. }) {
                    if let Some(id) = source_shape_id(e) {
                        ids.entry(id).or_insert(model.id);
                    }
                    next += 1;
                }
            }
            // The reader produces a shape for a supported branch even when the source gave it no
            // `cNvPr/@id`; the index must advance for that shape, or the next element's id maps to
            // it and a Cameo marker lands on the wrong shape.
            "AlternateContent" if alternate_shape_produced(e, model) => {
                if let Some(id) = alternate_shape_id(e, model) {
                    ids.entry(id).or_insert(model.id);
                }
                next += 1;
            }
            _ => {}
        }
    }
}

fn source_shape_ids(doc: &craft_xml::El, shapes: &[deckcraft_model::Shape]) -> std::collections::HashMap<u32, deckcraft_model::ShapeId> {
    use craft_xml::Local;
    let mut ids = std::collections::HashMap::new();
    if let Some(tree) = doc.path(&[Local("cSld"), Local("spTree")]) {
        pair_shapes(tree, shapes, &mut ids, 0);
    }
    ids
}

/// Read Cameo markers back and attach them to the shapes the shared importer produced. The marker
/// is matched by namespace, not by the `alf:` prefix, and the kept feed carries every namespace
/// declaration it uses, including one made on the wrapping `a:ext`.
fn apply_cameo(doc: &craft_xml::El, shapes: &mut [deckcraft_model::Shape], ids: &std::collections::HashMap<u32, deckcraft_model::ShapeId>) {
    use craft_xml::Local;
    let mut found: Vec<(u32, String)> = Vec::new();
    for pic in doc.find_all(Local("pic")) {
        let Some(nv) = pic.child(Local("nvPicPr")) else { continue };
        let Some(id) = nv.child(Local("cNvPr")).and_then(|e| e.attr_local("id")).and_then(craft_xml::value::to_u32_lossy) else {
            continue;
        };
        let Some(nv_pic) = nv.child(Local("cNvPicPr")) else { continue };
        let Some(exts) = nv_pic.child(Local("extLst")) else { continue };
        let feed = exts.children(Local("ext")).find_map(|e| {
            let uri = e.attr_local("uri").unwrap_or("");
            let is_feed = uri.eq_ignore_ascii_case(LIVE_FEED_URI) || uri.eq_ignore_ascii_case(NS_ALF);
            is_feed.then(|| e.find(Local("liveFeedProps"))).flatten()
        });
        let Some(feed) = feed else { continue };
        let decls = ancestor_ns_decls(doc, feed);
        let raw = craft_drawingml::xmlx::keep_with(feed, &[decls.as_slice()], None);
        let model_id = ids.get(&id).copied().unwrap_or(deckcraft_model::ShapeId(id));
        found.push((model_id.0, raw));
    }
    for (id, raw) in found {
        let cameo = deckcraft_model::Cameo { live: true, raw: Some(raw), ..Default::default() };
        set_cameo_by_id(shapes, id, cameo);
    }
}

/// Private laser-trace extension: PowerPoint ignores it, DeckCraft reads the recording back.
const LASER_EXT_URI: &str = "{D3C4A571-1A5E-4E01-9C11-DEC0A7710001}";
const NS_DC: &str = "https://deckcraft.app/ns/laser";

fn patch_slide_laser(bytes: &[u8], trace: &deckcraft_model::LaserTrace) -> Vec<u8> {
    let Ok(mut xml) = String::from_utf8(bytes.to_vec()) else { return bytes.to_vec() };
    let mut body = String::new();
    for p in trace.points.iter().take(4096) {
        if !p.x.is_finite() || !p.y.is_finite() {
            continue;
        }
        let x = p.x.clamp(-1.0e7, 1.0e7);
        let y = p.y.clamp(-1.0e7, 1.0e7);
        use std::fmt::Write as _;
        let hidden = if p.hidden { " hidden=\"1\"" } else { "" };
        let _ = write!(body, "<dc:pt x=\"{x:.3}\" y=\"{y:.3}\" t=\"{}\"{hidden}/>", p.t_ms.min(3_600_000));
    }
    if body.is_empty() {
        return bytes.to_vec();
    }
    let ext = format!(
        "<p:ext uri=\"{LASER_EXT_URI}\"><dc:laser xmlns:dc=\"{NS_DC}\" r=\"{}\" g=\"{}\" b=\"{}\">{body}</dc:laser></p:ext>",
        trace.color.r, trace.color.g, trace.color.b
    );
    let mut has_laser = false;
    let mut c_sld_depth: Option<usize> = None;
    let mut direct_ext_open = false;
    let mut direct_ext_close: Option<usize> = None;
    let mut c_sld_close: Option<usize> = None;
    {
        let mut events = craft_xml::Options::default().events(xml.as_bytes());
        let mut namespaces = XmlNamespaces::default();
        let mut depth = 0usize;
        loop {
            let event = match events.next() {
                Ok(Some(event)) => event,
                Ok(None) => break,
                Err(_) => return bytes.to_vec(),
            };
            let span = events.span();
            match event {
                craft_xml::Event::Start { name, attrs } => {
                    namespaces.push(&attrs);
                    depth += 1;
                    let (prefix, local) = split_name(&name);
                    let uri = namespaces.uri(prefix);
                    if in_ns(uri, &PRESENTATIONML_NS) && local == "cSld" {
                        c_sld_depth = Some(depth);
                    }
                    if c_sld_depth.is_some_and(|d| depth == d + 1) && in_ns(uri, &PRESENTATIONML_NS) && local == "extLst" {
                        let raw = xml.get(span.clone()).unwrap_or_default();
                        if !raw.trim_end().ends_with("/>") {
                            direct_ext_open = true;
                        }
                    }
                    if c_sld_depth.is_some_and(|d| depth > d) && uri == Some(NS_DC) && local == "laser" {
                        has_laser = true;
                    }
                }
                craft_xml::Event::End { name } => {
                    let (prefix, local) = split_name(&name);
                    let uri = namespaces.uri(prefix);
                    if in_ns(uri, &PRESENTATIONML_NS) && local == "cSld" && c_sld_depth == Some(depth) {
                        c_sld_close = Some(span.start);
                    }
                    if direct_ext_open && c_sld_depth.is_some_and(|d| depth == d + 1) && in_ns(uri, &PRESENTATIONML_NS) && local == "extLst" {
                        direct_ext_close = Some(span.start);
                        direct_ext_open = false;
                    }
                    namespaces.pop();
                    depth = depth.saturating_sub(1);
                }
                _ => {}
            }
        }
    }
    if has_laser {
        return bytes.to_vec();
    }
    if let Some(close) = direct_ext_close {
        xml.insert_str(close, &ext);
    } else if let Some(close) = c_sld_close {
        xml.insert_str(close, &format!("<p:extLst>{ext}</p:extLst>"));
    } else {
        return bytes.to_vec();
    }
    xml.into_bytes()
}

/// Private extension on an exported recorded-ink group: each stroke with the time it was drawn.
/// The freeform lines beside it are what PowerPoint draws; this is what DeckCraft reads back, so a
/// reopened recording still reveals every stroke on its recorded time.
const INK_EXT_URI: &str = "{D3C4A571-1A5E-4E01-9C11-DEC0A7710002}";
const NS_INK: &str = "https://deckcraft.app/ns/ink";

/// The recording tag the engine puts on its recorded ink layer.
const RECORDING_TAG: &str = "deckcraft.recording";
const RECORDED_INK_TAG: &str = "ink";

/// Recorded pen strokes on one slide, keyed by the model shape id that owns them, with whether
/// the layer carries the recording tag.
type SlideInk<'a> = Vec<(u32, Vec<&'a deckcraft_model::InkStroke>, bool)>;

fn collect_slide_ink<'a>(shapes: &'a [deckcraft_model::Shape], out: &mut SlideInk<'a>) {
    for s in shapes {
        if let ShapeKind::Ink { strokes } = &s.kind {
            // A recorded layer keeps its recording identity even when no stroke carries a time:
            // without the private extension it reopens as ordinary freeforms that Clear Recording
            // leaves behind. Ordinary untimed ink stays on the existing path.
            let recorded = s.tags.iter().any(|(k, v)| k == RECORDING_TAG && v == RECORDED_INK_TAG);
            if recorded || strokes.iter().any(|st| st.at_ms.is_some()) {
                out.push((s.id.0, strokes.iter().collect(), recorded));
            }
        }
        if let ShapeKind::Group { children, .. } = &s.kind {
            collect_slide_ink(children, out);
        }
    }
}

/// The closing tag of the `p:grpSp` that opens at `open`, counting nested groups.
fn group_end(xml: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut pos = open;
    while let Some(i) = xml[pos..].find('<') {
        let at = pos + i;
        let rest = &xml[at..];
        if rest.starts_with("<p:grpSp") && rest.as_bytes().get(8).is_none_or(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/') {
            depth += 1;
        } else if rest.starts_with("</p:grpSp>") {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(at);
            }
        }
        pos = at + 1;
    }
    None
}

/// Add the recorded-ink extension to the group the shared writer made for each timed ink layer.
fn patch_slide_ink(bytes: &[u8], inks: &[(u32, Vec<&deckcraft_model::InkStroke>, bool)]) -> Vec<u8> {
    if inks.is_empty() {
        return bytes.to_vec();
    }
    use std::fmt::Write as _;
    let mut xml = String::from_utf8_lossy(bytes).into_owned();
    for (id, strokes, recorded) in inks {
        let marker = format!("<p:cNvPr id=\"{id}\"");
        let Some(at) = xml.find(&marker) else { continue };
        let Some(group) = xml[..at].rfind("<p:grpSp") else { continue };
        let Some(close) = group_end(&xml, group) else { continue };
        if xml[group..close].contains("dc:ink") {
            continue;
        }
        let mut body = String::new();
        for st in strokes {
            let mut pts = String::new();
            for (x, y, p) in st.points.iter().take(4096) {
                if !x.is_finite() || !y.is_finite() {
                    continue;
                }
                let p = if p.is_finite() { p.clamp(0.0, 1.0) } else { 0.5 };
                let _ = write!(pts, "<dc:pt x=\"{:.2}\" y=\"{:.2}\" p=\"{p:.3}\"/>", x.clamp(-1.0e7, 1.0e7), y.clamp(-1.0e7, 1.0e7));
            }
            if pts.is_empty() {
                continue;
            }
            let width = if st.width.is_finite() { st.width.clamp(0.0, 1.0e6) } else { 0.0 };
            let at_attr = st.at_ms.map(|t| format!(" at=\"{t}\"")).unwrap_or_default();
            let _ = write!(
                body,
                "<dc:stroke r=\"{}\" g=\"{}\" b=\"{}\" w=\"{width:.2}\" hl=\"{}\"{at_attr}>{pts}</dc:stroke>",
                st.color.r,
                st.color.g,
                st.color.b,
                u8::from(st.highlighter),
            );
        }
        if body.is_empty() {
            continue;
        }
        let recorded_attr = if *recorded { " recorded=\"1\"" } else { "" };
        let ext = format!("<p:ext uri=\"{INK_EXT_URI}\"><dc:ink xmlns:dc=\"{NS_INK}\"{recorded_attr}>{body}</dc:ink></p:ext>");
        if let Some(lst) = xml[group..close].find("<p:extLst") {
            let lst_open = group + lst;
            let Some(lst_close) = xml[lst_open..close].find("</p:extLst>") else { continue };
            xml.insert_str(lst_open + lst_close, &ext);
        } else {
            xml.insert_str(close, &format!("<p:extLst>{ext}</p:extLst>"));
        }
    }
    xml.into_bytes()
}

/// Rebuild a recorded ink layer, times included, from its private extension.
fn apply_ink_timing(doc: &craft_xml::El, shapes: &mut [deckcraft_model::Shape], ids: &std::collections::HashMap<u32, deckcraft_model::ShapeId>) {
    use craft_xml::Local;
    let mut rebuilt: Vec<(deckcraft_model::ShapeId, Vec<deckcraft_model::InkStroke>, bool)> = Vec::new();
    for group in doc.find_all(Local("grpSp")) {
        let Some(id) = group
            .child(Local("nvGrpSpPr"))
            .and_then(|nv| nv.child(Local("cNvPr")))
            .and_then(|e| e.attr_local("id"))
            .and_then(craft_xml::value::to_u32_lossy)
        else {
            continue;
        };
        let Some(ext) = group.child(Local("extLst")).and_then(|l| l.children(Local("ext")).find(|e| e.attr_local("uri") == Some(INK_EXT_URI))) else {
            continue;
        };
        let Some(ink) = ext.child(Local("ink")) else { continue };
        let recorded = ink.attr_local("recorded") == Some("1");
        let mut strokes = Vec::new();
        for st in ink.children(Local("stroke")).take(10_000) {
            let mut points = Vec::new();
            for pt in st.children(Local("pt")).take(4096) {
                let (Some(x), Some(y)) = (pt.attr_f64("x"), pt.attr_f64("y")) else { continue };
                if x.abs() > 1.0e7 || y.abs() > 1.0e7 {
                    continue;
                }
                let p = pt.attr_f64("p").unwrap_or(0.5).clamp(0.0, 1.0) as f32;
                points.push((x, y, p));
            }
            if points.len() < 2 {
                continue;
            }
            let byte = |name: &str| -> u8 { st.attr_local(name).and_then(|v| v.parse::<u16>().ok()).map(|v| v.min(255) as u8).unwrap_or(0) };
            strokes.push(deckcraft_model::InkStroke {
                points,
                color: deckcraft_model::Rgba::rgb(byte("r"), byte("g"), byte("b")),
                width: st.attr_f64("w").unwrap_or(2.25).clamp(0.0, 1.0e6),
                highlighter: st.attr_local("hl") == Some("1"),
                at_ms: st.attr_local("at").and_then(craft_xml::value::to_u32_lossy),
            });
        }
        if !strokes.is_empty() {
            let model_id = ids.get(&id).copied().unwrap_or(deckcraft_model::ShapeId(id));
            rebuilt.push((model_id, strokes, recorded));
        }
    }
    for (id, strokes, recorded) in rebuilt {
        if let Some(shape) = deckcraft_model::find_shape_mut(shapes, id) {
            shape.kind = ShapeKind::Ink { strokes };
            if recorded && !shape.tags.iter().any(|(k, _)| k == RECORDING_TAG) {
                shape.tags.push((RECORDING_TAG.to_string(), RECORDED_INK_TAG.to_string()));
            }
        }
    }
}

fn read_slide_laser(bytes: &[u8]) -> Option<deckcraft_model::LaserTrace> {
    let doc = craft_drawingml::xmlx::parse(bytes).ok()?;
    use craft_xml::Local;
    let ext = doc.find_all(Local("ext")).find(|e| e.attr_local("uri") == Some(LASER_EXT_URI))?;
    let laser = ext.child(Local("laser"))?;
    let byte = |name: &str| -> u8 { laser.attr_local(name).and_then(|v| v.parse::<u16>().ok()).map(|v| v.min(255) as u8).unwrap_or(255) };
    let color = deckcraft_model::Rgba::rgb(byte("r"), byte("g"), byte("b"));
    let mut points = Vec::new();
    for pt in laser.children(Local("pt")).take(4096) {
        let (Some(x), Some(y)) = (pt.attr_f64("x"), pt.attr_f64("y")) else { continue };
        if !x.is_finite() || !y.is_finite() {
            continue;
        }
        let t_ms = pt.attr_f64("t").unwrap_or(0.0).clamp(0.0, 3_600_000.0) as u32;
        let hidden = pt.attr_local("hidden").is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        points.push(deckcraft_model::LaserSample { x: x.clamp(-1.0e7, 1.0e7), y: y.clamp(-1.0e7, 1.0e7), t_ms, hidden });
    }
    points.sort_by_key(|p| p.t_ms);
    (!points.is_empty()).then_some(deckcraft_model::LaserTrace { color, points })
}

fn adopt_media_names(pres: &mut Presentation) {
    let mut found = Vec::new();
    for slide in &pres.slides {
        deckcraft_model::walk(&slide.shapes, &mut |sh, _| {
            if let deckcraft_model::ShapeKind::Media(clip) = &sh.kind {
                // Only the shape's name can carry the original filename; `descr` is alt text and
                // must never become a media filename.
                found.push((clip.media, sh.name.clone()));
            }
        });
    }
    for (media, name) in found {
        // Only a generated part name is replaced: a name the file already carries is kept.
        let Some(item) = pres.media.iter_mut().find(|m| m.id == media) else { continue };
        let generated = item.name.rsplit_once('.').is_some_and(|(stem, _)| {
            stem.strip_prefix("media").or_else(|| stem.strip_prefix("image")).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        });
        let same_ext = match (name.rsplit_once('.'), item.name.rsplit_once('.')) {
            (Some((_, a)), Some((_, b))) => a.eq_ignore_ascii_case(b),
            _ => false,
        };
        if generated && same_ext && !name.trim().is_empty() {
            item.name = name;
        }
    }
}

fn apply_show_ext(props: &[u8], pres: &mut Presentation) {
    let Ok(doc) = craft_drawingml::xmlx::parse(props) else { return };
    use craft_xml::Local;
    let Some(show) = doc.child(Local("showPr")) else { return };
    let Some(ext) = show.child(Local("extLst")).and_then(|l| l.children(Local("ext")).find(|e| e.attr_local("uri") == Some(LASER_CLR_URI))) else {
        return;
    };
    let Some(hex) = ext.child(Local("laserClr")).and_then(|c| c.child(Local("srgbClr"))).and_then(|c| c.attr_local("val")) else { return };
    if let Some(rgb) = deckcraft_model::Rgba::from_hex(hex) {
        pres.show.laser_color = rgb;
    }
}

fn post_import_timing(bytes: &[u8], pres: &mut Presentation) {
    adopt_media_names(pres);
    // The slide patches below address model slides by position, so they need the readable slide
    // parts to be exactly the slides the shared importer produced. A lost part shifts every later
    // index; skip the patches rather than attach one slide's Cameo or laser data to another.
    let aligned = {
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
        if let Some(r) = pres_rels.first("presProps")
            && let Ok(Some(props)) = pkg.read_limited(&r.target, craft_pptx::MAX_XML_PART as u64)
        {
            apply_show_ext(&props, pres);
        }
        let Some(list) = pres_el.child(craft_xml::Local("sldIdLst")) else {
            return;
        };
        let mut listed = 0usize;
        let mut readable = 0usize;
        for s in list.children(craft_xml::Local("sldId")).take(MAX_SLIDE_ENTRIES) {
            listed += 1;
            let Some(target) = s.attr_local("r:id").and_then(|rid| pres_rels.target(rid)) else { continue };
            let Ok(Some(sb)) = pkg.read_limited(target, craft_pptx::MAX_XML_PART as u64) else { continue };
            if craft_drawingml::xmlx::parse(&sb).is_ok() {
                readable += 1;
            }
        }
        readable == listed && readable == pres.slides.len()
    };
    if !aligned {
        return;
    }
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
    let types = if need_ole {
        pkg.read_optional_limited("[Content_Types].xml", craft_pptx::MAX_XML_PART as u64)
            .unwrap_or(None)
            .map(|bytes| craft_opc::ContentTypes::parse(&bytes))
            .unwrap_or_default()
    } else {
        craft_opc::ContentTypes::default()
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
        let ids = source_shape_ids(&se, pres.slides.get(i).map(|sl| sl.shapes.as_slice()).unwrap_or(&[]));
        if need_ole && pres.slides.get(i).is_some_and(|sl| has_unpreviewed_ole_shapes(&sl.shapes)) {
            apply_ole_vml_previews(&mut pkg, &types, &target, &se, pres, i, &ids);
        }
        let Some(slide_arc) = pres.slides.get_mut(i) else { break };
        if need_cameo {
            let shapes = &mut std::sync::Arc::make_mut(slide_arc).shapes;
            apply_cameo(&se, shapes, &ids);
            apply_ink_timing(&se, shapes, &ids);
        }
        if let Some(trace) = read_slide_laser(&sb) {
            std::sync::Arc::make_mut(slide_arc).laser = Some(trace);
        }
        let Some(timing) = se.child(craft_xml::Local("timing")) else { continue };
        if need_media && has_media_shapes(&slide_arc.shapes) {
            apply_media_timing(timing, &mut std::sync::Arc::make_mut(slide_arc).shapes, &ids);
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
    let normalized = normalize_cameo_svg_blips(bytes);
    let parse_bytes = normalized.as_deref().unwrap_or(bytes);
    let mut pres = craft_pptx::import(parse_bytes, &DeckDefaults).map(convert::pres_from_craft)?;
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
    let normalized = normalize_cameo_svg_blips(bytes);
    let parse_bytes = normalized.as_deref().unwrap_or(bytes);
    let (p, lost, warnings) = craft_pptx::import_report(parse_bytes, &DeckDefaults)?;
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
    let normalized = normalize_cameo_svg_blips(bytes);
    let parse_bytes = normalized.as_deref().unwrap_or(bytes);
    let mut pres = craft_pptx::import_with_chart_budget(parse_bytes, &DeckDefaults, points).map(convert::pres_from_craft)?;
    post_import_timing(bytes, &mut pres);
    Ok(pres)
}

/// A `.thmx` package may point its `officeDocument` relationship at
/// `theme/theme/themeManager.xml` (`<a:themeManager>`), which itself relates to the `<a:theme>`
/// part (`theme1.xml`). Rewrite `_rels/.rels` to target the theme part directly until
/// `craft_pptx::import_theme` follows that relationship itself.
fn theme_manager_target(bytes: &[u8]) -> Option<String> {
    let mut lazy = craft_opc::LazyPackage::open(bytes, &craft_pptx::LIMITS).ok()?;
    let main_target = lazy.rels("").ok()?.first("officeDocument").filter(|r| !r.external)?.target.clone();
    let main_bytes = lazy.read(&main_target).ok()??;
    if !craft_drawingml::xmlx::parse(&main_bytes).ok()?.is(craft_xml::Local("themeManager")) {
        return None;
    }
    let theme_target = lazy.rels(&main_target).ok()?.first("theme").filter(|r| !r.external)?.target.clone();
    let theme_bytes = lazy.read(&theme_target).ok()??;
    craft_drawingml::xmlx::parse(&theme_bytes).ok()?.is(craft_xml::Local("theme")).then_some(theme_target)
}

/// Percent-encode URI-sensitive characters in an OPC part name before writing it as a
/// relationship `Target`, so `#` is not stripped as a fragment and literal `%` round-trips
/// through `craft_opc`'s percent-decoding.
fn encode_rel_target(part: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(part.len());
    for b in part.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[usize::from(b >> 4)] as char);
            out.push(HEX[usize::from(b & 0x0F)] as char);
        }
    }
    out
}

/// A root-relationship `Target` that `craft_opc` resolves back to `part`: the part name as
/// stored, else its percent-encoded form. A candidate is checked with the reader's lookup (the
/// target as written, then with `%hh` escapes decoded), so a sibling part whose stored name
/// equals the encoded spelling cannot capture the relationship. `None` when neither spelling
/// reaches `part`.
fn root_rel_target(pkg: &craft_opc::Package, part: &str) -> Option<String> {
    let want = pkg.canonical(part)?;
    [part.to_string(), encode_rel_target(part)].into_iter().find(|target| {
        let path = craft_opc::resolve("", target);
        pkg.canonical(&path).or_else(|| pkg.canonical(&craft_opc::percent_decode(&path))) == Some(want)
    })
}

fn retarget_theme_manager(bytes: &[u8]) -> Option<Vec<u8>> {
    let theme_target = theme_manager_target(bytes)?;
    let pkg = craft_opc::Package::open(bytes, &craft_pptx::LIMITS).ok()?;
    let rels_name = pkg.canonical("_rels/.rels")?;
    let mut rels = craft_opc::RelsOut::default();
    rels.add("officeDocument", &root_rel_target(&pkg, &theme_target)?, false);
    let rels_xml = rels.to_xml();
    let entries: Vec<(String, Vec<u8>)> = pkg
        .names()
        .filter_map(|name| {
            let data = if name == rels_name { rels_xml.clone() } else { pkg.get(name)?.to_vec() };
            Some((name.to_string(), data))
        })
        .collect();
    craft_opc::zip_entries(&entries).ok()
}

/// Read the theme of a `.thmx` file, or of a `.pptx` / `.potx`'s first master, with its media.
pub fn import_theme(bytes: &[u8]) -> Result<(deckcraft_model::theme::Theme, Vec<deckcraft_model::MediaItem>), PptxError> {
    let retargeted = retarget_theme_manager(bytes);
    let (theme, media) = craft_pptx::import_theme(retargeted.as_deref().unwrap_or(bytes))?;
    Ok((convert::theme_from_craft(theme), media.into_iter().map(convert::media_item_from_craft).collect()))
}

fn shapes_have_over_cap_table(shapes: &[Shape]) -> bool {
    shapes.iter().any(|s| match &s.kind {
        ShapeKind::Table(t) => t.over_cap(),
        ShapeKind::Group { children, .. } => shapes_have_over_cap_table(children),
        _ => false,
    })
}

fn shapes_have_over_cap_ink(shapes: &[Shape]) -> bool {
    shapes.iter().any(|s| match &s.kind {
        ShapeKind::Ink { strokes } => strokes.len() > 10_000,
        ShapeKind::Group { children, .. } => shapes_have_over_cap_ink(children),
        _ => false,
    })
}

fn check_ink_caps(p: &Presentation) -> Result<(), PptxError> {
    let over = p.slides.iter().any(|s| shapes_have_over_cap_ink(&s.shapes))
        || p.masters.iter().any(|m| shapes_have_over_cap_ink(&m.shapes) || m.layouts.iter().any(|l| shapes_have_over_cap_ink(&l.shapes)))
        || p.notes_master.as_ref().is_some_and(|m| shapes_have_over_cap_ink(&m.shapes))
        || p.handout_master.as_ref().is_some_and(|m| shapes_have_over_cap_ink(&m.shapes));
    if over {
        return Err(PptxError::Unsupported("an ink layer has more than 10000 strokes; export refused rather than drop strokes".into()));
    }
    Ok(())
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
        || clip.narration
        || (clip.volume - 1.0).abs() > 1e-6
        || clip.hide_while_not_playing
        || clip.loop_play
        || clip.rewind
        || clip.play_across_slides
        || (clip.video && clip.full_screen)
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
    // Narration survives a reopen because the timing node says what the media shape is for.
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
    let delay = match (clip.autoplay, clip.start_delay_ms) {
        (false, _) => "indefinite".to_string(),
        (true, Some(ms)) => ms.to_string(),
        (true, None) => "0".to_string(),
    };
    w.open("p:stCondLst", &[]);
    w.tag("p:cond").attr("delay", delay).empty();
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

/// A layout or master part, where the shared writer can emit an SVG-backed picture fill too.
fn is_layout_or_master_part(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["ppt/slidelayouts/", "ppt/slidemasters/", "ppt/notesmasters/", "ppt/handoutmasters/"].iter().any(|prefix| lower.starts_with(prefix))
}

/// The shared DrawingML writer emits one `a:extLst` for an artistic effect and a second for an
/// SVG blip when a picture has both. Merge them into the single list PowerPoint expects.
fn merge_blip_ext_lists(xml: &str) -> Option<String> {
    let mut events = craft_xml::Options::default().events(xml.as_bytes());
    let mut namespaces = XmlNamespaces::default();
    let mut depth = 0usize;
    let mut blip_depth: Option<usize> = None;
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut ext_start: Option<usize> = None;
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    loop {
        let event = match events.next() {
            Ok(Some(event)) => event,
            Ok(None) => break,
            Err(_) => return None,
        };
        let span = events.span();
        match event {
            craft_xml::Event::Start { name, attrs } => {
                namespaces.push(&attrs);
                depth += 1;
                let (prefix, local) = split_name(&name);
                let uri = namespaces.uri(prefix);
                if in_ns(uri, &DRAWINGML_NS) && local == "blip" {
                    blip_depth = Some(depth);
                    spans.clear();
                    ext_start = None;
                } else if blip_depth.is_some_and(|d| depth == d + 1)
                    && in_ns(uri, &DRAWINGML_NS)
                    && local == "extLst"
                    && !xml.get(span.clone()).unwrap_or_default().trim_end().ends_with("/>")
                {
                    ext_start = Some(span.start);
                }
            }
            craft_xml::Event::End { name } => {
                let (prefix, local) = split_name(&name);
                let uri = namespaces.uri(prefix);
                if blip_depth.is_some_and(|d| depth == d + 1)
                    && in_ns(uri, &DRAWINGML_NS)
                    && local == "extLst"
                    && let Some(start) = ext_start.take()
                {
                    spans.push((start, span.end));
                }
                if blip_depth == Some(depth) && in_ns(uri, &DRAWINGML_NS) && local == "blip" {
                    if spans.len() > 1 {
                        let mut inner = String::new();
                        let first = xml.get(spans[0].0..spans[0].1)?;
                        let open_end = first.find('>')?;
                        let close_at = first.rfind("</")?;
                        for (start, end) in &spans {
                            let raw = xml.get(*start..*end)?;
                            let open_end = raw.find('>')?;
                            let close_at = raw.rfind("</")?;
                            if open_end < close_at {
                                inner.push_str(&raw[open_end + 1..close_at]);
                            }
                        }
                        let merged = format!("{}{inner}{}", &first[..=open_end], &first[close_at..]);
                        edits.push((spans[0].0, spans[0].1, merged));
                        for &(start, end) in spans.iter().skip(1) {
                            edits.push((start, end, String::new()));
                        }
                    }
                    spans.clear();
                    ext_start = None;
                    blip_depth = None;
                }
                namespaces.pop();
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|(start, _, _)| *start);
    let mut out = String::with_capacity(xml.len());
    let mut last = 0usize;
    for (start, end, replacement) in edits {
        if start < last || end > xml.len() {
            return None;
        }
        out.push_str(&xml[last..start]);
        out.push_str(&replacement);
        last = end;
    }
    out.push_str(&xml[last..]);
    Some(out)
}

fn collect_media_tags(shapes: &[Shape]) -> Vec<(u32, Vec<(String, String)>)> {
    let mut out = Vec::new();
    assign_spids(shapes, |spid, s| {
        if matches!(s.kind, ShapeKind::Media(_)) && !s.tags.is_empty() {
            out.push((spid, s.tags.clone()));
        }
    });
    out
}

fn tag_part_xml(tags: &[(String, String)]) -> Vec<u8> {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><p:tagLst xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\">",
    );
    for (name, value) in tags {
        xml.push_str("<p:tag name=\"");
        craft_xml::push_esc_attr(&mut xml, name);
        xml.push_str("\" val=\"");
        craft_xml::push_esc_attr(&mut xml, value);
        xml.push_str("\"/>");
    }
    xml.push_str("</p:tagLst>");
    xml.into_bytes()
}

fn add_relationship(rels: Option<&[u8]>, kind: &str, target: &str) -> (Vec<u8>, String) {
    use craft_xml::Local;
    let mut xml = rels
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_else(|| {
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"></Relationships>".into()
        });
    let mut used = std::collections::HashSet::new();
    if let Ok(doc) = craft_drawingml::xmlx::parse(xml.as_bytes()) {
        for r in doc.children(Local("Relationship")) {
            if let Some(id) = r.attr_local("Id") {
                used.insert(id.to_string());
            }
        }
    }
    let mut n = 1u32;
    let id = loop {
        let candidate = format!("rId{n}");
        if used.insert(candidate.clone()) {
            break candidate;
        }
        n = n.saturating_add(1);
    };
    let rel = format!("<Relationship Id=\"{id}\" Type=\"{kind}\" Target=\"{target}\"/>");
    if let Some(pos) = xml.rfind("</Relationships>") {
        xml.insert_str(pos, &rel);
    } else {
        xml.push_str(&rel);
    }
    (xml.into_bytes(), id)
}

fn patch_media_tag_shape(xml: &mut String, spid: u32, rid: &str) -> bool {
    let marker = format!("<p:cNvPr id=\"{spid}\"");
    let Some(at) = xml.find(&marker) else { return false };
    let pic_start = xml[..at].rfind("<p:pic").unwrap_or(0);
    let pic_end = xml[at..].find("</p:pic>").map_or(xml.len(), |i| at + i);
    let Some(nv_rel) = xml[pic_start..pic_end].find("<p:nvPr") else { return false };
    let nv = pic_start + nv_rel;
    let Some(tag_rel) = xml[nv..pic_end].find('>') else { return false };
    let tag_end = nv + tag_rel + 1;
    let cust = format!("<p:custDataLst><p:tags r:id=\"{rid}\"/></p:custDataLst>");
    if xml[nv..tag_end].trim_end().ends_with("/>") {
        xml.replace_range(nv..tag_end, &format!("<p:nvPr>{cust}</p:nvPr>"));
        return true;
    }
    let Some(close_rel) = xml[tag_end..pic_end].find("</p:nvPr>") else { return false };
    let close = tag_end + close_rel;
    if xml[nv..close].contains("<p:custDataLst") {
        return true;
    }
    if let Some(ext_rel) = xml[tag_end..close].find("<p:extLst") {
        xml.insert_str(tag_end + ext_rel, &cust);
    } else {
        xml.insert_str(close, &cust);
    }
    true
}

fn add_content_type(patches: &mut std::collections::HashMap<String, Vec<u8>>, pkg: &craft_opc::Package, part: &str, content_type: &str) {
    let key = pkg.canonical("[Content_Types].xml").unwrap_or("[Content_Types].xml").to_string();
    let mut xml = patches
        .get(&key)
        .cloned()
        .or_else(|| pkg.get(&key).map(<[u8]>::to_vec))
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let marker = format!("PartName=\"{part}\"");
    if !xml.contains(&marker) {
        let entry = format!("<Override {marker} ContentType=\"{content_type}\"/>");
        if let Some(pos) = xml.rfind("</Types>") {
            xml.insert_str(pos, &entry);
        } else {
            xml.push_str(&entry);
        }
    }
    patches.insert(key, xml.into_bytes());
}

fn patch_exported_slides(p: &Presentation, bytes: Vec<u8>) -> Result<Vec<u8>, PptxError> {
    let slide_media: Vec<Vec<(u32, &deckcraft_model::MediaClip)>> = p.slides.iter().map(|s| collect_export_media(&s.shapes)).collect();
    let has_svg_media = p.media.iter().any(|m| m.content_type == "image/svg+xml");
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
    let slide_inks: Vec<SlideInk<'_>> = p
        .slides
        .iter()
        .map(|s| {
            let mut out = Vec::new();
            collect_slide_ink(&s.shapes, &mut out);
            out
        })
        .collect();
    let slide_media_tags: Vec<Vec<(u32, Vec<(String, String)>)>> = p.slides.iter().map(|s| collect_media_tags(&s.shapes)).collect();
    let need_laser = p.show.laser_color != deckcraft_model::ShowSettings::default().laser_color;
    if slide_media.iter().all(Vec::is_empty)
        && slide_grp_pics.iter().all(std::collections::HashSet::is_empty)
        && slide_adjs.iter().all(Vec::is_empty)
        && slide_cameos.iter().all(Vec::is_empty)
        && slide_inks.iter().all(Vec::is_empty)
        && slide_media_tags.iter().all(Vec::is_empty)
        && p.slides.iter().all(|s| s.laser.is_none())
        && !need_laser
        && !has_svg_media
    {
        return Ok(bytes);
    }
    let pkg = craft_opc::Package::open(&bytes, &craft_pptx::LIMITS).map_err(|e| PptxError::Write(e.to_string()))?;
    let root_rels = pkg.rels("");
    let pres_path = root_rels.first("officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "ppt/presentation.xml".into());
    let pres_rels = pkg.rels(&pres_path);
    let mut next_tag =
        pkg.names().filter_map(|n| n.strip_prefix("ppt/tags/tag")?.strip_suffix(".xml")?.parse::<u32>().ok()).max().unwrap_or(0).saturating_add(1);
    let mut extra_entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut patches: std::collections::HashMap<String, Vec<u8>> = std::collections::HashMap::new();
    if need_laser {
        let props_path = pres_rels.first("presProps").map(|r| r.target.clone()).unwrap_or_else(|| "ppt/presProps.xml".into());
        if let Some(props) = pkg.get(&props_path)
            && let Some(patched) = patch_pres_props_laser(props, p.show.laser_color)
        {
            patches.insert(props_path, patched);
        }
    }
    if let Some(pres_bytes) = pkg.get(&pres_path)
        && let Ok(pres_el) = craft_drawingml::xmlx::parse(pres_bytes)
        && let Some(list) = pres_el.child(craft_xml::Local("sldIdLst"))
    {
        for (i, s) in list.children(craft_xml::Local("sldId")).enumerate() {
            let media = slide_media.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let grp_pics = slide_grp_pics.get(i);
            let adjs = slide_adjs.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let media_tags = slide_media_tags.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let need_grp = grp_pics.is_some_and(|g| !g.is_empty());
            if media.is_empty()
                && !need_grp
                && adjs.is_empty()
                && slide_cameos.get(i).is_none_or(Vec::is_empty)
                && slide_inks.get(i).is_none_or(Vec::is_empty)
                && media_tags.is_empty()
                && p.slides.get(i).and_then(|sl| sl.laser.as_ref()).is_none()
                && !has_svg_media
            {
                continue;
            }
            if let Some(target) = s.attr_local("r:id").and_then(|rid| pres_rels.target(rid))
                && let Some(sb) = pkg.get(target)
            {
                if sb.len() > craft_pptx::MAX_XML_PART {
                    return Err(PptxError::Unsupported(format!(
                        "slide XML part is {} bytes, above the {} byte limit",
                        sb.len(),
                        craft_pptx::MAX_XML_PART
                    )));
                }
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
                let inks = slide_inks.get(i).map(Vec::as_slice).unwrap_or(&[]);
                if !inks.is_empty() {
                    patched = patch_slide_ink(&patched, inks);
                }
                if let Some(trace) = p.slides.get(i).and_then(|sl| sl.laser.as_ref()) {
                    patched = patch_slide_laser(&patched, trace);
                }
                if !media_tags.is_empty() {
                    let mut xml = String::from_utf8_lossy(&patched).into_owned();
                    let rels_path = craft_opc::rels_path(target);
                    let mut rels_xml = pkg.get(&rels_path).map(<[u8]>::to_vec);
                    for (spid, tags) in media_tags {
                        let tag_name = format!("ppt/tags/tag{next_tag}.xml");
                        let (new_rels, rid) = add_relationship(
                            rels_xml.as_deref(),
                            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/tags",
                            &format!("../tags/tag{next_tag}.xml"),
                        );
                        next_tag = next_tag.saturating_add(1);
                        rels_xml = Some(new_rels);
                        patch_media_tag_shape(&mut xml, *spid, &rid);
                        extra_entries.push((tag_name.clone(), tag_part_xml(tags)));
                        add_content_type(
                            &mut patches,
                            &pkg,
                            &format!("/{tag_name}"),
                            "application/vnd.openxmlformats-officedocument.presentationml.tags+xml",
                        );
                    }
                    if let Some(rels) = rels_xml {
                        patches.insert(rels_path, rels);
                    }
                    patched = xml.into_bytes();
                }
                if has_svg_media && let Some(merged) = merge_blip_ext_lists(&String::from_utf8_lossy(&patched)) {
                    patched = merged.into_bytes();
                }
                if patched.len() > craft_pptx::MAX_XML_PART {
                    return Err(PptxError::Unsupported(format!(
                        "patched slide XML part is {} bytes, above the {} byte limit",
                        patched.len(),
                        craft_pptx::MAX_XML_PART
                    )));
                }
                patches.insert(target.to_string(), patched);
            }
        }
    }
    // The shared writer can emit an SVG-backed picture fill on a layout or master part as well as
    // on a slide, and that part needs the same blip extension merge: two sibling `a:extLst`
    // elements on one `a:blip` make PowerPoint repair the file.
    if has_svg_media {
        let parts: Vec<String> = pkg.names().filter(|name| is_layout_or_master_part(name)).map(str::to_string).collect();
        for name in parts {
            let Some(data) = pkg.get(&name) else { continue };
            let Ok(xml) = std::str::from_utf8(data) else { continue };
            if let Some(merged) = merge_blip_ext_lists(xml)
                && merged.as_bytes() != data
            {
                patches.insert(name, merged.into_bytes());
            }
        }
    }
    if patches.is_empty() {
        return Ok(bytes);
    }
    let mut entries: Vec<(String, Vec<u8>)> = pkg
        .names()
        .filter_map(|name| {
            let data = patches.remove(name).or_else(|| pkg.get(name).map(<[u8]>::to_vec))?;
            Some((name.to_string(), data))
        })
        .collect();
    entries.extend(extra_entries);
    craft_opc::zip_entries(&entries).map_err(|e| PptxError::Write(e.to_string()))
}

fn patch_pres_props_laser(bytes: &[u8], color: deckcraft_model::Rgba) -> Option<Vec<u8>> {
    let mut xml = String::from_utf8(bytes.to_vec()).ok()?;
    let show_open = xml.find("<p:showPr")?;
    let show_open_end = show_open + xml[show_open..].find('>')? + 1;
    let show_close = show_open_end + xml[show_open_end..].find("</p:showPr>")?;
    if xml[show_open..show_close].contains("laserClr") {
        return Some(xml.into_bytes());
    }
    let ext = format!(r#"<p:ext uri="{LASER_CLR_URI}"><p14:laserClr xmlns:p14="{NS_P14}"><a:srgbClr val="{}"/></p14:laserClr></p:ext>"#, color.hex());
    if let Some(lst) = xml[show_open_end..show_close].find("<p:extLst") {
        let lst_open = show_open_end + lst;
        let lst_close = lst_open + xml[lst_open..show_close].find("</p:extLst>")?;
        xml.insert_str(lst_close, &ext);
    } else {
        let lst = format!("<p:extLst>{ext}</p:extLst>");
        xml.insert_str(show_close, &lst);
    }
    Some(xml.into_bytes())
}

/// Write a `.pptx` package.
pub fn export(p: &Presentation) -> Result<Vec<u8>, PptxError> {
    export_as(p, "pptx")
}

/// Write a package for `ext`: `potx` (template) and `ppsx` (slide show) differ from `pptx` only in
/// the main part's content type.
pub fn export_as(p: &Presentation, ext: &str) -> Result<Vec<u8>, PptxError> {
    check_table_caps(p)?;
    check_ink_caps(p)?;
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    let mut exported = convert::pres_to_craft(p);
    audio::convert_embedded_flac(&mut exported)?;
    let bytes = craft_pptx::export_as(&exported, &DeckDefaults, &ext)?;
    patch_exported_slides(p, bytes)
}

#[cfg(test)]
mod import_theme_tests {
    use std::io::{Read, Write};

    use deckcraft_model::Presentation;

    use crate::encode_rel_target;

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

    /// A `.thmx` saved by PowerPoint: `officeDocument` points at `theme/theme/themeManager.xml`
    /// (`<a:themeManager>`), which relates to `entry_name` via `rel_target`.
    fn thmx_with_theme_manager_part(pptx: &[u8], rel_target: &str, entry_name: &str) -> Vec<u8> {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(pptx)).unwrap();
        let mut theme = String::new();
        z.by_name("ppt/theme/theme1.xml").unwrap().read_to_string(&mut theme).unwrap();
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        out.start_file("[Content_Types].xml", o).unwrap();
        let content_types = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/theme/theme/themeManager.xml" ContentType="application/vnd.openxmlformats-officedocument.themeManager+xml"/><Override PartName="/{entry_name}" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/></Types>"#
        );
        out.write_all(content_types.as_bytes()).unwrap();
        out.start_file("_rels/.rels", o).unwrap();
        out.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="theme/theme/themeManager.xml"/></Relationships>"#).unwrap();
        out.start_file("theme/theme/themeManager.xml", o).unwrap();
        out.write_all(br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><a:themeManager xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"/>"#).unwrap();
        out.start_file("theme/theme/_rels/themeManager.xml.rels", o).unwrap();
        let manager_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="{rel_target}"/></Relationships>"#
        );
        out.write_all(manager_rels.as_bytes()).unwrap();
        out.start_file(entry_name, o).unwrap();
        out.write_all(theme.as_bytes()).unwrap();
        out.finish().unwrap().into_inner()
    }

    fn thmx_with_theme_manager(pptx: &[u8]) -> Vec<u8> {
        thmx_with_theme_manager_part(pptx, "theme1.xml", "theme/theme/theme1.xml")
    }

    #[test]
    fn encode_rel_target_preserves_ordinary_and_encodes_uri_sensitive_chars() {
        assert_eq!(encode_rel_target("theme/theme/theme1.xml"), "theme/theme/theme1.xml");
        assert_eq!(encode_rel_target("theme/theme/Harbour#1.xml"), "theme/theme/Harbour%231.xml");
        assert_eq!(encode_rel_target("theme/theme/100% theme?.xml"), "theme/theme/100%25%20theme%3F.xml");
        assert_eq!(encode_rel_target("theme/theme/Harbour%231.xml"), "theme/theme/Harbour%25231.xml");
    }

    #[test]
    fn reads_thmx_theme_manager_with_encoded_and_literal_percent_names() {
        let pptx = crate::export(&custom()).unwrap();
        for (rel_target, entry_name) in [
            ("Harbour%231.xml", "theme/theme/Harbour#1.xml"),
            ("Harbour%25231.xml", "theme/theme/Harbour%231.xml"),
            ("100%25%20Harbour.xml", "theme/theme/100% Harbour.xml"),
        ] {
            let bytes = thmx_with_theme_manager_part(&pptx, rel_target, entry_name);
            let (t, _) = crate::import_theme(&bytes).unwrap();
            assert_eq!(t.name, "Harbour", "{rel_target} -> {entry_name}");
        }
    }

    #[test]
    fn keeps_the_selected_theme_when_an_encoded_sibling_part_exists() {
        let pptx = crate::export(&custom()).unwrap();
        let bytes = thmx_with_theme_manager_part(&pptx, "Harbour%231.xml", "theme/theme/Harbour%231.xml");
        let mut src = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut decoy = String::new();
        src.by_name("theme/theme/Harbour%231.xml").unwrap().read_to_string(&mut decoy).unwrap();
        assert!(decoy.contains(r#"name="Harbour""#));
        let decoy = decoy.replacen(r#"name="Harbour""#, r#"name="Decoy""#, 1);
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for i in 0..src.len() {
            out.raw_copy_file(src.by_index_raw(i).unwrap()).unwrap();
        }
        out.start_file("theme/theme/Harbour%25231.xml", zip::write::SimpleFileOptions::default()).unwrap();
        out.write_all(decoy.as_bytes()).unwrap();
        let (t, _) = crate::import_theme(&out.finish().unwrap().into_inner()).unwrap();
        assert_eq!(t.name, "Harbour");
    }

    #[test]
    fn reads_the_theme_of_a_pptx_and_of_a_thmx() {
        let pptx = crate::export(&custom()).unwrap();
        for bytes in [pptx.clone(), thmx(&pptx), thmx_with_theme_manager(&pptx)] {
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
        // A themeManager package whose theme relationship is missing still fails.
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        out.start_file("[Content_Types].xml", o).unwrap();
        out.write_all(br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/></Types>"#).unwrap();
        out.start_file("_rels/.rels", o).unwrap();
        out.write_all(br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="theme/theme/themeManager.xml"/></Relationships>"#).unwrap();
        out.start_file("theme/theme/themeManager.xml", o).unwrap();
        out.write_all(br#"<a:themeManager xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"/>"#).unwrap();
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
