//! Cameo marker: `alf:liveFeedProps` in a picture's non-visual properties.
//!
//! PowerPoint identifies a camera object by an extension in `p:cNvPicPr`: the shape is an ordinary
//! `p:pic` whose `a:blip` carries the placeholder as an [`asvg:svgBlip`](SVG_BLIP_URI). Both
//! extension URIs are taken from a PowerPoint-authored file; the `livefeed` schema itself
//! (MS-ODRAWXML) describes the feed's background properties, which we keep verbatim.
//!
//! `craft-pptx` models neither extension list, so the marker is read and written by patching the
//! slide XML around it: [`add_feed_ext`] inserts the extension into the exported `p:cNvPicPr`,
//! [`to_svg_blip`] moves the SVG placeholder into the blip's extension list, and
//! [`live_feed_props`] finds the element again on import.

use craft_xml::{El, Local};

/// Extension URI of `alf:liveFeedProps` in `p:cNvPicPr`, as PowerPoint writes it.
pub(crate) const LIVE_FEED_URI: &str = "{51228E76-BA90-4043-B771-695A4F85340A}";
/// Extension URI of `asvg:svgBlip` in `a:blip` (Office 2016 SVG picture).
pub(crate) const SVG_BLIP_URI: &str = "{96DAC541-7B7A-43D3-8B79-37D633B846F1}";
pub(crate) const NS_ALF: &str = "http://schemas.microsoft.com/office/drawing/2021/livefeed";
pub(crate) const NS_ASVG: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";

fn is_feed_uri(uri: &str) -> bool {
    // PowerPoint writes the GUID; some generators name the schema namespace instead.
    let uri = uri.trim();
    uri.eq_ignore_ascii_case(LIVE_FEED_URI) || uri.eq_ignore_ascii_case(NS_ALF)
}

/// The `alf:liveFeedProps` element inside `p:cNvPicPr/a:extLst`, if the picture is a Cameo.
pub(crate) fn live_feed_props(cnv_pic_pr: Option<&El>) -> Option<&El> {
    let exts = cnv_pic_pr?.child(Local("extLst"))?;
    for e in exts.elements() {
        if e.is(Local("ext"))
            && e.attr_local("uri").is_some_and(is_feed_uri)
            && let Some(props) = e.find(Local("liveFeedProps"))
        {
            return Some(props);
        }
    }
    None
}

/// The `a:extLst` that makes PowerPoint read the picture as a Cameo. `raw` is the feed element
/// read from the file, kept so its background settings survive; without one we write the empty
/// feed PowerPoint writes for a plain camera.
pub(crate) fn feed_ext(raw: Option<&str>) -> String {
    let feed = raw.and_then(clean_feed).unwrap_or_else(|| format!(r#"<alf:liveFeedProps xmlns:alf="{NS_ALF}"/>"#));
    format!(r#"<a:extLst><a:ext uri="{LIVE_FEED_URI}">{feed}</a:ext></a:extLst>"#)
}

/// Re-serialize the kept feed through the parser, so only a single `liveFeedProps` element (with
/// its namespaces) reaches the output and a damaged or hostile string writes nothing extra.
fn clean_feed(raw: &str) -> Option<String> {
    let doc = crate::xml::parse(raw.as_bytes()).ok()?;
    if doc.root.local() != "liveFeedProps" {
        return None;
    }
    Some(doc.root.to_xml())
}

/// The kept feed element with its own prefix bound: a declaration inherited from an ancestor
/// (`xmlns:alf` on `p:sld`) is not part of the element's serialization, and exporting it without
/// one would leave an undeclared prefix that PowerPoint repairs.
pub(crate) fn kept_feed(el: &El) -> String {
    let mut xml = el.to_xml();
    let prefix = el.prefix();
    let decl = if prefix.is_empty() { "xmlns".to_string() } else { format!("xmlns:{prefix}") };
    if !xml.contains(&format!("{decl}="))
        && let Some(name_end) = xml.find(|c: char| c.is_whitespace() || c == '>' || c == '/')
    {
        xml.insert_str(name_end, &format!(r#" {decl}="{NS_ALF}""#));
    }
    xml
}

/// Insert [`feed_ext`] into the `p:cNvPicPr` of the picture starting at `start`, searching no
/// further than `end`.
pub(crate) fn add_feed_ext(xml: &mut String, start: usize, end: usize, raw: Option<&str>) -> bool {
    let window = &xml[start..end];
    let Some(cnv) = window.find("<p:cNvPicPr").map(|i| start + i) else { return false };
    let Some(tag_end) = xml[cnv..end].find('>').map(|i| cnv + i) else { return false };
    let ext = feed_ext(raw);
    if xml[cnv..=tag_end].ends_with("/>") {
        let open = xml[cnv..tag_end].trim_end_matches('/').trim_end().to_string();
        xml.replace_range(cnv..=tag_end, &format!("{open}>{ext}</p:cNvPicPr>"));
        return true;
    }
    match xml[tag_end..end].find("</p:cNvPicPr>").map(|i| tag_end + i) {
        Some(close) => {
            xml.insert_str(close, &ext);
            true
        }
        None => false,
    }
}

/// Rewrite the picture's `a:blip` into the Cameo SVG form: the placeholder rides in
/// `a:extLst/asvg:svgBlip` with no `r:embed` on the blip itself, as PowerPoint writes it. Returns
/// `false` when the blip is not that form — linked media keeps the raster blip's `r:link`, and a
/// raster placeholder (a recorded still, or an image the user swapped in) keeps the ordinary blip.
pub(crate) fn to_svg_blip(xml: &mut String, start: usize, end: usize) -> bool {
    let Some(blip) = xml[start..end].find("<a:blip").map(|i| start + i) else { return false };
    let Some(tag_end) = xml[blip..end].find('>').map(|i| blip + i) else { return false };
    let head = &xml[blip..=tag_end];
    if head.contains("r:link") {
        return false;
    }
    let Some(rid_start) = head.find("r:embed=\"") else { return false };
    let rid_at = blip + rid_start + "r:embed=\"".len();
    let Some(rid_len) = xml[rid_at..=tag_end].find('"') else { return false };
    let rid = xml[rid_at..rid_at + rid_len].to_string();
    let svg_ext = format!(r#"<a:extLst><a:ext uri="{SVG_BLIP_URI}"><asvg:svgBlip xmlns:asvg="{NS_ASVG}" r:embed="{rid}"/></a:ext></a:extLst>"#);
    // Drop the blip's own `r:embed` (with the space before it), not the svgBlip's.
    xml.replace_range(blip + rid_start - 1..rid_at + rid_len + 1, "");
    let Some(tag_end) = xml[blip..].find('>').map(|i| blip + i) else { return false };
    if xml[blip..=tag_end].ends_with("/>") {
        xml.replace_range(tag_end - 1..=tag_end, &format!(">{svg_ext}</a:blip>"));
    } else {
        match xml[tag_end..].find("</a:blip>").map(|i| tag_end + i) {
            Some(close) => xml.insert_str(close, &svg_ext),
            None => return false,
        }
    }
    true
}

/// Whether a start tag carries `name` (whitespace around `=` allowed), so a second attribute is
/// never inserted beside one that is already there.
pub(crate) fn has_attr(tag: &str, name: &str) -> bool {
    let mut rest = tag;
    while let Some(pos) = rest.find(name) {
        let before_ok = rest[..pos].chars().next_back().is_none_or(|c| c.is_whitespace() || c == '<');
        if before_ok && rest[pos + name.len()..].trim_start().starts_with('=') {
            return true;
        }
        rest = &rest[pos + name.len()..];
    }
    false
}

/// The `r:embed` of the `asvg:svgBlip` inside one blip's content, when the blip is the SVG-only
/// form PowerPoint writes for a Cameo.
pub(crate) fn svg_blip_embed(inner: &str) -> Option<&str> {
    let svg = inner.find("svgBlip")?;
    let embed = inner[svg..].find("r:embed=\"")? + svg + "r:embed=\"".len();
    let len = inner[embed..].find('"')?;
    Some(&inner[embed..embed + len])
}
