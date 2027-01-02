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
/// PowerPoint's `asvg:svgBlip` extension: a vector placeholder rides in the blip's extension
/// list, with no `r:embed` on the blip itself.
const SVG_BLIP_URI: &str = "{96DAC541-7B7A-43D3-8B79-37D633B846F1}";
const NS_ASVG: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";

/// One Cameo the export must mark, keyed by the shape id the writer gave its picture.
struct CameoOut {
    spid: u32,
    cameo: deckcraft_model::Cameo,
    /// The fill is an embedded SVG placeholder: PowerPoint keeps it as `asvg:svgBlip`.
    svg_fill: bool,
}

fn is_svg_item(m: &deckcraft_model::MediaItem) -> bool {
    m.content_type == "image/svg+xml" || m.name.to_ascii_lowercase().ends_with(".svg")
}

fn collect_cameos(p: &Presentation, shapes: &[Shape], out: &mut Vec<CameoOut>) {
    assign_spids(shapes, |spid, s| {
        if !s.is_cameo() {
            return;
        }
        let Some(cameo) = s.cameo.clone() else { return };
        let svg_fill = match &s.kind {
            ShapeKind::Picture { fill } => p.media(fill.media).is_some_and(|m| is_svg_item(m) && !(m.data.is_empty() && m.link.is_some())),
            _ => false,
        };
        out.push(CameoOut { spid, cameo, svg_fill });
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

/// Add the Cameo extension to the pictures that carry one, just inside `p:cNvPicPr`, and write a
/// vector placeholder's relationship into its blip's `asvg:svgBlip` extension.
fn patch_slide_cameo(bytes: &[u8], cameos: &[CameoOut]) -> Vec<u8> {
    if cameos.is_empty() {
        return bytes.to_vec();
    }
    let mut xml = String::from_utf8_lossy(bytes).into_owned();
    for cam in cameos {
        let id = cam.spid;
        let marker = format!("<p:cNvPr id=\"{id}\"");
        if let Some(at) = xml.find(&marker)
            && let Some((_, shape_end)) = owning_shape_end(&xml, at, xml.len())
            && let Some(open) = xml[at..shape_end].find("<p:cNvPicPr").map(|o| at + o)
            && let Some(end) = xml[open..shape_end].find('>')
        {
            let close = open + end + 1;
            // Only this picture's non-visual properties matter: a marker written for an earlier
            // Cameo on the same slide must not suppress later ones.
            if !xml[open..close].contains("liveFeedProps") {
                let feed = cam
                    .cameo
                    .raw
                    .as_deref()
                    .and_then(|raw| {
                        let doc = craft_drawingml::xmlx::parse(raw.as_bytes()).ok()?;
                        if doc.local() != "liveFeedProps" {
                            return None;
                        }
                        if feed_has_rel_refs(&doc) {
                            return None;
                        }
                        Some(doc.to_xml())
                    })
                    .unwrap_or_else(|| format!("<alf:liveFeedProps xmlns:alf=\"{NS_ALF}\"/>"));
                let ext = format!("<a:extLst><a:ext uri=\"{LIVE_FEED_URI}\">{feed}</a:ext></a:extLst>");
                let close_tag = xml[open..].find("</p:cNvPicPr>").map(|o| open + o).unwrap_or(close);
                xml.insert_str(close_tag, &ext);
            }
        }
        if cam.svg_fill {
            patch_svg_blip(&mut xml, id);
        }
    }
    xml.into_bytes()
}

/// Rewrite the blip of picture `id` into the form PowerPoint writes for a vector placeholder: the
/// blip itself names no image and the relationship rides in its `asvg:svgBlip` extension, after
/// the adjustments the blip carries.
fn patch_svg_blip(xml: &mut String, id: u32) {
    let marker = format!("<p:cNvPr id=\"{id}\"");
    let Some(at) = xml.find(&marker) else { return };
    let after = at + marker.len();
    let Some((ShapeOwner::Pic, pic_end)) = owning_shape_end(xml, at, after) else { return };
    let Some(bl) = xml[after..pic_end].find("<a:blip").map(|o| after + o) else { return };
    let Some(gt) = xml[bl..pic_end].find('>').map(|o| bl + o) else { return };
    let Some(rid) = xml[bl..gt].find("r:embed=\"").and_then(|o| {
        let start = bl + o + "r:embed=\"".len();
        let len = xml[start..pic_end].find('"')?;
        Some(xml[start..start + len].to_string())
    }) else {
        return;
    };
    let ext = format!("<a:ext uri=\"{SVG_BLIP_URI}\"><asvg:svgBlip xmlns:asvg=\"{NS_ASVG}\" r:embed=\"{rid}\"/></a:ext>");
    if xml.as_bytes().get(gt - 1) == Some(&b'/') {
        xml.replace_range(bl..gt + 1, &format!("<a:blip><a:extLst>{ext}</a:extLst></a:blip>"));
        return;
    }
    // The blip keeps its adjustments; only its own relationship moves into the extension.
    let tag = xml[bl..=gt].replace(&format!(" r:embed=\"{rid}\""), "");
    xml.replace_range(bl..gt + 1, &tag);
    let Some(close) = xml[bl..].find("</a:blip>").map(|o| bl + o) else { return };
    // A blip that already carries an extension list (an artistic effect) keeps it: the SVG
    // extension joins that list, so the importer still finds the relationship it needs.
    match xml[bl..close].find("<a:extLst>") {
        Some(at) => {
            let at = bl + at;
            xml.insert_str(at + "<a:extLst>".len(), &ext);
        }
        None => xml.insert_str(close, &format!("<a:extLst>{ext}</a:extLst>")),
    }
}

/// Does this feed (or anything under it) use a relationship id in the `r:` namespace?
/// Only `r:`-prefixed attributes are relationship references; other prefixed attributes
/// (e.g. `v:id`) are ordinary data and must be preserved.
fn feed_has_rel_refs(el: &craft_xml::El) -> bool {
    if el.attrs.iter().any(|(k, v)| {
        !v.is_empty()
            && k.starts_with("r:")
            && matches!(k.rsplit(':').next(), Some("id" | "embed" | "link" | "dm" | "lo" | "qs" | "cs" | "pict" | "href"))
    }) {
        return true;
    }
    el.elements().any(feed_has_rel_refs)
}

/// Collects the first `liveFeedProps` under each picture, serialized with every namespace
/// declaration its prefixes need from the ancestors of the feed element: the kept fragment is
/// written back into a different `a:ext` on export, so a declaration on the slide root, wrapper
/// or `p:cNvPicPr` must travel with it or the output uses an unbound prefix.
#[allow(clippy::only_used_in_recursion)]
fn scan_cameo_feeds(
    el: &craft_xml::El,
    scope: &mut Vec<Vec<(String, String)>>,
    pic: Option<u32>,
    captured: &mut bool,
    out: &mut Vec<(u32, String)>,
    budget: &std::cell::Cell<usize>,
    depth: usize,
) {
    if depth > 256 || out.len() >= 10_000 {
        return;
    }
    let decls: Vec<(String, String)> = craft_drawingml::xmlx::ns_decls(el);
    let pushed = !decls.is_empty();
    if pushed {
        scope.push(decls);
    }
    let mut local = false;
    let (pic, captured) = if el.is(craft_xml::Local("pic")) {
        let id = el.child(craft_xml::Local("nvPicPr")).and_then(|n| n.child(craft_xml::Local("cNvPr"))).and_then(|c| c.attr_u32("id"));
        (id, &mut local)
    } else {
        (pic, captured)
    };
    if let Some(id) = pic {
        if el.is(craft_xml::Local("liveFeedProps")) {
            // Match the namespace URI, not the conventional `alf` prefix: a foreign element
            // with the same local name must not become a Cameo.
            let prefix = el.name.split_once(':').map_or("", |(p, _)| p);
            let bound = scope.iter().rev().flat_map(|d| d.iter()).find(|(k, _)| k.strip_prefix("xmlns:") == Some(prefix)).map(|(_, v)| v.as_str());
            if (prefix.is_empty() || bound == Some(NS_ALF)) && !*captured {
                // Nearest binding first, so an inner declaration shadows an outer one of the same
                // prefix; `keep_with` skips keys already present on the feed element itself.
                let flat: Vec<(String, String)> = scope.iter().rev().flat_map(|d| d.iter().cloned()).collect();
                let raw = craft_drawingml::xmlx::keep_with(el, &[flat.as_slice()], None);
                if !raw.is_empty() {
                    out.push((id, raw));
                    *captured = true;
                }
            }
        } else {
            for c in el.elements() {
                scan_cameo_feeds(c, scope, Some(id), captured, out, budget, depth + 1);
            }
        }
    } else if !el.is(craft_xml::Local("liveFeedProps")) {
        for c in el.elements() {
            scan_cameo_feeds(c, scope, None, captured, out, budget, depth + 1);
        }
    }
    if pushed {
        scope.pop();
    }
}

/// Read Cameo markers back and attach them to the shapes the shared importer produced.
fn apply_cameo(bytes: &[u8], shapes: &mut [deckcraft_model::Shape]) {
    let Ok(mut el) = craft_drawingml::xmlx::parse(bytes) else { return };
    // Use the same Choice/Fallback decision as the slide reader before reading metadata, so an
    // inactive branch's feed cannot land on the branch the reader actually imported.
    craft_drawingml::xmlx::resolve_mc(&mut el);
    let mut feeds = Vec::new();
    let mut scope = Vec::new();
    let mut captured = false;
    let budget = std::cell::Cell::new(1usize << 20);
    scan_cameo_feeds(&el, &mut scope, None, &mut captured, &mut feeds, &budget, 0);
    for (id, raw) in feeds.into_iter().take(10_000) {
        let cameo = deckcraft_model::Cameo { live: true, raw: Some(raw), ..Default::default() };
        set_cameo_by_id(shapes, id, cameo);
    }
}

/// What the shared blip reader needs while deckcraft reads a vector placeholder: the slide's
/// relationships, and each image part registered on the presentation.
struct SvgBlipSrc<'a, 'b> {
    pkg: &'a mut craft_opc::LazyPackage<'b>,
    rels: craft_opc::Rels,
    pres: &'a mut Presentation,
}

impl craft_drawingml::part::Source for SvgBlipSrc<'_, '_> {
    fn rel(&self, id: &str) -> Option<craft_drawingml::part::Rel> {
        self.rels.by_id(id).map(|r| craft_drawingml::part::Rel { target: r.target.clone(), external: r.external })
    }
    fn media(&mut self, target: &str, external: bool) -> Option<craft_drawingml::MediaId> {
        if external {
            return None;
        }
        let bytes = self.pkg.read_limited(target, craft_pptx::MAX_PART).ok()??;
        let name = craft_opc::file_of(target).to_string();
        let id = self.pres.add_media(&name, media_content_type(target), bytes)?;
        Some(craft_drawingml::MediaId(id.0))
    }
}

/// The shared reader follows only the blip's own `r:embed`, so a vector placeholder — whose image
/// lives in the blip's `asvg:svgBlip` extension and nowhere else — reads as a shape with no fill.
/// Read those fills here from the extension, so the picture and its adjustments survive.
///
/// The reader also reallocates raw file ids outside `2..1<<30` (and duplicates), so this follows
/// the resolved raw slide tree and the imported shapes together: each element the reader turned
/// into a shape consumes the next shape of its group, and the fill is attached to that shape's
/// model id instead of the raw `cNvPr` id.
fn svg_blip_fills(
    pkg: &mut craft_opc::LazyPackage<'_>,
    part: &str,
    raw: &craft_xml::El,
    shapes: &[Shape],
    pres: &mut Presentation,
) -> Vec<(u32, deckcraft_model::style::PictureFill)> {
    let Ok(rels) = pkg.rels(part) else { return Vec::new() };
    // The shared reader resolves markup-compatibility branches before reading the slide: keep the
    // 3-D model alternates it keeps, and take the active branch for everything else.
    let mut active = raw.clone();
    {
        let keep = |ac: &craft_xml::El| ac.children(craft_xml::Local("Choice")).any(|ch| has_model3d(ch, &rels));
        craft_drawingml::xmlx::resolve_mc_keeping(&mut active, &keep);
    }
    let Some(tree) = active.child(craft_xml::Local("cSld")).and_then(|c| c.child(craft_xml::Local("spTree"))) else {
        return Vec::new();
    };
    let mut src = SvgBlipSrc { pkg, rels, pres };
    let mut out = Vec::new();
    walk_svg_pics(tree, shapes, &mut src, &mut out, 0);
    out
}

fn walk_svg_pics(
    parent: &craft_xml::El,
    shapes: &[Shape],
    src: &mut SvgBlipSrc<'_, '_>,
    out: &mut Vec<(u32, deckcraft_model::style::PictureFill)>,
    depth: usize,
) {
    if depth > 32 {
        return;
    }
    let mut next = 0usize;
    for e in parent.elements() {
        match e.local() {
            "sp" | "cxnSp" | "graphicFrame" => next += 1,
            "pic" => {
                if let Some(shape) = shapes.get(next)
                    && let Some(fill) = svg_blip_fill(src, e)
                {
                    out.push((shape.id.0, fill));
                }
                next += 1;
            }
            "grpSp" => {
                if let Some(shape) = shapes.get(next)
                    && let ShapeKind::Group { children, .. } = &shape.kind
                {
                    walk_svg_pics(e, children, src, out, depth + 1);
                }
                next += 1;
            }
            "contentPart" => {
                // The reader imports a model only when its media part was retained; an entry
                // whose checksum failed is left out, so `next` must not advance for it.
                if imported_model3d(shapes, next) {
                    next += 1;
                }
            }
            "AlternateContent" => {
                // A kept 3-D-model alternate reads as the model's shape when its media was
                // retained, and otherwise as the fallback picture: the shape at this slot says
                // which one the reader produced.
                if imported_model3d(shapes, next) {
                    next += 1;
                } else if let Some(p) = fallback_pic(e)
                    && let Some(shape) = shapes.get(next)
                {
                    if let Some(fill) = svg_blip_fill(src, p) {
                        out.push((shape.id.0, fill));
                    }
                    next += 1;
                }
            }
            _ => {}
        }
    }
}

/// The `p:pic` a kept 3-D-model alternate falls back to, as the shared reader reads it.
fn fallback_pic(ac: &craft_xml::El) -> Option<&craft_xml::El> {
    ac.child(craft_xml::Local("Fallback")).and_then(|fb| fb.elements().find(|c| c.is(craft_xml::Local("pic"))))
}

/// A relationship to an embedded 3-D model (`.glb`), as the shared reader recognizes one.
fn is_model3d_rel(rel: &craft_opc::Rel) -> bool {
    !rel.external && (rel.kind() == "model3d" || rel.target.to_ascii_lowercase().ends_with(".glb"))
}

/// Does any `p:contentPart` under `el` name a readable 3-D model?
fn has_model3d(el: &craft_xml::El, rels: &craft_opc::Rels) -> bool {
    fn rec(el: &craft_xml::El, rels: &craft_opc::Rels, depth: usize) -> bool {
        if depth > 16 {
            return false;
        }
        if el.is(craft_xml::Local("contentPart"))
            && let Some(id) = el.attr_local("r:id").filter(|s| !s.is_empty())
            && rels.by_id(id).is_some_and(is_model3d_rel)
        {
            return true;
        }
        el.elements().any(|c| rec(c, rels, depth + 1))
    }
    rec(el, rels, 0)
}

/// Did the shared reader import a 3-D model shape at `next`? A `.glb` ZIP entry with a failed
/// checksum is indexed but unreadable: the reader's package leaves it out, so it imports no shape
/// for the content part. The imported shapes are what the reader retained, while
/// `LazyPackage::has` would only report the archive index.
fn imported_model3d(shapes: &[Shape], next: usize) -> bool {
    matches!(shapes.get(next).map(|s| &s.kind), Some(ShapeKind::Model3d { .. }))
}

/// A picture's fill read from its `asvg:svgBlip` extension, when its blip names no image itself.
fn svg_blip_fill(src: &mut SvgBlipSrc<'_, '_>, pic: &craft_xml::El) -> Option<deckcraft_model::style::PictureFill> {
    let fill = pic.child(craft_xml::Local("blipFill"))?;
    let blip = fill.child(craft_xml::Local("blip"))?;
    // Only a blip that names no image of its own; one with an `r:embed` was already read.
    if blip.attr_local("r:embed").is_some_and(|v| !v.is_empty()) || blip.attr_local("r:link").is_some_and(|v| !v.is_empty()) {
        return None;
    }
    let rid = blip
        .child(craft_xml::Local("extLst"))
        .and_then(|exts| {
            exts.elements()
                .filter(|e| e.is(craft_xml::Local("ext")) && e.attr_local("uri") == Some(SVG_BLIP_URI))
                .find_map(|e| e.child(craft_xml::Local("svgBlip")).and_then(|s| s.attr_local("r:embed")).filter(|v| !v.is_empty()))
        })?
        .to_string();
    let mut el = fill.clone();
    if let Some(b) = el.child_mut(craft_xml::Local("blip")) {
        b.attrs.push(("r:embed".to_string(), rid));
    }
    craft_drawingml::read::blip_fill(src, &el).map(convert::picture_fill_from)
}

fn apply_picture_fills(shapes: &mut [deckcraft_model::Shape], fills: Vec<(u32, deckcraft_model::style::PictureFill)>) {
    for (id, fill) in fills {
        set_picture_fill_by_id(shapes, id, fill);
    }
}

fn set_picture_fill_by_id(shapes: &mut [deckcraft_model::Shape], id: u32, fill: deckcraft_model::style::PictureFill) -> bool {
    for s in shapes.iter_mut() {
        if s.id.0 == id {
            match &mut s.kind {
                // A poster is only the clip's picture: keep the clip and its playback settings.
                ShapeKind::Media(clip) => {
                    clip.poster = Some(fill.media);
                    clip.crop = fill.crop;
                }
                _ => s.kind = ShapeKind::Picture { fill },
            }
            return true;
        }
        if let ShapeKind::Group { children, .. } = &mut s.kind
            && set_picture_fill_by_id(children, id, fill.clone())
        {
            return true;
        }
    }
    false
}

/// Private recording extensions: PowerPoint ignores them, DeckCraft reads the take back.
const LASER_EXT_URI: &str = "{D3C4A571-1A5E-4E01-9C11-DEC0A7710001}";
const INK_EXT_URI: &str = "{D3C4A571-1A5E-4E01-9C11-DEC0A7710002}";
const NARRATION_EXT_URI: &str = "{D3C4A571-1A5E-4E01-9C11-DEC0A7710003}";
const SHOW_EXT_URI: &str = "{D3C4A571-1A5E-4E01-9C11-DEC0A7710004}";
const NS_DC: &str = "https://deckcraft.app/ns/laser";
const NS_DC_INK: &str = "https://deckcraft.app/ns/ink";
const NS_DC_NARRATION: &str = "https://deckcraft.app/ns/narration";
const NS_DC_SHOW: &str = "https://deckcraft.app/ns/show";

/// Add one private extension to the slide's extension list. Both recording extensions may be
/// present: the list is created once and every later extension is appended inside it.
fn insert_slide_ext(xml: &mut String, uri: &str, ext: &str) {
    // A slide can already carry this recording extension (a previous save, or a take that
    // touched the slide earlier): replace it so the current take wins instead of being skipped.
    if let Some(at) = xml.find(&format!("uri=\"{uri}\""))
        && let Some(start) = xml[..at].rfind("<p:ext")
        && let Some(open_end) = xml[start..].find('>')
    {
        let open_end = start + open_end + 1;
        let self_closing = xml[..open_end].ends_with("/>");
        let end =
            if self_closing { open_end } else { xml[open_end..].find("</p:ext>").map_or(open_end, |close| open_end + close + "</p:ext>".len()) };
        xml.replace_range(start..end, ext);
        return;
    }
    if let Some(start) = xml.find("<p:extLst>")
        && let Some(end) = xml[start..].find("</p:extLst>")
    {
        xml.insert_str(start + end, ext);
        return;
    }
    // CT_CommonSlideData puts extLst after the slide content, not before spTree.
    if let Some(at) = xml.rfind("</p:cSld>") {
        xml.insert_str(at, &format!("<p:extLst>{ext}</p:extLst>"));
    }
}

fn xml_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Attribute-value normalization turns a literal tab, newline or carriage return into
            // a space, so the saved name would come back changed. A character reference keeps
            // the value: the parser resolves it before the attribute is read.
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Whether a name carries a character XML 1.0 forbids in an attribute value: the C0 controls
/// other than tab, newline and carriage return, and the non-characters.
fn xml_forbids(value: &str) -> bool {
    value.chars().any(|ch| {
        let code = ch as u32;
        (code < 0x20 && code != 0x09 && code != 0x0A && code != 0x0D) || code == 0xFFFE || code == 0xFFFF
    })
}

/// Add or replace one DeckCraft extension on `ppt/presentation.xml`.
fn insert_pres_ext(xml: &mut String, uri: &str, ext: &str) {
    if let Some(at) = xml.find(&format!("uri=\"{uri}\""))
        && let Some(start) = xml[..at].rfind("<p:ext")
        && let Some(open_end) = xml[start..].find('>')
    {
        let open_end = start + open_end + 1;
        let self_closing = xml[..open_end].ends_with("/>");
        let end =
            if self_closing { open_end } else { xml[open_end..].find("</p:ext>").map_or(open_end, |close| open_end + close + "</p:ext>".len()) };
        xml.replace_range(start..end, ext);
        return;
    }
    if let Some(start) = xml.find("<p:extLst>")
        && let Some(end) = xml[start..].find("</p:extLst>")
    {
        xml.insert_str(start + end, ext);
        return;
    }
    if let Some(at) = xml.rfind("</p:presentation>") {
        xml.insert_str(at, &format!("<p:extLst>{ext}</p:extLst>"));
    }
}

/// The presentation-level DeckCraft extension: the show's laser colour and the original file
/// name of each media part, which the shared writer names after its generated part.
fn show_ext_xml(p: &Presentation, pkg: &craft_opc::Package) -> String {
    let lc = p.show.laser_color;
    let mut body = format!("<dc:laser r=\"{}\" g=\"{}\" b=\"{}\" a=\"{}\"/>", lc.r, lc.g, lc.b, lc.a);
    let mut used = vec![false; p.media.len()];
    for part in pkg.names().filter(|n| n.starts_with("ppt/media/")) {
        let Some(bytes) = pkg.get(part) else { continue };
        let file = part.rsplit('/').next().unwrap_or(part);
        let ext = file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        let same_ext = |name: &str| name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()) == ext;
        let found = p
            .media
            .iter()
            .enumerate()
            .position(|(i, item)| !used[i] && item.data.as_slice() == bytes && same_ext(&item.name))
            .or_else(|| p.media.iter().enumerate().position(|(i, item)| !used[i] && item.data.as_slice() == bytes));
        let Some(i) = found else { continue };
        used[i] = true;
        if p.media[i].name != file {
            // A name with a character XML forbids cannot be written at all: the package would
            // not parse, and PowerPoint would ask to repair it. Such a name is dropped, so the
            // part keeps the name the writer gave it.
            if !xml_forbids(&p.media[i].name) {
                body.push_str(&format!("<dc:media p=\"{}\" n=\"{}\"/>", xml_attr(file), xml_attr(&p.media[i].name)));
            }
        }
    }
    format!("<p:ext uri=\"{SHOW_EXT_URI}\"><dc:show xmlns:dc=\"{NS_DC_SHOW}\">{body}</dc:show></p:ext>")
}

fn patch_slide_laser(bytes: &[u8], trace: &deckcraft_model::LaserTrace) -> Vec<u8> {
    let mut xml = String::from_utf8_lossy(bytes).into_owned();
    let mut body = String::new();
    for p in trace.points.iter().take(4096) {
        if !p.x.is_finite() || !p.y.is_finite() {
            continue;
        }
        use std::fmt::Write as _;
        let x = p.x.clamp(-1.0e7, 1.0e7);
        let y = p.y.clamp(-1.0e7, 1.0e7);
        let _ = write!(body, "<dc:pt x=\"{x:.3}\" y=\"{y:.3}\" t=\"{}\"/>", p.t_ms.min(3_600_000));
    }
    if !body.is_empty() {
        let ext = format!(
            "<p:ext uri=\"{LASER_EXT_URI}\"><dc:laser xmlns:dc=\"{NS_DC}\" r=\"{}\" g=\"{}\" b=\"{}\">{body}</dc:laser></p:ext>",
            trace.color.r, trace.color.g, trace.color.b
        );
        insert_slide_ext(&mut xml, LASER_EXT_URI, &ext);
    }
    xml.into_bytes()
}

/// Stroke times in export order. `None` is written as an empty sample so a recorded stroke
/// never inherits the time of the stroke before it; ordinary ink writes no extension at all.
fn collect_ink_times(shapes: &[deckcraft_model::Shape], out: &mut Vec<Option<u32>>) {
    for shape in shapes {
        match &shape.kind {
            deckcraft_model::ShapeKind::Ink { strokes } => out.extend(strokes.iter().map(|s| s.at_ms)),
            deckcraft_model::ShapeKind::Group { children, .. } => collect_ink_times(children, out),
            _ => {}
        }
    }
}

fn collect_narration_ids(shapes: &[deckcraft_model::Shape], out: &mut Vec<(u32, u32, u32)>) {
    let mut ordinal = 0u32;
    assign_spids(shapes, |spid, shape| {
        if let ShapeKind::Media(clip) = &shape.kind {
            if clip.narration {
                out.push((spid, clip.media.0, ordinal));
            }
            ordinal = ordinal.saturating_add(1);
        }
    });
}

fn patch_slide_narration(bytes: &[u8], ids: &[(u32, u32, u32)]) -> Vec<u8> {
    if ids.is_empty() {
        return bytes.to_vec();
    }
    let mut body = String::new();
    for (id, media, ordinal) in ids.iter().take(10_000) {
        use std::fmt::Write as _;
        let _ = write!(body, "<dc:n id=\"{id}\" m=\"{media}\" o=\"{ordinal}\"/>");
    }
    let ext = format!("<p:ext uri=\"{NARRATION_EXT_URI}\"><dc:narration xmlns:dc=\"{NS_DC_NARRATION}\">{body}</dc:narration></p:ext>");
    let mut xml = String::from_utf8_lossy(bytes).into_owned();
    insert_slide_ext(&mut xml, NARRATION_EXT_URI, &ext);
    xml.into_bytes()
}

fn attr_local<'a>(attrs: &'a [(String, String)], local: &str) -> Option<&'a str> {
    attrs.iter().find(|(name, _)| name.rsplit(':').next() == Some(local)).map(|(_, value)| value.as_str())
}

fn read_slide_narration(bytes: &[u8]) -> Option<Vec<u32>> {
    let el = craft_drawingml::xmlx::parse(bytes).ok()?;
    let mut ids = Vec::new();
    for node in el.descendants() {
        if node.local() != "ext" || attr_local(&node.attrs, "uri") != Some(NARRATION_EXT_URI) {
            continue;
        }
        for child in node.descendants() {
            // Bind the marker to the shape it names (`id`, the exported spid), not to its place
            // among media clips: a missing narration media part leaves its shape in place, so
            // ordinary audio after it keeps its own non-narration state.
            if child.local() == "n"
                && let Some(id) = attr_local(&child.attrs, "id").and_then(|v| v.parse::<u32>().ok())
            {
                ids.push(id);
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Some(ids)
}

fn apply_narration(shapes: &mut [deckcraft_model::Shape], ids: &[u32]) {
    let ids: std::collections::HashSet<u32> = ids.iter().copied().collect();
    fn walk(shapes: &mut [deckcraft_model::Shape], ids: &std::collections::HashSet<u32>) {
        for shape in shapes {
            let spid = shape.id.0;
            match &mut shape.kind {
                deckcraft_model::ShapeKind::Media(clip) => {
                    if ids.contains(&spid) {
                        clip.narration = true;
                    }
                }
                deckcraft_model::ShapeKind::Group { children, .. } => walk(children, ids),
                _ => {}
            }
        }
    }
    walk(shapes, &ids);
}

fn patch_slide_ink_times(bytes: &[u8], times: &[Option<u32>]) -> Vec<u8> {
    let mut xml = String::from_utf8_lossy(bytes).into_owned();
    if times.is_empty() || times.iter().all(Option::is_none) {
        return xml.into_bytes();
    }
    let mut body = String::new();
    for time in times.iter().take(10_000) {
        use std::fmt::Write as _;
        match time {
            Some(ms) => {
                let _ = write!(body, "<dc:s t=\"{}\"/>", (*ms).min(3_600_000));
            }
            None => body.push_str("<dc:s/>"),
        }
    }
    let ext = format!("<p:ext uri=\"{INK_EXT_URI}\"><dc:ink xmlns:dc=\"{NS_DC_INK}\">{body}</dc:ink></p:ext>");
    insert_slide_ext(&mut xml, INK_EXT_URI, &ext);
    xml.into_bytes()
}

/// The most samples one slide's ink extension may contribute. A deck's own ink is far below it;
/// a document that repeats samples is not.
const MAX_INK_SAMPLES: usize = 100_000;

fn read_slide_ink_times(bytes: &[u8]) -> Option<Vec<Option<u32>>> {
    let el = craft_drawingml::xmlx::parse(bytes).ok()?;
    let mut times = Vec::new();
    // Each sample is collected once, even when matching extensions nest: the same `<dc:s>` must
    // not be counted again for an enclosing extension. The budget bounds the collection, so a
    // document that repeats samples cannot allocate without limit.
    let mut seen = std::collections::HashSet::new();
    for ext in el.descendants().filter(|e| e.local() == "ext" && attr_local(&e.attrs, "uri") == Some(INK_EXT_URI)) {
        for stroke in ext.descendants().filter(|e| e.local() == "s") {
            if times.len() >= MAX_INK_SAMPLES {
                break;
            }
            if !seen.insert(sample_identity(stroke)) {
                continue;
            }
            times.push(attr_local(&stroke.attrs, "t").and_then(|v| v.parse::<u32>().ok()).map(|ms| ms.min(3_600_000)));
        }
    }
    (!times.is_empty()).then_some(times)
}

/// A sample's identity in the parsed tree: the element's own address. The tree is one value, so
/// the same element reached through two extensions is the same address and is recognised as one
/// sample.
fn sample_identity(stroke: &craft_xml::El) -> usize {
    stroke as *const craft_xml::El as usize
}

fn count_ink_strokes(shapes: &[deckcraft_model::Shape]) -> usize {
    shapes
        .iter()
        .map(|shape| match &shape.kind {
            deckcraft_model::ShapeKind::Ink { strokes } => strokes.len(),
            deckcraft_model::ShapeKind::Group { children, .. } => count_ink_strokes(children),
            _ => 0,
        })
        .sum()
}

/// Restore recorded times only when the extension has exactly one sample per imported stroke.
fn apply_ink_times(shapes: &mut [deckcraft_model::Shape], times: &[Option<u32>]) {
    if count_ink_strokes(shapes) != times.len() {
        return;
    }
    fn walk(shapes: &mut [deckcraft_model::Shape], times: &mut impl Iterator<Item = Option<u32>>) {
        for shape in shapes {
            match &mut shape.kind {
                deckcraft_model::ShapeKind::Ink { strokes } => {
                    for stroke in strokes {
                        stroke.at_ms = times.next().flatten();
                    }
                }
                deckcraft_model::ShapeKind::Group { children, .. } => walk(children, times),
                _ => {}
            }
        }
    }
    walk(shapes, &mut times.iter().copied());
}

fn read_slide_laser(bytes: &[u8]) -> Option<deckcraft_model::LaserTrace> {
    let el = craft_drawingml::xmlx::parse(bytes).ok()?;
    read_slide_laser_from(&el, |pt| {
        let x = attr_local(&pt.attrs, "x")?.parse::<f64>().ok()?;
        let y = attr_local(&pt.attrs, "y")?.parse::<f64>().ok()?;
        let t_ms = attr_local(&pt.attrs, "t").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0).min(3_600_000.0) as u32;
        Some(deckcraft_model::LaserSample { x, y, t_ms })
    })
}

/// The last non-empty laser trace under the matching extensions. A nested matching extension
/// contributes its lasers again after the enclosing extension's list, exactly as the original
/// nested loops did; walking the tree once and parsing every point and laser once avoids
/// re-converting and re-sorting the same points for every enclosing extension.
fn read_slide_laser_from<'a>(
    root: &'a craft_xml::El,
    mut parse_pt: impl FnMut(&'a craft_xml::El) -> Option<deckcraft_model::LaserSample>,
) -> Option<deckcraft_model::LaserTrace> {
    struct Scan {
        /// Preorder half-open ranges `(start, end)` of each matching extension's descendants.
        ext_ranges: Vec<(usize, usize)>,
        /// Preorder position and parsed trace of every laser under a matching extension.
        lasers: Vec<(usize, Option<deckcraft_model::LaserTrace>)>,
        pos: usize,
        points: std::collections::HashMap<usize, Option<deckcraft_model::LaserSample>>,
    }
    fn walk<'a>(
        e: &'a craft_xml::El,
        inside_ext: bool,
        scan: &mut Scan,
        parse_pt: &mut impl FnMut(&'a craft_xml::El) -> Option<deckcraft_model::LaserSample>,
    ) {
        let start = scan.pos;
        scan.pos += 1;
        let matching = e.local() == "ext" && attr_local(&e.attrs, "uri") == Some(LASER_EXT_URI);
        let ext_at = matching.then(|| {
            scan.ext_ranges.push((start, 0));
            scan.ext_ranges.len() - 1
        });
        if inside_ext && e.local() == "laser" {
            let color = deckcraft_model::Rgba::rgb(
                attr_local(&e.attrs, "r").and_then(|v| v.parse::<u16>().ok()).map_or(255, |v| v.min(255) as u8),
                attr_local(&e.attrs, "g").and_then(|v| v.parse::<u16>().ok()).map_or(255, |v| v.min(255) as u8),
                attr_local(&e.attrs, "b").and_then(|v| v.parse::<u16>().ok()).map_or(255, |v| v.min(255) as u8),
            );
            let mut points: Vec<_> = e
                .descendants()
                .filter(|pt| pt.local() == "pt")
                .filter_map(|pt| {
                    let key = std::ptr::from_ref(pt) as usize;
                    if let Some(cached) = scan.points.get(&key) {
                        return cached.clone();
                    }
                    let parsed = parse_pt(pt);
                    scan.points.insert(key, parsed.clone());
                    parsed
                })
                .collect();
            points.sort_by_key(|p| p.t_ms);
            let trace = (!points.is_empty()).then_some(deckcraft_model::LaserTrace { color, points });
            scan.lasers.push((start, trace));
        }
        let child_inside = inside_ext || matching;
        for node in &e.children {
            if let craft_xml::Node::El(child) = node {
                walk(child, child_inside, scan, parse_pt);
            }
        }
        if let Some(idx) = ext_at {
            scan.ext_ranges[idx].1 = scan.pos;
        }
    }
    let mut scan = Scan { ext_ranges: Vec::new(), lasers: Vec::new(), pos: 0, points: std::collections::HashMap::new() };
    // The old scan started at the root's descendants, so a root that is itself an extension or a
    // laser was not considered.
    for node in &root.children {
        if let craft_xml::Node::El(child) = node {
            walk(child, false, &mut scan, &mut parse_pt);
        }
    }
    let mut best = None;
    for (start, end) in &scan.ext_ranges {
        let lo = scan.lasers.partition_point(|(p, _)| *p <= *start);
        let hi = scan.lasers.partition_point(|(p, _)| *p < *end);
        for (i, (_, trace)) in scan.lasers.iter().enumerate().take(hi).skip(lo) {
            if trace.is_some() {
                best = Some(i);
            }
        }
    }
    best.and_then(|i| scan.lasers[i].1.clone())
}

/// Read the presentation-level DeckCraft extension: the show's laser colour.
fn apply_show_ext(pres_el: &craft_xml::El, pres: &mut Presentation) {
    let Some(ext) = pres_el.child(craft_xml::Local("extLst")) else { return };
    for node in ext.children(craft_xml::Local("ext")) {
        if node.attr_local("uri") != Some(SHOW_EXT_URI) {
            continue;
        }
        for child in node.descendants() {
            if child.local() == "laser" {
                let ch = |key: &str| child.attr_local(key).and_then(craft_xml::value::to_u32_lossy).map(|v| v.min(255) as u8);
                if let (Some(r), Some(g), Some(b)) = (ch("r"), ch("g"), ch("b")) {
                    pres.show.laser_color = deckcraft_color::Rgba { r, g, b, a: ch("a").unwrap_or(255) };
                }
            }
        }
    }
}

/// Restore the original media item names saved in the presentation extension. Run after every
/// pass that can register media (the shared reader, SVG-only fills, OLE previews): a name
/// restored before those passes would not apply to media they add, while restoring twice could
/// match a renamed item against another part's generated name.
fn restore_media_names(pres_el: &craft_xml::El, pres: &mut Presentation) {
    let Some(ext) = pres_el.child(craft_xml::Local("extLst")) else { return };
    // Resolve every saved pair against the imported names before renaming anything: a rename
    // that lands on another part's imported name must not capture the next pair's item.
    let mut renames: Vec<(usize, String)> = Vec::new();
    for node in ext.children(craft_xml::Local("ext")) {
        if node.attr_local("uri") != Some(SHOW_EXT_URI) {
            continue;
        }
        for child in node.descendants() {
            if child.local() == "media"
                && let (Some(part), Some(name)) = (child.attr_local("p"), child.attr_local("n"))
                && let Some(i) = pres.media.iter().position(|m| m.name == part)
            {
                renames.push((i, name.to_string()));
            }
        }
    }
    for (i, name) in renames {
        pres.media[i].name = name;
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
    apply_show_ext(&pres_el, pres);
    let Some(list) = pres_el.child(craft_xml::Local("sldIdLst")) else {
        restore_media_names(&pres_el, pres);
        return;
    };
    // Mirror the shared importer's retained slide list: it drops unreadable parts and repeated
    // normalized paths, so the raw `sldIdLst` position is not the imported slide index.
    let mut seen = std::collections::HashSet::new();
    let mut kept = 0usize;
    for s in list.children(craft_xml::Local("sldId")).take(MAX_SLIDE_ENTRIES) {
        let Some(target) = s.attr_local("r:id").and_then(|rid| pres_rels.target(rid)).map(str::to_string) else { continue };
        if !seen.insert(craft_opc::normalize(&target)) {
            continue;
        }
        let Ok(Some(sb)) = pkg.read_limited(&target, craft_pptx::MAX_XML_PART as u64) else { continue };
        let Ok(se) = craft_drawingml::xmlx::parse(&sb) else { continue };
        let i = kept;
        if i >= pres.slides.len() {
            break;
        }
        kept += 1;
        if need_ole && pres.slides.get(i).is_some_and(|sl| has_unpreviewed_ole_shapes(&sl.shapes)) {
            apply_ole_vml_previews(&mut pkg, &target, &se, pres, i);
        }
        // A vector placeholder's blip names no image of its own (the shared reader drops its
        // fill): read the fill from the `asvg:svgBlip` extension. Clone the slide handle (an
        // `Arc`, not the shapes) so the fill pass can compare the imported shapes with the raw
        // tree while it registers their media on the presentation.
        let fills = if sb.windows(7).any(|w| w == b"svgBlip") {
            let slide = pres.slides.get(i).cloned();
            slide.as_ref().map(|slide| svg_blip_fills(&mut pkg, &target, &se, &slide.shapes, pres)).unwrap_or_default()
        } else {
            Vec::new()
        };
        let Some(slide_arc) = pres.slides.get_mut(i) else { break };
        if need_cameo {
            apply_cameo(&sb, &mut std::sync::Arc::make_mut(slide_arc).shapes);
        }
        if !fills.is_empty() {
            apply_picture_fills(&mut std::sync::Arc::make_mut(slide_arc).shapes, fills);
        }
        if let Some(ids) = read_slide_narration(&sb) {
            apply_narration(&mut std::sync::Arc::make_mut(slide_arc).shapes, &ids);
        }
        if let Some(trace) = read_slide_laser(&sb) {
            std::sync::Arc::make_mut(slide_arc).laser = Some(trace);
        }
        if let Some(times) = read_slide_ink_times(&sb) {
            apply_ink_times(&mut std::sync::Arc::make_mut(slide_arc).shapes, &times);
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
    restore_media_names(&pres_el, pres);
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
}

fn assign_spids<'a>(shapes: &'a [Shape], mut visit: impl FnMut(u32, &'a Shape)) {
    // Must mirror `craft_pptx::write::IdMap`, which keeps model ids in `2..i32::MAX`: the patches
    // below find a shape by the `p:cNvPr` id the writer emitted for it. The reader's own remap of
    // raw ids at or above `1<<30` is handled where fills and markers are matched to shapes.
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
    let delay = if clip.autoplay { clip.start_delay_ms.unwrap_or(0).to_string() } else { "indefinite".to_string() };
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

fn patch_exported_slides(p: &Presentation, bytes: Vec<u8>) -> Result<Vec<u8>, PptxError> {
    let slide_media: Vec<Vec<(u32, &deckcraft_model::MediaClip)>> = p.slides.iter().map(|s| collect_export_media(&s.shapes)).collect();
    let slide_narrations: Vec<Vec<(u32, u32, u32)>> = p
        .slides
        .iter()
        .map(|s| {
            let mut ids = Vec::new();
            collect_narration_ids(&s.shapes, &mut ids);
            ids
        })
        .collect();
    let slide_grp_pics: Vec<std::collections::HashSet<u32>> = p.slides.iter().map(|s| collect_grp_fill_pic_spids(&s.shapes)).collect();
    let slide_adjs: Vec<Vec<(u32, &[f64])>> = p.slides.iter().map(|s| collect_large_geom_adjs(&s.shapes)).collect();
    let slide_cameos: Vec<Vec<CameoOut>> = p
        .slides
        .iter()
        .map(|s| {
            let mut out = Vec::new();
            collect_cameos(p, &s.shapes, &mut out);
            out
        })
        .collect();
    let slide_inks: Vec<Vec<Option<u32>>> = p
        .slides
        .iter()
        .map(|s| {
            let mut times = Vec::new();
            collect_ink_times(&s.shapes, &mut times);
            times
        })
        .collect();
    // A retained show extension is patch work even when the settings are the defaults: the fast
    // path must not keep the extension the import left behind.
    let show_ext = p.show.laser_color != deckcraft_color::Rgba::rgb(255, 0, 0)
        || !p.media.is_empty()
        || p.raw_ext.as_deref().is_some_and(|x| x.contains(SHOW_EXT_URI));
    if slide_media.iter().all(Vec::is_empty)
        && slide_grp_pics.iter().all(std::collections::HashSet::is_empty)
        && slide_adjs.iter().all(Vec::is_empty)
        && slide_cameos.iter().all(Vec::is_empty)
        && slide_inks.iter().all(Vec::is_empty)
        && slide_narrations.iter().all(Vec::is_empty)
        && p.slides.iter().all(|s| s.laser.is_none())
        && !show_ext
    {
        return Ok(bytes);
    }
    let pkg = craft_opc::Package::open(&bytes, &craft_pptx::LIMITS).map_err(|e| PptxError::Write(e.to_string()))?;
    let root_rels = pkg.rels("");
    let pres_path = root_rels.first("officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "ppt/presentation.xml".into());
    let pres_rels = pkg.rels(&pres_path);
    let mut patches: std::collections::HashMap<String, Vec<u8>> = std::collections::HashMap::new();
    if let Some(pres_bytes) = pkg.get(&pres_path) {
        let mut xml = String::from_utf8_lossy(pres_bytes).into_owned();
        insert_pres_ext(&mut xml, SHOW_EXT_URI, &show_ext_xml(p, &pkg));
        patches.insert(pres_path.clone(), xml.into_bytes());
    }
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
                && slide_inks.get(i).is_none_or(|times| times.iter().all(Option::is_none))
                && slide_narrations.get(i).is_none_or(Vec::is_empty)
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
                let times = slide_inks.get(i).map(Vec::as_slice).unwrap_or(&[]);
                if times.iter().any(Option::is_some) {
                    patched = patch_slide_ink_times(&patched, times);
                }
                if let Some(ids) = slide_narrations.get(i).filter(|ids| !ids.is_empty()) {
                    patched = patch_slide_narration(&patched, ids);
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

/// The XML writer and the ink reader behind the package's own parts.
#[cfg(test)]
mod package_parts_tests {
    use deckcraft_model::Presentation;

    #[test]
    fn an_attribute_value_keeps_its_tabs_and_newlines() {
        // Attribute-value normalization turns a literal tab or newline into a space, so the
        // writer uses a character reference the parser resolves back.
        assert_eq!(super::xml_attr("a\tb"), "a&#9;b");
        assert_eq!(super::xml_attr("a\nb"), "a&#10;b");
        assert_eq!(super::xml_attr("a\rb"), "a&#13;b");
        assert_eq!(super::xml_attr("a & <b>"), "a &amp; &lt;b&gt;");
    }

    #[test]
    fn a_name_with_a_forbidden_character_is_not_written() {
        // XML 1.0 forbids the C0 controls other than tab, newline and carriage return: such a
        // name would not parse, and PowerPoint would ask to repair the file.
        assert!(super::xml_forbids("clip\u{1}.png"), "a control character is forbidden");
        assert!(!super::xml_forbids("clip\tname.png"), "a tab is allowed");
        assert!(!super::xml_forbids("clip name.png"), "a plain name is allowed");
    }

    #[test]
    fn nested_ink_extensions_collect_each_sample_once() {
        // The same `<dc:s>` reached through an enclosing extension must not be counted twice.
        let slide = r#"<p:sld xmlns:p="p" xmlns:dc="dc" xmlns:a="a"><p:cSld><p:spTree><p:extLst><p:ext uri="{X}"><a:extLst><a:ext uri="{X}"><dc:s t="10"/></a:ext></a:extLst></p:ext></p:extLst></p:spTree></p:cSld></p:sld>"#;
        let bytes = slide.replace("{X}", super::INK_EXT_URI).into_bytes();
        let times = super::read_slide_ink_times(&bytes);
        assert_eq!(times.as_ref().map(|t| t.len()), Some(1), "the sample is collected once, got {times:?}");
    }

    #[test]
    fn the_svg_extension_joins_an_existing_blip_extension_list() {
        let mut xml = r#"<p:spTree xmlns:p="p" xmlns:a="a" xmlns:r="r"><p:pic><p:nvPicPr><p:cNvPr id="7" name="x"/><p:cNvPicPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId5"><a:extLst><a:ext uri="{artistic}"/></a:extLst></a:blip></p:blipFill></p:pic></p:spTree>"#.to_string();
        super::patch_svg_blip(&mut xml, 7);
        assert_eq!(xml.matches("<a:extLst>").count(), 1, "no second extension list: {xml}");
        assert!(xml.contains("{artistic}"), "the artistic-effect extension survives: {xml}");
        assert!(xml.contains(super::SVG_BLIP_URI), "the SVG extension is present: {xml}");
        let blip_tag = &xml[xml.find("<a:blip").unwrap()..];
        let blip_tag = &blip_tag[..blip_tag.find('>').unwrap()];
        assert!(!blip_tag.contains("r:embed"), "the blip itself names no image: {blip_tag}");
        let svg_blip = &xml[xml.find("<asvg:svgBlip").unwrap()..];
        let svg_blip = &svg_blip[..svg_blip.find("/>").unwrap()];
        assert!(svg_blip.contains("r:embed=\"rId5\""), "the relationship moved into the SVG blip: {svg_blip}");
    }

    #[test]
    fn a_retained_show_extension_is_written_even_with_the_default_settings() {
        // The fast path must not keep the extension the import left behind: the package is
        // patched, so the presentation part carries the show extension again.
        let retained = format!(
            "<p:extLst><p:ext uri=\"{}\"><dc:show xmlns:dc=\"{}\"><dc:laser r=\"0\" g=\"255\" b=\"0\" a=\"255\"/></dc:show></p:ext></p:extLst>",
            super::SHOW_EXT_URI,
            super::NS_DC_SHOW
        );
        let p = Presentation { raw_ext: Some(retained), ..Presentation::default() };
        assert_eq!(p.show.laser_color, deckcraft_color::Rgba::rgb(255, 0, 0), "the model keeps the current red laser");
        let bytes = super::export(&p).expect("export");
        let reopened = super::import(&bytes).expect("reopen");
        assert_eq!(reopened.show.laser_color, deckcraft_color::Rgba::rgb(255, 0, 0), "the current setting replaces the retained green laser");
    }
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

#[cfg(test)]
mod ink_time_tests {
    use super::*;
    use deckcraft_model::{InkStroke, LaserSample, LaserTrace, Shape, ShapeId, ShapeKind};

    fn slide_xml() -> Vec<u8> {
        b"<p:sld><p:cSld name=\"Test\"><p:spTree/></p:cSld></p:sld>".to_vec()
    }

    fn strokes(n: usize) -> Vec<InkStroke> {
        (0..n).map(|i| InkStroke { points: vec![(i as f64, 0.0, 0.5), (i as f64, 10.0, 0.5)], width: 2.0, ..Default::default() }).collect()
    }

    #[test]
    fn recorded_stroke_times_survive_the_extension() {
        let times = vec![Some(1500), None, Some(3000)];
        let xml = patch_slide_ink_times(&slide_xml(), &times);
        let text = String::from_utf8(xml.clone()).unwrap();
        assert!(text.contains(INK_EXT_URI), "{text}");
        assert_eq!(text.matches("<p:extLst>").count(), 1);
        assert_eq!(read_slide_ink_times(&xml).as_deref(), Some(times.as_slice()));
        let mut shapes = vec![Shape { kind: ShapeKind::Ink { strokes: strokes(3) }, ..Default::default() }];
        apply_ink_times(&mut shapes, &read_slide_ink_times(&xml).unwrap());
        let ShapeKind::Ink { strokes } = &shapes[0].kind else { panic!("ink shape") };
        assert_eq!(strokes.iter().map(|s| s.at_ms).collect::<Vec<_>>(), times);
    }

    #[test]
    fn an_existing_recording_extension_is_replaced_by_the_new_take() {
        let mut xml = format!("<p:sld><p:cSld><p:extLst><p:ext uri=\"{LASER_EXT_URI}\"><dc:laser>old</dc:laser></p:ext></p:extLst></p:cSld></p:sld>");
        let new = format!("<p:ext uri=\"{LASER_EXT_URI}\"><dc:laser>new</dc:laser></p:ext>");
        insert_slide_ext(&mut xml, LASER_EXT_URI, &new);
        assert_eq!(xml.matches("<p:ext ").count(), 1, "{xml}");
        assert!(xml.contains(">new<") && !xml.contains(">old<"), "{xml}");
    }

    #[test]
    fn a_narration_marker_survives_the_slide_extension() {
        let xml = patch_slide_narration(&slide_xml(), &[(7, 9, 0), (8, 11, 2)]);
        assert_eq!(read_slide_narration(&xml), Some(vec![7, 8]));
        let text = String::from_utf8(xml).unwrap();
        assert_eq!(text.matches("<p:extLst>").count(), 1, "{text}");
        assert!(text.contains(NARRATION_EXT_URI), "{text}");
    }

    #[test]
    fn cameo_metadata_follows_the_alternate_content_branch_the_reader_keeps() {
        let feed = "<a:extLst><a:ext uri=\"{51228E76-BA90-4043-B771-695A4F85340A}\">\
                    <alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"/>\
                    </a:ext></a:extLst>";
        let pic = |feed: &str| format!("<p:pic><p:nvPicPr><p:cNvPr id=\"7\"/><p:cNvPicPr>{feed}</p:cNvPicPr><p:nvPr/></p:nvPicPr></p:pic>");
        let xml = format!(
            "<p:sld xmlns:p=\"p\" xmlns:a=\"a\" xmlns:mc=\"mc\"><p:cSld><p:spTree>\
             <mc:AlternateContent><mc:Choice Requires=\"future\">{}</mc:Choice>\
             <mc:Fallback>{}</mc:Fallback></mc:AlternateContent>\
             </p:spTree></p:cSld></p:sld>",
            pic(feed),
            pic("")
        );
        let mut shapes = vec![Shape { id: ShapeId(7), ..Default::default() }];
        apply_cameo(xml.as_bytes(), &mut shapes);
        assert!(shapes[0].cameo.is_none(), "the inactive Choice branch must not mark the fallback picture");
    }

    #[test]
    fn nested_laser_extensions_parse_each_point_once_and_keep_the_old_winner() {
        let xml = format!(
            r#"<p:sld xmlns:p="p" xmlns:dc="d"><p:extLst>
            <p:ext uri="{LASER_EXT_URI}">
              <dc:laser r="10" g="0" b="0"><dc:pt x="1" y="1" t="10"/><dc:laser r="11" g="0" b="0"><dc:pt x="4" y="4" t="40"/></dc:laser></dc:laser>
              <p:ext uri="{LASER_EXT_URI}">
                <dc:laser r="20" g="0" b="0"><dc:pt x="2" y="2" t="20"/></dc:laser>
              </p:ext>
              <dc:laser r="30" g="0" b="0"><dc:pt x="3" y="3" t="30"/></dc:laser>
            </p:ext>
            </p:extLst></p:sld>"#
        );
        let el = craft_drawingml::xmlx::parse(xml.as_bytes()).expect("parse");
        let mut parsed = 0usize;
        let trace = read_slide_laser_from(&el, |pt| {
            parsed += 1;
            let x = attr_local(&pt.attrs, "x")?.parse::<f64>().ok()?;
            let y = attr_local(&pt.attrs, "y")?.parse::<f64>().ok()?;
            let t_ms = attr_local(&pt.attrs, "t").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0).min(3_600_000.0) as u32;
            Some(deckcraft_model::LaserSample { x, y, t_ms })
        })
        .expect("a trace");
        // Four unique points, although the enclosing extension's scan and the nested extension's
        // scan, and the outer laser's scan, revisit the same subtrees.
        assert_eq!(parsed, 4, "each point is parsed once");
        assert_eq!(trace.color.r, 20, "the nested extension's laser still wins, as with the nested loops");
        assert_eq!(trace.points, vec![deckcraft_model::LaserSample { x: 2.0, y: 2.0, t_ms: 20 }]);
    }

    #[test]
    fn a_mismatched_extension_is_not_applied_to_other_ink() {
        let mut shapes = vec![Shape { kind: ShapeKind::Ink { strokes: strokes(2) }, ..Default::default() }];
        apply_ink_times(&mut shapes, &[Some(10), None, Some(20)]);
        let ShapeKind::Ink { strokes } = &shapes[0].kind else { panic!("ink shape") };
        assert!(strokes.iter().all(|s| s.at_ms.is_none()), "times from a different deck must not land here");
    }

    #[test]
    fn laser_and_ink_share_one_extension_list_and_ordinary_ink_writes_none() {
        let trace = LaserTrace { color: deckcraft_model::Rgba::rgb(1, 2, 3), points: vec![LaserSample { x: 1.0, y: 2.0, t_ms: 250 }] };
        let xml = patch_slide_ink_times(&patch_slide_laser(&slide_xml(), &trace), &[Some(1500)]);
        let text = String::from_utf8(xml.clone()).unwrap();
        assert_eq!(text.matches("<p:extLst>").count(), 1, "{text}");
        assert!(read_slide_laser(&xml).is_some());
        assert_eq!(read_slide_ink_times(&xml), Some(vec![Some(1500)]));
        assert_eq!(patch_slide_ink_times(&slide_xml(), &[None, None]), slide_xml(), "ordinary ink needs no extension");
    }
}
