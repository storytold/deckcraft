//! SVG pictures (`image/svg+xml`, and SVGZ): parsed by `craft-svg` — the bounded usvg entry
//! point — and drawn as vectors into a bitmap of the size the slide needs, so they go through the
//! same crop, tile and recolour path as any other picture.
//!
//! Parsing and drawing are bounded (source size, nesting, memory) and never read a file: an
//! `<image>`'s href is refused rather than opened, and text and embedded rasters are not drawn —
//! the drawing's own paths are. usvg and resvg panic on some malformed drawings, so a picture
//! that does is unreadable, not a crash.

use craft_svg::{
    sniff,
    tree::{self, Limits, usvg},
};

/// Largest side drawn.
const MAX_SIDE: u32 = 8192;
/// Smallest side drawn.
const MIN_SIDE: u32 = 16;
/// Memory one drawing may use (bytes): the target plus resvg's layers, filters and patterns.
const DRAW_BUDGET: u64 = 512 << 20;

/// Is `bytes` an SVG document, plain or gzip-compressed (SVGZ)?
pub fn is_svg(bytes: &[u8]) -> bool {
    sniff::is_svg(bytes) || sniff::is_svgz(bytes)
}

/// The SVG's own viewport size in 96-dpi pixels, or `None` when it doesn't parse or has no size.
pub fn natural_size(bytes: &[u8]) -> Option<(f64, f64)> {
    let tree = parse(bytes)?;
    let size = tree.size();
    let (w, h) = (f64::from(size.width()), f64::from(size.height()));
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
}

/// Draw the SVG `bytes` into straight RGBA with its longer side `side` px (transparent where it
/// draws nothing). `None` when it doesn't parse, has no usable size, or refuses to draw.
pub fn rasterize(bytes: &[u8], side: u32) -> Option<image::RgbaImage> {
    let side = side.clamp(MIN_SIDE, MAX_SIDE);
    // usvg and resvg panic on some malformed drawings (a filter offset past the pixmap); such a
    // file is unreadable, not a crash.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(bytes, side))).ok().flatten()
}

/// The parse tree drawn into straight RGBA with its longer side `side` px.
fn draw(bytes: &[u8], side: u32) -> Option<image::RgbaImage> {
    let tree = parse(bytes)?;
    let size = tree.size();
    let (iw, ih) = (size.width(), size.height());
    if !(iw.is_finite() && ih.is_finite() && iw > 0.0 && ih > 0.0) {
        return None;
    }
    let k = side as f32 / iw.max(ih);
    let w = (iw * k).round().clamp(1.0, MAX_SIDE as f32) as u32;
    let h = (ih * k).round().clamp(1.0, MAX_SIDE as f32) as u32;
    if w == 0 || h == 0 {
        return None;
    }
    let pixmap = tree::draw::render(&tree, usvg::Transform::from_scale(k, k), w, h, 0, DRAW_BUDGET).ok()?;
    let mut px = pixmap.data().to_vec();
    // Premultiplied to straight.
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            for c in p.iter_mut().take(3) {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    image::RgbaImage::from_raw(pixmap.width(), pixmap.height(), px)
}

/// The parse tree of an SVG or SVGZ within [`limits`], or `None` when it doesn't parse.
fn parse(bytes: &[u8]) -> Option<usvg::Tree> {
    // Bounded for a render thread's stack: usvg's conversion recurses per level of the tree it
    // builds, so the nesting caps stay well under a couple of megabytes of stack.
    let limits = Limits { depth: 128, tree_depth: 64, ..Limits::default() };
    // Never read a file and never load an embedded image: an `<image>` href is a path on the
    // user's disk by default, and a data URL would be an unbounded nested document. Such images
    // are left out; the drawing's own paths still render.
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _| None), resolve_string: Box::new(|_, _| None) },
        ..usvg::Options::default()
    };
    tree::parse(bytes, &limits, &options).ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use std::io::Write;

    use super::*;

    /// A red 40×20 rectangle.
    const RECT: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"20\" viewBox=\"0 0 40 20\"><rect width=\"40\" height=\"20\" fill=\"#e02020\"/></svg>";

    fn red(p: &[u8]) -> bool {
        p[0] > 200 && p[1] < 60 && p[2] < 60 && p[3] > 200
    }

    #[test]
    fn an_svg_draws_at_its_own_proportions_and_colour() {
        let img = rasterize(RECT, 40).expect("draws");
        assert_eq!(img.dimensions(), (40, 20), "the longer side is drawn at `side`, the rest in proportion");
        assert!(red(&img.get_pixel(20, 10).0), "the middle of a full-bleed rect is its fill");
        assert_eq!(rasterize(RECT, 20).expect("draws").dimensions(), (20, 10));
        assert_eq!(natural_size(RECT), Some((40.0, 20.0)), "the viewport size is the natural size");
    }

    #[test]
    fn a_gzipped_svg_draws() {
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(RECT).expect("gzip");
        let gz = enc.finish().expect("finish");
        assert!(is_svg(&gz), "the gzip magic is the SVGZ form");
        assert!(red(&rasterize(&gz, 40).expect("unpacks and draws").get_pixel(20, 10).0));
    }

    #[test]
    fn hostile_input_is_unreadable_not_a_crash() {
        // A nesting bomb past the depth cap: refused while counting, before any recursion.
        let deep = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"8\" height=\"8\">{}<g/>{}", "<g>".repeat(500), "</g>".repeat(500));
        let cases: Vec<&[u8]> = vec![
            &RECT[..RECT.len() / 2],
            b"not svg at all",
            b"\xff\xfe\xfd",
            deep.as_bytes(),
            // An `<image>` href and text: refused rather than read from disk or shaped with fonts.
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"8\" height=\"8\"><image href=\"relative/path.png\"/><text>x</text></svg>",
        ];
        for bad in &cases {
            let _ = rasterize(bad, 32);
        }
        assert!(rasterize(cases[0], 32).is_none(), "a truncated document is unreadable");
        assert!(rasterize(cases[1], 32).is_none());
        assert!(rasterize(cases[2], 32).is_none());
        assert!(rasterize(cases[3], 32).is_none(), "nesting past the cap is refused, not followed");
    }

    #[test]
    fn the_picture_pipeline_dispatches_on_the_sniff() {
        // decode and natural_size take no format argument, so SVG pictures need no caller change.
        let img = crate::images::decode(RECT).expect("decode");
        assert_eq!(img.dimensions(), (1024, 512), "drawn at the default side, in proportion");
        assert_eq!(crate::images::natural_size(RECT), Some((40.0, 20.0)));
    }
}
