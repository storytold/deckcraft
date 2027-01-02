//! Pictures the `image` crate refuses and other programs show: PNG files with wrong checksums or
//! cut short, and TIFF files with a palette.

use std::io::Cursor;

/// Decode one of those, unless it takes more than `max` bytes.
pub(super) fn decode(bytes: &[u8], max: u64) -> Option<image::RgbaImage> {
    if bytes.starts_with(b"\x89PNG") { damaged_png(bytes, max) } else { palette_tiff(bytes, max) }
}

/// The rows of a PNG file up to the first that can't be read, over transparent ones. Its checksums
/// are not looked at.
fn damaged_png(bytes: &[u8], max: u64) -> Option<image::RgbaImage> {
    let mut options = png::DecodeOptions::default();
    options.set_ignore_checksums(true);
    let mut decoder = png::Decoder::new_with_options(Cursor::new(bytes), options);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let (w, h) = reader.info().size();
    // The passes of an interlaced one do not come in the order of its rows.
    if !super::fits(w, h, max) || reader.info().interlaced {
        return None;
    }
    let mut out = image::RgbaImage::new(w, h);
    let samples = reader.output_color_type().0.samples();
    let mut read = 0;
    for row in out.rows_mut() {
        let Ok(Some(line)) = reader.next_row() else { break };
        read += 1;
        for (px, s) in row.zip(line.data().chunks_exact(samples)) {
            px.0 = match *s {
                [l] => [l, l, l, 255],
                [l, a] => [l, l, l, a],
                [r, g, b] => [r, g, b, 255],
                [r, g, b, a] => [r, g, b, a],
                _ => [0; 4],
            };
        }
    }
    (read > 0).then_some(out)
}

/// A TIFF file whose samples are places in a palette: read as a grey picture, whose levels are then
/// looked up.
fn palette_tiff(bytes: &[u8], max: u64) -> Option<image::RgbaImage> {
    let little = match bytes.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let short = |b: &[u8], at: usize| {
        let v = b.get(at..at + 2)?.try_into().ok()?;
        Some(if little { u16::from_le_bytes(v) } else { u16::from_be_bytes(v) })
    };
    let long = |b: &[u8], at: usize| {
        let v = b.get(at..at + 4)?.try_into().ok()?;
        usize::try_from(if little { u32::from_le_bytes(v) } else { u32::from_be_bytes(v) }).ok()
    };
    const WIDTH: u16 = 256;
    const HEIGHT: u16 = 257;
    const BITS: u16 = 258;
    const PHOTOMETRIC: u16 = 262;
    const PREDICTOR: u16 = 317;
    const COLOR_MAP: u16 = 320;
    const TILE_WIDTH: u16 = 322;
    let dir = long(bytes, 4)?;
    let entry = |tag: u16| (0..usize::from(short(bytes, dir)?)).map(|i| dir + 2 + i * 12).find(|&at| short(bytes, at) == Some(tag));
    let photometric = entry(PHOTOMETRIC)?;
    // 3: palette.
    if short(bytes, photometric + 8)? != 3 {
        return None;
    }
    let (bits_at, width_at) = (entry(BITS)?, entry(WIDTH)?);
    let bits = u32::from(short(bytes, bits_at + 8)?);
    // Sizes are written in two bytes or in four.
    let size = |at: usize| if short(bytes, at + 2)? == 3 { short(bytes, at + 8).map(u32::from) } else { u32::try_from(long(bytes, at + 8)?).ok() };
    let (w, h) = (size(width_at)?, size(entry(HEIGHT)?)?);
    if !super::fits(w, h, max) {
        return None;
    }
    let map = entry(COLOR_MAP)?;
    let (count, map) = (long(bytes, map + 4)?, long(bytes, map + 8)?);
    if !matches!(bits, 1 | 4 | 8) || count != 3 << bits {
        return None;
    }
    let mut grey = bytes.to_vec();
    let mut set = |at: usize, v: u16| {
        let place = grey.get_mut(at + 8..at + 10)?;
        place.copy_from_slice(&if little { v.to_le_bytes() } else { v.to_be_bytes() });
        Some(())
    };
    // 1: black is zero.
    set(photometric, 1)?;
    // Samples of half a byte are read in pairs, as one of a whole byte: no grey picture has them.
    let paired = bits == 4;
    if paired {
        if entry(TILE_WIDTH).is_some() || entry(PREDICTOR).is_some_and(|at| short(bytes, at + 8) != Some(1)) {
            return None;
        }
        set(bits_at, 8)?;
        let bytes_across = w.div_ceil(2);
        if short(bytes, width_at + 2)? == 3 {
            set(width_at, u16::try_from(bytes_across).ok()?)?;
        } else {
            let v = if little { bytes_across.to_le_bytes() } else { bytes_across.to_be_bytes() };
            grey.get_mut(width_at + 8..width_at + 12)?.copy_from_slice(&v);
        }
    }
    let grey = image::load_from_memory(&grey).ok()?.to_luma8();
    if (grey.width(), grey.height()) != (if paired { w.div_ceil(2) } else { w }, h) {
        return None;
    }
    // All the reds, all the greens and all the blues, of 16 bits.
    let level = |i: usize| short(bytes, map + i * 2).map(|v| (v >> 8) as u8);
    let n = 1usize << bits;
    let palette: Vec<[u8; 4]> = (0..n).map(|i| Some([level(i)?, level(n + i)?, level(2 * n + i)?, 255])).collect::<Option<_>>()?;
    let step = 255 / (n - 1);
    let mut out = image::RgbaImage::new(w, h);
    for (x, y, to) in out.enumerate_pixels_mut() {
        let at = if paired {
            let pair = grey.get_pixel(x / 2, y).0[0];
            usize::from(if x % 2 == 0 { pair >> 4 } else { pair & 0xF })
        } else {
            usize::from(grey.get_pixel(x, y).0[0]) / step
        };
        to.0 = *palette.get(at)?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    /// Red and green quarters over a blue half, 8 × 8.
    fn colours(x: u32, y: u32) -> [u8; 4] {
        if y >= 4 {
            [0, 0, 255, 255]
        } else if x < 4 {
            [255, 0, 0, 255]
        } else {
            [0, 255, 0, 255]
        }
    }

    #[test]
    fn a_damaged_png_shows_the_rows_it_has() {
        let img = image::RgbaImage::from_fn(8, 8, |x, y| image::Rgba(colours(x, y)));
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let at = png.windows(4).position(|w| w == b"IDAT").unwrap();
        let len = u32::from_be_bytes(png[at - 4..at].try_into().unwrap()) as usize;
        png[at + 4 + len] ^= 0xFF;
        assert!(image::load_from_memory(&png).is_err());
        assert_eq!(super::super::decode(&png), Some(img), "a wrong checksum");
        for n in 0..png.len() {
            super::super::decode(&png[..n]);
        }
    }

    #[test]
    fn a_tiff_with_a_palette_has_its_colours() {
        for (little, half) in [(true, false), (false, false), (true, true), (false, true)] {
            // Seven columns of half a byte each: a row ends in half a byte of nothing.
            let (w, bits, strip, levels) = if half { (7u32, 4u32, 32u32, 16u32) } else { (8, 8, 64, 256) };
            let short = |v: u16| if little { v.to_le_bytes() } else { v.to_be_bytes() };
            let long = |v: u32| if little { v.to_le_bytes() } else { v.to_be_bytes() };
            let mut f = if little { b"II*\0".to_vec() } else { b"MM\0*".to_vec() };
            f.extend(long(8));
            // Width, height, bits, compression, photometric, strip at, samples, rows, bytes, palette.
            let tags = [(256, w), (257, 8), (258, bits), (259, 1), (262, 3), (273, 134), (277, 1), (278, 8), (279, strip), (320, 134 + strip)];
            f.extend(short(tags.len() as u16));
            for (tag, v) in tags {
                let map = tag == 320;
                f.extend([short(tag), short(if map || tag != 273 { 3 } else { 4 })].concat());
                f.extend(long(if map { 3 * levels } else { 1 }));
                if map || tag == 273 {
                    f.extend(long(v));
                } else {
                    f.extend([short(v as u16), [0; 2]].concat());
                }
            }
            f.extend(long(0));
            let place = |x: u32, y: u32| match colours(x, y) {
                _ if x >= w => 0u8,
                [255, ..] => 1,
                [_, 255, ..] => 2,
                _ => 7,
            };
            for y in 0..8 {
                if half {
                    f.extend((0..4).map(|x| place(2 * x, y) << 4 | place(2 * x + 1, y)));
                } else {
                    f.extend((0..8).map(|x| place(x, y)));
                }
            }
            assert_eq!(f.len() as u32, 134 + strip);
            for of in [1, 2, 7] {
                f.extend((0..levels).flat_map(|i| short(if i == of { 0xFFFF } else { 0 })));
            }
            let img = super::super::decode(&f).unwrap();
            assert_eq!(img.dimensions(), (w, 8));
            assert!(img.enumerate_pixels().all(|(x, y, p)| p.0 == colours(x, y)), "little end first: {little}, half a byte: {half}");
            // One too big to open is not decoded.
            assert!(super::decode(&f, 16).is_none());
            for n in 0..f.len() {
                super::super::decode(&f[..n]);
            }
        }
    }
}
