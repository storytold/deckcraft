//! Cameo marker: `alf:liveFeedProps` in a picture's non-visual properties.
//!
//! PowerPoint identifies a camera object by an extension in `p:cNvPicPr`: the shape is an ordinary
//! `p:pic` whose `a:blip` carries the placeholder as an [`asvg:svgBlip`](SVG_BLIP_URI). The reader
//! and writer live in the shared `craft-pptx` crate, which knows nothing of cameras, so the deck
//! layer reads the marker out of the slide's XML on import and writes it back into the exported
//! slide (see `post_import_cameo` and `patch_pic_cameos` in the crate root). Both extension URIs
//! are taken from a PowerPoint-authored file; the `livefeed` schema itself (MS-ODRAWXML) describes
//! the feed's background properties, which we keep verbatim.

use craft_drawingml::xmlx::{self, keep_xml};
use craft_xml::{El, Local, Node};
use deckcraft_model::{CameraBackground, CameraBackgroundMode};

/// Extension URI of `alf:liveFeedProps` in `p:cNvPicPr`, as PowerPoint writes it.
pub(crate) const LIVE_FEED_URI: &str = "{51228E76-BA90-4043-B771-695A4F85340A}";
/// Extension URI of `asvg:svgBlip` in `a:blip` (Office 2016 SVG picture).
pub(crate) const SVG_BLIP_URI: &str = "{96DAC541-7B7A-43D3-8B79-37D633B846F1}";
pub(crate) const NS_ALF: &str = "http://schemas.microsoft.com/office/drawing/2021/livefeed";

fn is_feed_uri(uri: &str) -> bool {
    // PowerPoint writes the GUID; some generators name the schema namespace instead.
    let uri = uri.trim();
    uri.eq_ignore_ascii_case(LIVE_FEED_URI) || uri.eq_ignore_ascii_case(NS_ALF)
}

/// The `alf:liveFeedProps` element inside `p:cNvPicPr/a:extLst`, if the picture is a Cameo.
pub(crate) fn live_feed_props(nv_pic_pr: Option<&El>) -> Option<&El> {
    let exts = nv_pic_pr?.child(Local("extLst"))?;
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

/// The background mode a feed's `alf:backgroundProps` names, if it names one.
pub(crate) fn read_background(props: &El) -> Option<CameraBackground> {
    let bg = props.child(Local("backgroundProps"))?;
    let mode = bg.elements().find_map(|e| CameraBackgroundMode::from_xml_name(e.local()))?;
    Some(CameraBackground::new(mode))
}

/// The feed kept as text so its settings survive a save, with the declarations its prefixes need.
/// A feed whose children name a package relationship (`r:embed`, `r:link`, `r:id`) is not kept:
/// export creates no such relationship, so writing the old feed back would leave a dangling
/// reference in a file PowerPoint repairs.
pub(crate) fn kept_feed(props: &El, decls: &[(String, String)]) -> Option<String> {
    (!xmlx::has_rel_refs(props)).then(|| keep_xml(props, decls))
}

/// The relationship id of a blip's `asvg:svgBlip` placeholder, when it carries one. A Cameo's
/// placeholder art is an SVG in the extension list with no `r:embed` on the blip itself.
pub(crate) fn svg_blip_rid(blip: &El) -> Option<String> {
    let exts = blip.child(Local("extLst"))?;
    exts.elements()
        .filter(|e| e.is(Local("ext")) && e.attr_local("uri") == Some(SVG_BLIP_URI))
        .find_map(|e| e.find(Local("svgBlip")).and_then(|s| s.attr_local("r:embed")).map(str::to_string))
}

/// The `a:extLst` written into an exported picture's `p:cNvPicPr`: the extension that makes
/// PowerPoint read the picture as a Cameo. `raw` is the feed read from the file, kept so its
/// settings survive; without one an empty feed — what PowerPoint writes for a plain camera —
/// stands in. `background` is our structured choice, written over the kept feed's
/// `backgroundProps` so a mode set in DeckCraft reaches PowerPoint.
pub(crate) fn live_feed_ext(raw: Option<&str>, background: Option<&CameraBackground>) -> String {
    format!(r#"<a:extLst><a:ext uri="{LIVE_FEED_URI}">{}</a:ext></a:extLst>"#, feed_xml(raw, background))
}

fn feed_xml(raw: Option<&str>, background: Option<&CameraBackground>) -> String {
    match background {
        None => raw.and_then(clean_feed).unwrap_or_else(|| format!(r#"<alf:liveFeedProps xmlns:alf="{NS_ALF}"/>"#)),
        Some(bg) => feed_with_background(raw, bg),
    }
}

/// The kept feed with its `backgroundProps` replaced by ours, preserving every other child (and
/// every unknown child of the old `backgroundProps`). A feed that names a relationship, or isn't
/// a feed at all, is replaced by a feed carrying only the background: writing the old one back
/// would leave a dangling relationship in a file PowerPoint repairs.
fn feed_with_background(raw: Option<&str>, bg: &CameraBackground) -> String {
    let Some((mut root, ns)) = raw.and_then(clean_feed_doc) else {
        let mut root = El::new("alf:liveFeedProps").with_attr("xmlns:alf", NS_ALF);
        root.push(background_props("alf", bg, None));
        return keep_xml(&root, &[]);
    };
    let prefix = if root.prefix().is_empty() { "alf" } else { root.prefix() }.to_string();
    if prefix == "alf" && !root.attrs.iter().any(|(k, _)| k == "xmlns:alf") {
        root.attrs.push(("xmlns:alf".into(), NS_ALF.into()));
    }
    let old = root.elements().find(|e| e.is(Local("backgroundProps"))).cloned();
    root.children.retain(|n| !matches!(n, Node::El(e) if e.is(Local("backgroundProps"))));
    root.children.insert(0, background_props(&prefix, bg, old.as_ref()).into());
    keep_xml(&root, &ns)
}

/// `<alf:backgroundProps><alf:Blur/><extLst…/></alf:backgroundProps>`, keeping the children of
/// the old element that are not a mode.
fn background_props(prefix: &str, bg: &CameraBackground, old: Option<&El>) -> El {
    let mut props = El::new(format!("{prefix}:backgroundProps"));
    props.push(El::new(format!("{prefix}:{}", bg.mode.xml_name())));
    if let Some(old) = old {
        for child in old.elements() {
            if CameraBackgroundMode::from_xml_name(child.local()).is_none() {
                props.push(child.clone());
            }
        }
    }
    props
}

/// Re-serialize the kept feed through the parser, so only a single `liveFeedProps` element (with
/// its namespaces) reaches the output and a damaged or hostile string writes nothing extra.
fn clean_feed(raw: &str) -> Option<String> {
    clean_feed_doc(raw).map(|(root, ns)| keep_xml(&root, &ns))
}

fn clean_feed_doc(raw: &str) -> Option<(El, Vec<(String, String)>)> {
    let root = xmlx::parse(raw.as_bytes()).ok()?;
    // A feed naming a relationship cannot be written back: the export creates no such
    // relationship, so PowerPoint would see a dangling reference in a repaired file.
    if root.local() != "liveFeedProps" || xmlx::has_rel_refs(&root) {
        return None;
    }
    let ns = xmlx::ns_decls(&root);
    Some((root, ns))
}
