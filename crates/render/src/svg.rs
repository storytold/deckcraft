//! SVG pictures use the workspace's bounded SVG parser and rasterizer. Only vector content
//! is admitted: neither linked resources nor nested image data are resolved.

use std::sync::{Arc, LazyLock};

use craft_svg::tree::{self, Limits, draw, usvg};

const MAX_SIDE: u32 = 8192;
const DRAW_BYTES: u64 = 256 << 20;

pub(super) fn is_svg(bytes: &[u8]) -> bool {
    // Avoid UTF-8 conversion for binary pictures. The shared sniffer only looks at this prefix.
    let head = &bytes[..bytes.len().min(4096)];
    let head = head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head);
    head.iter().copied().find(|b| !b.is_ascii_whitespace()) == Some(b'<') && craft_svg::sniff::is_svg(bytes)
}

/// Use compiled-in faces on desktop and web, without looking up fonts on the host.
static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    use usvg::fontdb::{Database, Family, Query, Source};
    let mut db = Database::new();
    for bytes in deckcraft_fonts::bundled() {
        db.load_font_source(Source::Binary(Arc::new(bytes)));
    }
    let preferred = deckcraft_fonts::DEFAULT_FAMILY;
    let fallback = if db.query(&Query { families: &[Family::Name(preferred)], ..Default::default() }).is_some() {
        preferred
    } else {
        deckcraft_fonts::LAST_RESORT_FAMILY
    };
    db.set_sans_serif_family(fallback);
    // usvg falls back to its generic serif entry for names unavailable in the database.
    if db.query(&Query { families: &[Family::Serif], ..Default::default() }).is_none() {
        db.set_serif_family(fallback);
    }
    Arc::new(db)
});

fn parse(bytes: &[u8]) -> Option<usvg::Tree> {
    // Parsing may run on a Rayon worker or in a browser. Keep expanded reference depth
    // well below the shared parser's desktop default, which needs a large thread stack.
    let limits = Limits { bytes: 16 << 20, depth: 32, tree_depth: 32, xml_nodes: 100_000, refuse_entity_markup: true, ..Limits::default() };
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _| None), resolve_string: Box::new(|_, _| None) },
        fontdb: Arc::clone(&FONTS),
        ..Default::default()
    };
    tree::parse(bytes, &limits, &options).ok()
}

pub(super) fn natural_size(bytes: &[u8]) -> Option<(f64, f64)> {
    let size = parse(bytes)?.size();
    Some((f64::from(size.width()), f64::from(size.height())))
}

pub(super) fn rasterize(bytes: &[u8], side: u32) -> Option<image::RgbaImage> {
    let tree = parse(bytes)?;
    let size = tree.size();
    let mut side = side.clamp(16, MAX_SIDE);
    let pixmap = loop {
        let scale = side as f32 / size.width().max(size.height());
        if !scale.is_finite() {
            return None;
        }
        let dim = |n: f32| (n * scale).round().clamp(1.0, side as f32) as u32;
        let (w, h) = (dim(size.width()), dim(size.height()));
        let transform = draw::tiny_skia::Transform::from_scale(scale, scale);
        match draw::render(&tree, transform, w, h, 0, DRAW_BYTES) {
            Ok(pixmap) => break pixmap,
            // A large target can leave no room for an isolated group or mask. Try a smaller
            // raster; do not retry structural or complexity refusals.
            Err(refusal) if refusal.memory && side > 16 => side = (side / 2).max(16),
            Err(_) => return None,
        }
    };
    let (w, h) = (pixmap.width(), pixmap.height());
    let mut bytes = pixmap.take();
    for pixel in bytes.as_chunks_mut::<4>().0 {
        let a = u32::from(pixel[3]);
        if (1..255).contains(&a) {
            for c in &mut pixel[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    image::RgbaImage::from_raw(w, h, bytes)
}
