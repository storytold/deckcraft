//! Emoji fonts made of pictures (`CBDT`, as Noto Color Emoji on most Linux systems, and `sbix`, as
//! Apple Color Emoji). The font catalogue leaves out fonts without outlines, and these are large
//! (10 to 190 MB), so only their small tables are kept in memory: a glyph's picture is read from
//! the file when it is drawn.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use skrifa::raw::tables::bitmap::BitmapMetrics;
use skrifa::raw::tables::cblc::Cblc;
use skrifa::raw::{FontData, FontRead};
use skrifa::{GlyphId, MetadataProvider};

/// Most bytes of tables kept in memory for one font, and of one glyph's picture.
const MAX_TABLES: u64 = 32 << 20;
const MAX_PICTURE: usize = 4 << 20;
/// Folders deep, and entries, looked at for emoji fonts in each font folder.
const MAX_DEPTH: usize = 6;
const MAX_ENTRIES: usize = 20_000;

/// The picture of a glyph, and where it goes from the glyph's origin (ems, y up).
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphPicture {
    pub png: Vec<u8>,
    /// Pixels of the picture per em.
    pub per_em: f64,
    pub left: f64,
    pub edge: Edge,
}

/// The side of the picture whose height is known, and that height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Top(f64),
    Bottom(f64),
}

/// The pictures of a font, in several sizes, left in its file.
pub(crate) struct Pictures {
    file: Mutex<File>,
    sizes: Sizes,
}

enum Sizes {
    Cbdt {
        cblc: Vec<u8>,
        at: u64,
    },
    /// Where each size is in the file, with its pixels per em.
    Sbix {
        sizes: Vec<(u64, f64)>,
        glyphs: u32,
        apple: bool,
    },
}

struct Table {
    tag: [u8; 4],
    at: u64,
    len: u64,
}

fn read_at(file: &mut File, at: u64, len: usize) -> Option<Vec<u8>> {
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut bytes = vec![0; len];
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// The first face of `path` without its pictures, as a font file of its own, and its pictures.
/// `None` when it has none, or has colour outlines, which are better.
pub(crate) fn open(path: &Path) -> Option<(Vec<u8>, Pictures)> {
    let mut file = File::open(path).ok()?;
    let mut start = read_at(&mut file, 0, 16)?;
    let mut base = 0;
    if start.starts_with(b"ttcf") {
        base = u64::from(be32(&start, 12)?);
        start = read_at(&mut file, base, 12)?;
    }
    let count = usize::from(be16(&start, 4)?);
    let list = read_at(&mut file, base + 12, count * 16)?;
    let tables: Vec<Table> = list
        .as_chunks::<16>()
        .0
        .iter()
        .filter_map(|r| Some(Table { tag: r.get(..4)?.try_into().ok()?, at: u64::from(be32(r, 8)?), len: u64::from(be32(r, 12)?) }))
        .collect();
    let find = |tag: &[u8; 4]| tables.iter().find(|t| &t.tag == tag);
    if find(b"COLR").is_some() {
        return None;
    }
    let sbix = find(b"sbix");
    let cbdt = find(b"CBDT").filter(|_| sbix.is_none());
    let picture = sbix.or(cbdt)?;
    let kept: Vec<&Table> = tables.iter().filter(|t| !matches!(&t.tag, b"CBDT" | b"sbix")).collect();
    if kept.iter().map(|t| t.len).sum::<u64>() > MAX_TABLES {
        return None;
    }
    let small = without_pictures(&mut file, &start, &kept)?;
    let sizes = match cbdt {
        Some(_) => {
            let index = find(b"CBLC").filter(|t| t.len <= MAX_TABLES)?;
            Sizes::Cbdt { cblc: read_at(&mut file, index.at, usize::try_from(index.len).ok()?)?, at: picture.at }
        }
        None => sbix_sizes(&mut file, picture, &small)?,
    };
    Some((small, Pictures { file: Mutex::new(file), sizes }))
}

fn without_pictures(file: &mut File, start: &[u8], tables: &[&Table]) -> Option<Vec<u8>> {
    let mut font = start.get(..4)?.to_vec();
    font.extend(u16::try_from(tables.len()).ok()?.to_be_bytes());
    font.extend([0; 6]);
    let mut at = 12 + tables.len() * 16;
    let mut body = Vec::new();
    for t in tables {
        let bytes = read_at(file, t.at, usize::try_from(t.len).ok()?)?;
        font.extend(t.tag);
        font.extend([0; 4]);
        font.extend(u32::try_from(at).ok()?.to_be_bytes());
        font.extend(u32::try_from(bytes.len()).ok()?.to_be_bytes());
        body.extend_from_slice(&bytes);
        body.resize(body.len().next_multiple_of(4), 0);
        at = 12 + tables.len() * 16 + body.len();
    }
    font.append(&mut body);
    Some(font)
}

fn sbix_sizes(file: &mut File, table: &Table, font: &[u8]) -> Option<Sizes> {
    let font = skrifa::FontRef::new(font).ok()?;
    let glyphs = font.glyph_metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default()).glyph_count();
    let count = be32(&read_at(file, table.at, 8)?, 4)?.min(64) as usize;
    let offsets = read_at(file, table.at + 8, count * 4)?;
    let sizes = (0..count)
        .filter_map(|i| {
            let at = table.at + u64::from(be32(&offsets, i * 4)?);
            let per_em = f64::from(be16(&read_at(file, at, 4)?, 0)?);
            (per_em > 0.0).then_some((at, per_em))
        })
        .collect();
    let family = font.localized_strings(skrifa::string::StringId::FAMILY_NAME).english_or_first().map(|s| s.to_string());
    Some(Sizes::Sbix { sizes, glyphs, apple: family.is_some_and(|f| f.contains("Apple Color Emoji")) })
}

/// The sizes, the best for `per_em` pixels first: the next larger, else the largest.
fn best_first<T>(mut sizes: Vec<(f64, T)>, per_em: f64) -> Vec<(f64, T)> {
    sizes.sort_by(|a, b| {
        let enough = |v: f64| v >= per_em;
        enough(b.0).cmp(&enough(a.0)).then(if enough(a.0) { a.0.total_cmp(&b.0) } else { b.0.total_cmp(&a.0) })
    });
    sizes
}

impl Pictures {
    /// The picture of `gid` in the best size to draw it at `per_em` pixels per em.
    pub(crate) fn get(&self, font: &skrifa::FontRef<'_>, gid: u32, per_em: f64) -> Option<GlyphPicture> {
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        match &self.sizes {
            Sizes::Cbdt { cblc, at } => cbdt_picture(&mut file, cblc, *at, gid, per_em),
            Sizes::Sbix { sizes, glyphs, apple } => {
                if gid >= *glyphs {
                    return None;
                }
                let sizes = sizes.iter().map(|(at, size)| (*size, *at)).collect();
                best_first(sizes, per_em).into_iter().find_map(|(size, at)| sbix_picture(&mut file, font, (at, size), gid, *apple))
            }
        }
    }
}

fn cbdt_picture(file: &mut File, cblc: &[u8], at: u64, gid: u32, per_em: f64) -> Option<GlyphPicture> {
    let table = Cblc::read(FontData::new(cblc)).ok()?;
    let sizes = table.bitmap_sizes().iter().map(|s| (f64::from(s.ppem_y()), s)).filter(|s| s.0 > 0.0).collect();
    best_first(sizes, per_em).into_iter().find_map(|(size, strike)| {
        let place = strike.location(table.offset_data(), GlyphId::new(gid)).ok()?;
        if place.data_size == 0 || place.data_size > MAX_PICTURE {
            return None;
        }
        let data = read_at(file, at + place.data_offset as u64, place.data_size)?;
        // Formats 17 to 19: short, long or no measurements, then a PNG with its length.
        let signed = |i: usize| data.get(i).map(|b| f64::from(i8::from_be_bytes([*b])));
        let (left, top, head) = match place.format {
            17 => (signed(2)?, signed(3)?, 5),
            18 => (signed(2)?, signed(3)?, 8),
            19 => {
                let m = BitmapMetrics::Big(place.metrics?);
                let BitmapMetrics::Big(m) = m else { return None };
                (f64::from(m.hori_bearing_x()), f64::from(m.hori_bearing_y()), 0)
            }
            _ => return None,
        };
        let len = be32(&data, head)? as usize;
        let png = data.get(head + 4..(head + 4).checked_add(len)?)?.to_vec();
        Some(GlyphPicture { png, per_em: size, left: left / size, edge: Edge::Top(top / size) })
    })
}

fn sbix_picture(file: &mut File, font: &skrifa::FontRef<'_>, (at, size): (u64, f64), gid: u32, apple: bool) -> Option<GlyphPicture> {
    let mut from = gid;
    // A glyph can be the same as another one.
    for _ in 0..4 {
        let place = read_at(file, at + 4 + u64::from(from) * 4, 8)?;
        let (start, end) = (be32(&place, 0)?, be32(&place, 4)?);
        let len = usize::try_from(end.checked_sub(start)?).ok().filter(|n| (8..MAX_PICTURE).contains(n))?;
        let data = read_at(file, at + u64::from(start), len)?;
        match data.get(4..8)? {
            b"dupe" => from = u32::from(be16(&data, 8)?),
            b"png " => {
                let metrics = font.glyph_metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default());
                let em = f64::from(font.metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default()).units_per_em.max(1));
                let id = GlyphId::new(gid);
                let side = f64::from(metrics.left_side_bearing(id).unwrap_or_default());
                let bottom = f64::from(metrics.bounds(id).unwrap_or_default().y_min);
                // CoreText sets Apple's own font this much lower.
                let bottom = if apple && bottom == 0.0 { -100.0 } else { bottom };
                let signed = |i: usize| be16(&data, i).map(|v| f64::from(v.cast_signed()));
                return Some(GlyphPicture {
                    left: side / em + signed(0)? / size,
                    edge: Edge::Bottom(bottom / em + signed(2)? / size),
                    png: data.get(8..)?.to_vec(),
                    per_em: size,
                });
            }
            _ => return None,
        }
    }
    None
}

/// The installed font files named as emoji fonts, Noto's and Apple's first.
pub(crate) fn emoji_files(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for dir in dirs {
        let mut left = MAX_ENTRIES;
        look_in(dir, MAX_DEPTH, &mut left, &mut found);
    }
    let rank = |p: &PathBuf| {
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase().replace(' ', "");
        !(name.starts_with("notocoloremoji") || name.starts_with("applecoloremoji"))
    };
    found.sort_by_key(|p| (rank(p), p.clone()));
    found.dedup();
    found
}

fn look_in(dir: &Path, depth: usize, left: &mut usize, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if *left == 0 {
            return;
        }
        *left -= 1;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if path.is_dir() {
            if depth > 0 {
                look_in(&path, depth - 1, left, found);
            }
        } else if name.contains("emoji") && [".ttf", ".otf", ".ttc"].iter().any(|e| name.ends_with(e)) {
            found.push(path);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::FontDb;

    /// The colour test font with `tables` instead of its own colour tables, in a file.
    fn font_file(name: &str, tables: &[(&[u8; 4], Vec<u8>)]) -> PathBuf {
        let font = include_bytes!("../../render/tests/fixtures/colr-squares.ttf");
        let count = usize::from(be16(font, 4).unwrap());
        let mut all: Vec<([u8; 4], Vec<u8>)> = (0..count)
            .map(|i| {
                let r = &font[12 + i * 16..28 + i * 16];
                let at = be32(r, 8).unwrap() as usize;
                (r[..4].try_into().unwrap(), font[at..at + be32(r, 12).unwrap() as usize].to_vec())
            })
            .filter(|(tag, _)| !matches!(tag, b"COLR" | b"CPAL"))
            .collect();
        all.extend(tables.iter().map(|(tag, bytes)| (**tag, bytes.clone())));
        all.sort_by_key(|t| t.0);
        let mut out = font[..4].to_vec();
        out.extend(u16::try_from(all.len()).unwrap().to_be_bytes());
        out.extend([0; 6]);
        let mut at = 12 + all.len() * 16;
        for (tag, bytes) in &all {
            out.extend(tag);
            out.extend([0; 4]);
            out.extend(u32::try_from(at).unwrap().to_be_bytes());
            out.extend(u32::try_from(bytes.len()).unwrap().to_be_bytes());
            at += bytes.len().next_multiple_of(4);
        }
        for (_, mut bytes) in all {
            bytes.resize(bytes.len().next_multiple_of(4), 0);
            out.append(&mut bytes);
        }
        let dir = std::env::temp_dir().join(format!("deckcraft-emoji-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Test Emoji.ttf");
        std::fs::write(&path, out).unwrap();
        path
    }

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_be_bytes()).collect()
    }

    fn load(path: &Path) -> (FontDb, std::sync::Arc<crate::FontFace>) {
        let db = FontDb::with_font_dirs(Vec::new());
        assert!(!db.load_pictures(path, 'a'), "it has no such character");
        assert!(db.load_pictures(path, '\u{E000}'));
        let face = db.color_face_for('\u{E000}', &['\u{E000}']).unwrap();
        (db, face)
    }

    #[test]
    fn cbdt_pictures_are_read_from_the_file() {
        // Glyph 2, in one size of 100 pixels per em.
        let mut cblc = words(&[0x0003_0000, 1, 56, 24, 1, 0]);
        cblc.extend([0; 24]);
        cblc.extend([0, 2, 0, 2, 100, 100, 32, 1]);
        cblc.extend([0, 2, 0, 2, 0, 0, 0, 8]);
        cblc.extend([0, 1, 0, 17]);
        cblc.extend(words(&[4, 0, 9 + 7]));
        let mut cbdt = words(&[0x0003_0000]);
        cbdt.extend([120, 130, 0xFE, 95, 125]);
        cbdt.extend(words(&[7]));
        cbdt.extend(b"picture");
        let path = font_file("cbdt", &[(b"CBLC", cblc), (b"CBDT", cbdt)]);
        let (db, face) = load(&path);
        assert!(face.is_color());
        assert!(face.data().len() < std::fs::read(&path).unwrap().len(), "the pictures stay in the file");
        let picture = face.picture(2, 20.0).unwrap();
        assert_eq!(picture, GlyphPicture { png: b"picture".to_vec(), per_em: 100.0, left: -0.02, edge: Edge::Top(0.95) });
        assert_eq!(face.picture(3, 20.0), None);
        // It is for emoji only: text that names it takes another font, the same as before it loaded.
        assert!(!db.has_family(&face.family) && !db.families().contains(&face.family));
        assert_ne!(db.face(&face.family, "Regular").id(), face.id());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn sbix_pictures_come_in_the_best_size() {
        let size = |per_em: u16, name: &[u8]| {
            let mut out = [per_em.to_be_bytes(), 72u16.to_be_bytes()].concat();
            let data = 4 + 7 * 4;
            let end = data + 8 + name.len() as u32;
            // Six glyphs: only 2 and 3, which is the same as 2.
            out.extend(words(&[data, data, data, end, end + 10, end + 10, end + 10]));
            out.extend([0, 5, 0xFF, 0xF6]);
            out.extend(b"png ");
            out.extend(name);
            out.extend([0, 0, 0, 0]);
            out.extend(b"dupe");
            out.extend([0, 2]);
            out
        };
        let (small, large) = (size(50, b"small"), size(200, b"large"));
        let mut sbix = words(&[0x0001_0001, 2, 16, 16 + small.len() as u32]);
        sbix.extend(small);
        sbix.extend(large);
        let path = font_file("sbix", &[(b"sbix", sbix)]);
        let (_, face) = load(&path);
        let picture = face.picture(2, 20.0).unwrap();
        assert_eq!(picture, GlyphPicture { png: b"small".to_vec(), per_em: 50.0, left: 0.1, edge: Edge::Bottom(-0.2) });
        assert_eq!(face.picture(3, 51.0).unwrap().png, b"large");
        assert_eq!(face.picture(2, 900.0).unwrap().png, b"large");
        assert_eq!(face.picture(1, 20.0), None);
        assert_eq!(face.picture(60, 20.0), None);
        assert_eq!(emoji_files(&[path.parent().unwrap().to_path_buf()]), std::slice::from_ref(&path));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn damaged_files_are_refused() {
        let path = font_file("damaged", &[(b"sbix", vec![0, 1, 0, 1, 0xFF, 0xFF, 0xFF, 0xFF]), (b"junk", vec![0; 64])]);
        let bytes = std::fs::read(&path).unwrap();
        let db = FontDb::with_font_dirs(Vec::new());
        for cut in (0..bytes.len()).step_by(7) {
            std::fs::write(&path, &bytes[..cut]).unwrap();
            db.load_pictures(&path, '\u{E000}');
        }
        // Whole, but with sizes past its end: it loads at most without pictures.
        std::fs::write(&path, &bytes).unwrap();
        if db.load_pictures(&path, '\u{E000}') {
            assert_eq!(db.color_face_for('\u{E000}', &['\u{E000}']).unwrap().picture(2, 20.0), None);
        }
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
