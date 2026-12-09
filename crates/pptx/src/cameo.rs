//! Cameo (Camera Format) support on the `craft-pptx` wrapper's seams.
//!
//! PowerPoint identifies a camera object by an extension in `p:cNvPicPr`: the shape is an ordinary
//! `p:pic` whose `a:blip` carries the placeholder as an [`asvg:svgBlip`](SVG_BLIP_URI). Both
//! extension URIs are taken from a PowerPoint-authored file; the `livefeed` schema itself
//! (MS-ODRAWXML) describes the feed's background properties, which we keep verbatim.
//!
//! The shared `craft-pptx` crate models no Cameo yet, so the marker and the recorded clip survive
//! a save through the package patch [`crate::patch_exported_slides`] runs, and are read back by
//! the slide-XML pass [`crate::post_import_timing`] runs. This module holds the XML both sides
//! need, plus the raster placeholder a poster-less recorded Cameo gets.

use std::collections::HashMap;

use craft_xml::{Node, Writer};

/// Extension URI of `alf:liveFeedProps` in `p:cNvPicPr`, as PowerPoint writes it.
pub const LIVE_FEED_URI: &str = "{51228E76-BA90-4043-B771-695A4F85340A}";
/// Extension URI of `asvg:svgBlip` in `a:blip` (Office 2016 SVG picture).
pub const SVG_BLIP_URI: &str = "{96DAC541-7B7A-43D3-8B79-37D633B846F1}";
/// Extension URI of the `p14:media` element naming a recording's embedded part.
pub const P14_MEDIA_URI: &str = "{DAA4B4D4-6D71-4841-9C94-3DE7FCFB9230}";
pub const NS_ALF: &str = "http://schemas.microsoft.com/office/drawing/2021/livefeed";
pub const NS_ASVG: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";
pub const NS_P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";
/// Relationship type of a video part (`a:videoFile r:link`).
pub const RT_VIDEO: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/video";
/// Relationship type of an embedded media part (`p14:media r:embed`).
pub const RT_MEDIA: &str = "http://schemas.microsoft.com/office/2007/relationships/media";

/// Does this `a:ext` name the Cameo marker? PowerPoint writes the GUID; some generators name the
/// schema namespace instead.
fn is_feed_uri(uri: &str) -> bool {
    let uri = uri.trim();
    uri.eq_ignore_ascii_case(LIVE_FEED_URI) || uri.eq_ignore_ascii_case(NS_ALF)
}

/// The `alf:liveFeedProps` element inside a Cameo picture's `a:ext`, with every namespace
/// declaration in scope from the picture down to the feed. `keep_with` needs those declarations:
/// the feed is detached from its ancestors before it is written back.
pub fn live_feed_props(pic: Option<&craft_xml::El>) -> Option<(craft_xml::El, Vec<(String, String)>)> {
    fn restore(ns: &mut Vec<(String, String)>, undo: &mut Vec<(usize, Option<String>)>) {
        for (i, previous) in undo.drain(..).rev() {
            match previous {
                // A nearer declaration replaced an ancestor's binding.
                Some(value) => ns[i].1 = value,
                // The declaration was new in this scope.
                None => ns.truncate(i),
            }
        }
    }
    fn walk(el: &craft_xml::El, ns: &mut Vec<(String, String)>, in_feed: bool) -> Option<(craft_xml::El, Vec<(String, String)>)> {
        let mut undo = Vec::new();
        for (k, v) in &el.attrs {
            if k == "xmlns" || k.starts_with("xmlns:") {
                match ns.iter().position(|(name, _)| name == k) {
                    Some(i) => {
                        undo.push((i, Some(ns[i].1.clone())));
                        ns[i].1 = v.clone();
                    }
                    None => {
                        undo.push((ns.len(), None));
                        ns.push((k.clone(), v.clone()));
                    }
                }
            }
        }
        let in_feed = in_feed || (el.is(craft_xml::Local("ext")) && el.attr("uri").is_some_and(is_feed_uri));
        if in_feed && el.is(craft_xml::Local("liveFeedProps")) {
            let found = Some((el.clone(), ns.clone()));
            restore(ns, &mut undo);
            return found;
        }
        for c in el.elements() {
            if let Some(found) = walk(c, ns, in_feed) {
                restore(ns, &mut undo);
                return Some(found);
            }
        }
        restore(ns, &mut undo);
        None
    }
    walk(pic?, &mut Vec::new(), false)
}

/// The feed's extension list for a slide's XML: `raw` is the kept feed element, re-serialized
/// through the parser so only a single well-formed `liveFeedProps` (with its namespaces) reaches
/// the output; without one we write the empty feed PowerPoint writes for a plain camera.
pub fn feed_ext(raw: Option<&str>) -> String {
    let mut w = Writer::new();
    w.open("a:extLst", &[]);
    w.open("a:ext", &[("uri", LIVE_FEED_URI)]);
    let feed = raw.and_then(clean_feed);
    match feed {
        Some(xml) => w.raw(&xml),
        None => w.empty("alf:liveFeedProps", &[("xmlns:alf", NS_ALF)]),
    }
    w.close();
    w.close();
    w.finish()
}

/// Relationship namespaces, in both Transitional and Strict spellings.
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL_NS_STRICT: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";

/// Attribute local names that carry a relationship id (`r:id`, `r:embed`, `r:link`…).
fn is_rel_local(local: &str) -> bool {
    matches!(local, "id" | "embed" | "link" | "dm" | "lo" | "qs" | "cs" | "pict" | "href")
}

/// Resolve the prefix of a relationship attribute against the declarations in scope. An
/// unrelated `foo:id` is not a relationship even though its local name matches.
fn is_rel_attr(key: &str, value: &str, ns: &HashMap<String, String>) -> bool {
    if value.is_empty() {
        return false;
    }
    let Some((prefix, local)) = key.split_once(':') else { return false };
    if !is_rel_local(local) {
        return false;
    }
    ns.get(prefix).is_some_and(|uri| uri == REL_NS || uri == REL_NS_STRICT)
}

/// Remove relationship ids from a kept feed. The exporter creates no such relationships, so
/// keeping the id would write a dangling reference; every other setting in the feed survives.
fn strip_rel_refs(el: &mut craft_xml::El, inherited: &HashMap<String, String>) {
    let mut ns = inherited.clone();
    for (k, v) in &el.attrs {
        if let Some(prefix) = k.strip_prefix("xmlns:") {
            ns.insert(prefix.to_string(), v.clone());
        }
    }
    el.attrs.retain(|(k, v)| !is_rel_attr(k, v, &ns));
    for child in &mut el.children {
        if let Node::El(e) = child {
            strip_rel_refs(e, &ns);
        }
    }
}

/// Re-serialize the kept feed, so a damaged or hostile string writes nothing extra. Relationship
/// ids are stripped rather than dropping the whole feed: the live camera background settings
/// still round-trip, while no dangling `r:` reference reaches PowerPoint.
fn clean_feed(raw: &str) -> Option<String> {
    let mut doc = craft_drawingml::xmlx::parse(raw.as_bytes()).ok()?;
    if doc.local() != "liveFeedProps" {
        return None;
    }
    strip_rel_refs(&mut doc, &HashMap::new());
    Some(doc.to_xml())
}

/// The `p:blipFill` blip of a Cameo whose placeholder is an SVG part: PowerPoint keeps it as
/// `asvg:svgBlip` inside the blip's extension list, with no `r:embed` on the blip itself.
pub fn svg_blip(rid: &str) -> String {
    let mut w = Writer::new();
    w.open("a:blip", &[]);
    w.open("a:extLst", &[]);
    w.open("a:ext", &[("uri", SVG_BLIP_URI)]);
    w.empty("asvg:svgBlip", &[("xmlns:asvg", NS_ASVG), ("r:embed", rid)]);
    w.close();
    w.close();
    w.close();
    w.finish()
}

/// The `p:nvPr` children a recorded Cameo carries: the video link and (last) the embedded media
/// part, in the order PowerPoint writes them.
pub fn recorded_nv_pr(rlink: &str, rembed: &str) -> String {
    let mut w = Writer::new();
    w.empty("a:videoFile", &[("r:link", rlink)]);
    w.open("p:extLst", &[]);
    w.open("p:ext", &[("uri", P14_MEDIA_URI)]);
    w.empty("p14:media", &[("xmlns:p14", NS_P14), ("r:embed", rembed)]);
    w.close();
    w.close();
    w.finish()
}

/// The `a:hlinkClick` a click-waiting recorded Cameo plays on (PowerPoint's PlayMedia action).
pub fn play_media_link() -> String {
    let mut w = Writer::new();
    w.empty("a:hlinkClick", &[("r:id", ""), ("action", "ppaction://media")]);
    w.finish()
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + u32::from(x)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

/// A zlib stream holding `raw` as stored (uncompressed) deflate blocks.
fn store_zlib(raw: &[u8]) -> Vec<u8> {
    let mut z = vec![0x78, 0x01];
    let mut rest = raw;
    loop {
        let n = rest.len().min(65_535);
        let last = n == rest.len();
        z.push(u8::from(last));
        z.extend_from_slice(&(n as u16).to_le_bytes());
        z.extend_from_slice(&(!(n as u16)).to_le_bytes());
        z.extend_from_slice(&rest[..n]);
        rest = &rest[n..];
        if last {
            break;
        }
    }
    z.extend_from_slice(&adler32(raw).to_be_bytes());
    z
}

/// An RGBA PNG (`w × h × 4` bytes, row-major), uncompressed.
fn rgba_png(w: u32, h: u32, pixels: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w as usize * 4 + 1) * h as usize);
    for row in pixels.chunks(w as usize * 4) {
        raw.push(0); // filter: none
        raw.extend_from_slice(row);
    }
    let mut ihdr = vec![];
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &store_zlib(&raw));
    chunk(&mut out, b"IEND", &[]);
    out
}

/// A 64×64 camera placeholder for a recorded Cameo whose poster part cannot be read: a dark
/// rounded square with a light lens. Opaque PNG, so every renderer draws it (SVG does not).
pub fn cameo_poster() -> Vec<u8> {
    const SIDE: i32 = 64;
    let c = SIDE / 2;
    let mut px = vec![0u8; (SIDE * SIDE * 4) as usize];
    for y in 0..SIDE {
        for x in 0..SIDE {
            let d2 = (x - c).pow(2) + (y - c).pow(2);
            let colour = if (12..=22).contains(&d2) {
                [0xE8, 0xEE, 0xF7, 0xFF]
            } else if d2 < 12 {
                [0x8F, 0xD3, 0xFF, 0xFF]
            } else {
                [0x33, 0x40, 0x4F, 0xFF]
            };
            let i = ((y * SIDE + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&colour);
        }
    }
    rgba_png(SIDE as u32, SIDE as u32, &px)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_cameo_poster_is_an_opaque_png() {
        let png = super::cameo_poster();
        assert!(png.starts_with(b"\x89PNG"));
        let img = image::load_from_memory(&png).expect("decodes").to_rgba8();
        assert_eq!(img.dimensions(), (64, 64));
        assert!(img.pixels().any(|p| p.0[3] == 255), "it is opaque");
        assert!(img.pixels().any(|p| p.0[0] != img.get_pixel(0, 0).0[0]), "it is not one flat colour");
    }

    #[test]
    fn an_unrelated_id_attribute_keeps_the_feed() {
        let raw =
            r#"<alf:liveFeedProps xmlns:alf="http://schemas.microsoft.com/office/drawing/2021/livefeed" xmlns:foo="urn:foo" foo:id="rId9" bg="1"/>"#;
        let out = super::feed_ext(Some(raw));
        assert!(out.contains("rId9"), "an unrelated foo:id is not a relationship: {out}");
        assert!(out.contains("bg=\"1\""), "the feed settings survive: {out}");
    }

    #[test]
    fn relationship_ids_are_stripped_but_feed_settings_survive() {
        let raw = r#"<alf:liveFeedProps xmlns:alf="http://schemas.microsoft.com/office/drawing/2021/livefeed" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:embed="rId3" bg="1"/>"#;
        let out = super::feed_ext(Some(raw));
        assert!(!out.contains("rId3"), "a dangling relationship id must not be written: {out}");
        assert!(out.contains("bg=\"1\""), "the feed settings survive: {out}");
    }

    #[test]
    fn inherited_namespace_declarations_are_kept_with_the_feed() {
        use craft_xml::El;

        let feed = El::new("alf:liveFeedProps").with_attr("foo:id", "42");
        let ext = El::new("a:ext").with_attr("uri", super::LIVE_FEED_URI).with_child(feed);
        let pic = El::new("p:pic")
            .with_attr("xmlns:foo", "urn:foo")
            .with_child(El::new("p:nvPicPr").with_child(El::new("p:cNvPicPr").with_child(El::new("a:extLst").with_child(ext))));

        let (props, ns) = super::live_feed_props(Some(&pic)).expect("a Cameo feed");
        let raw = craft_drawingml::xmlx::keep_with(&props, &[&ns], None);
        assert!(raw.contains("xmlns:foo=\"urn:foo\""), "the enclosing prefix must travel with the feed: {raw}");
        assert!(super::feed_ext(Some(&raw)).contains("foo:id=\"42\""), "an unrelated id stays: {raw}");
    }

    #[test]
    fn a_nearer_namespace_declaration_overrides_an_ancestor() {
        use craft_xml::El;

        let feed = El::new("alf:liveFeedProps").with_attr("foo:id", "42");
        let ext = El::new("a:ext").with_attr("uri", super::LIVE_FEED_URI).with_attr("xmlns:foo", "urn:inner").with_child(feed);
        let pic = El::new("p:pic")
            .with_attr("xmlns:foo", "http://schemas.openxmlformats.org/officeDocument/2006/relationships")
            .with_child(El::new("p:nvPicPr").with_child(El::new("p:cNvPicPr").with_child(El::new("a:extLst").with_child(ext))));

        let (props, ns) = super::live_feed_props(Some(&pic)).expect("a Cameo feed");
        let raw = craft_drawingml::xmlx::keep_with(&props, &[&ns], None);
        assert!(raw.contains("xmlns:foo=\"urn:inner\""), "the inner prefix must win: {raw}");
        assert!(super::feed_ext(Some(&raw)).contains("foo:id=\"42\""), "an unrelated id stays: {raw}");
    }

    #[test]
    fn a_sibling_namespace_declaration_does_not_reach_a_later_feed() {
        use craft_xml::El;

        let sibling = El::new("p:cNvPr").with_attr("xmlns:foo", "http://schemas.openxmlformats.org/officeDocument/2006/relationships");
        let feed = El::new("alf:liveFeedProps").with_attr("foo:id", "42");
        let ext = El::new("a:ext").with_attr("uri", super::LIVE_FEED_URI).with_child(feed);
        let pic = El::new("p:pic")
            .with_child(El::new("p:nvPicPr").with_child(sibling).with_child(El::new("p:cNvPicPr").with_child(El::new("a:extLst").with_child(ext))));

        let (props, ns) = super::live_feed_props(Some(&pic)).expect("a Cameo feed");
        let raw = craft_drawingml::xmlx::keep_with(&props, &[&ns], None);
        assert!(!raw.contains("xmlns:foo"), "a sibling binding is not in scope here: {raw}");
        assert!(super::feed_ext(Some(&raw)).contains("foo:id=\"42\""), "an unrelated id stays: {raw}");
    }
}
