//! Document font shaping and outlines over the shared font catalogue.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use craft::font_catalog::{Catalog, FaceInfo, FontData, FontEnv, Limits, Os, Source};
use kurbo::BezPath;
use skrifa::instance::{Location, LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::FileRef;
use skrifa::string::StringId;
use skrifa::{GlyphId, MetadataProvider};

#[cfg(not(target_arch = "wasm32"))]
mod catalog_aliases;

/// The family used when a requested family is unknown and has no substitute.
pub const FALLBACK_FAMILY: &str = "Inter";

/// The always-available last-resort face (Ubuntu Light, compiled in through
/// `epaint_default_fonts`; licence in ATTRIBUTION.md).
pub const LAST_RESORT_FAMILY: &str = "Ubuntu";

/// Compiled-in font files: the craft-fonts faces (Latin presentation fonts, then Japanese;
/// empty without `CRAFT_FONTS_DIR`), then the last-resort face.
pub fn bundled() -> Vec<&'static [u8]> {
    let mut v: Vec<&'static [u8]> = crate::CRAFT_FONTS.iter().map(|f| f.bytes).collect();
    v.push(epaint_default_fonts::UBUNTU_LIGHT);
    v
}

/// Open substitutes for families documents often ask for but we can't ship (metric-compatible
/// where one exists), tried in order after the family itself.
pub fn substitutes(family: &str) -> &'static [&'static str] {
    let f = family.to_ascii_lowercase();
    if is_monospace_family(&f) {
        return &["Liberation Mono", "Courier New", "Menlo", "Courier", "DejaVu Sans Mono"];
    }
    match f.as_str() {
        "calibri" | "calibri light" => &["Carlito", "Liberation Sans", "Arial", "Inter"],
        "cambria" | "cambria math" => &["Caladea", "Liberation Serif", "Times New Roman", "Merriweather"],
        "arial" | "helvetica" | "helvetica neue" | "arial nova" => &["Liberation Sans", "Arial", "Helvetica Neue", "Helvetica", "Inter"],
        "times new roman" | "times" => &["Liberation Serif", "Times New Roman", "Times", "Merriweather"],
        "aptos" | "aptos display" | "aptos narrow" | "segoe ui" | "segoe ui light" | "segoe ui semibold" | "tahoma" | "verdana" => {
            &["Inter", "Helvetica Neue", "Arial", "Liberation Sans"]
        }
        "georgia" | "garamond" | "book antiqua" | "palatino" | "palatino linotype" | "constantia" => &["Merriweather", "Liberation Serif", "Georgia"],
        "century gothic" | "avenir" | "avenir next" | "futura" | "gill sans" | "gill sans mt" | "trebuchet ms" | "corbel" | "candara" => {
            &["Montserrat", "Poppins", "Avenir Next", "Inter"]
        }
        "franklin gothic" | "franklin gothic book" | "franklin gothic medium" | "univers" => &["Open Sans", "Inter"],
        "open sans" | "lato" | "roboto" | "montserrat" | "poppins" | "nunito sans" => &["Inter"],
        "playfair display" | "merriweather" | "source serif 4" | "source serif pro" => &["Merriweather", "Liberation Serif", "Georgia"],
        "source sans 3" | "source sans pro" => &["Open Sans", "Inter"],
        "impact" | "arial black" => &["Montserrat", "Inter"],
        _ => &[],
    }
}

/// Families that are monospaced: when not installed, documents keep a monospaced substitute
/// ([`substitutes`]) so code blocks and columns stay aligned instead of falling back to
/// proportional Calibri.
pub fn is_monospace_family(family: &str) -> bool {
    let f = family.to_ascii_lowercase();
    let s = f.trim();
    if matches!(
        s,
        "courier new"
            | "courier"
            | "cousine"
            | "consolas"
            | "menlo"
            | "monaco"
            | "source code pro"
            | "jetbrains mono"
            | "cascadia code"
            | "cascadia code pl"
            | "cascadia mono"
            | "cascadia mono pl"
            | "fira code"
            | "fira mono"
            | "inconsolata"
            | "dejavu sans mono"
            | "sf mono"
            | "roboto mono"
            | "hack"
            | "ubuntu mono"
            | "pt mono"
            | "liberation mono"
            | "andale mono"
            | "lucida console"
            | "lucida sans typewriter"
            | "fixedsys"
            | "terminal"
            | "monospace"
            | "iosevka"
            | "monolisa"
            | "envy code r"
            | "hasklig"
    ) {
        return true;
    }
    s.starts_with("courier")
        || s.starts_with("consolas")
        || s.starts_with("inconsolata")
        || s.starts_with("iosevka")
        || s.ends_with(" mono")
        || s.ends_with(" code")
        || s.ends_with(" console")
        || s.ends_with(" typewriter")
        || s.ends_with(" monospace")
        || s.split_whitespace().any(|w| w == "mono" || w == "terminal" || w == "monospace")
}

/// Families whose open substitutes ([`substitutes`]) keep their metrics, so text drawn with
/// them breaks into the same lines.
fn has_metric_twin(family: &str) -> bool {
    matches!(
        family.to_ascii_lowercase().as_str(),
        "calibri"
            | "calibri light"
            | "cambria"
            | "cambria math"
            | "arial"
            | "helvetica"
            | "times new roman"
            | "times"
            | "courier new"
            | "courier"
            | "cousine"
    )
}

/// The installed family PowerPoint draws a missing `family` with instead of Calibri: Liberation
/// Sans and Serif as Arial and Times New Roman (observed in PowerPoint; Liberation Mono, Carlito,
/// Caladea, Arimo and Tinos are not mapped and draw in Calibri), and Windows' standard font
/// substitutes (Arial CE, Times New Roman CYR…).
fn office_twin(family: &str) -> Option<&'static str> {
    let f = family.to_ascii_lowercase();
    Some(match f.as_str() {
        "liberation sans" | "helvetica" | "helv" => "Arial",
        "liberation serif" | "times" | "tms rmn" => "Times New Roman",
        _ => {
            let base = f
                .strip_suffix(" baltic")
                .or(f.strip_suffix(" ce"))
                .or(f.strip_suffix(" cyr"))
                .or(f.strip_suffix(" greek"))
                .or(f.strip_suffix(" tur"))?;
            match base {
                "arial" => "Arial",
                "courier new" => "Courier New",
                "times new roman" => "Times New Roman",
                _ => return None,
            }
        }
    })
}

/// Office's downloadable (cloud) families: PowerPoint fetches them when a document uses them, so
/// they draw as themselves there, not as Calibri. Without them DeckCraft keeps their closest open
/// substitute ([`substitutes`]; Aptos as Inter).
fn is_office_cloud_font(family: &str) -> bool {
    let f = family.to_ascii_lowercase();
    f.starts_with("aptos") || ["bierstadt", "grandview", "seaford", "skeena", "tenorite"].iter().any(|c| f.starts_with(c))
}

/// The family PowerPoint draws a document's Latin text in when the font it names isn't installed,
/// whatever the theme, `panose` or `pitchFamily` say.
pub const MISSING_FONT_FAMILY: &str = "Calibri";

#[derive(Clone)]
enum FontBytes {
    Static(&'static [u8]),
    Owned(Arc<[u8]>),
}

/// One loaded font face.
pub struct FontFace {
    id: u32,
    /// Typographic family name (e.g. "Source Sans 3").
    pub family: String,
    /// Typographic style name (e.g. "Semibold", "Italic").
    pub style: String,
    /// The Windows (GDI) family and style names (`name` IDs 1 and 2) when the family differs from
    /// the typographic one: "Segoe UI Semibold" / "Regular" for Segoe UI Semibold. Documents name
    /// fonts this way.
    pub legacy: Option<(String, String)>,
    // Shared with cached variable instances so later duplicate files enrich existing handles.
    family_aliases: Arc<RwLock<Vec<String>>>,
    legacy_aliases: RwLock<Vec<(String, String)>>,
    /// usWeightClass-style weight (400 = regular).
    pub weight: f32,
    pub italic: bool,
    bytes: FontBytes,
    index: u32,
    pub upem: f64,
    /// Ascender in font units (positive = up).
    pub ascent: f64,
    /// Descender in font units (positive = down).
    pub descent: f64,
    /// Cap height and x height in font units (estimated from the ascent when the font has no OS/2
    /// values).
    pub cap_height: f64,
    pub x_height: f64,
    /// Where the baseline sits in a line, as a share of the line's height from its top: the
    /// Windows ascent over the Windows ascent plus descent (OS/2 `usWinAscent`/`usWinDescent`),
    /// the split PowerPoint uses (computed by `line_split`).
    pub line_split: f64,
    /// Underline position (top edge, below the baseline) and thickness in font units (`post`
    /// table; 0.1 and 0.05 em when the font has none). PowerPoint draws single underlines there.
    pub underline: (f64, f64),
    /// Strikethrough position (top edge, above the baseline) and thickness in font units (OS/2;
    /// 0.26 and 0.05 em when the font has none). PowerPoint draws single strikethroughs there.
    pub strikeout: (f64, f64),
    pub shaper: harfrust::ShaperData,
    /// Variable fonts: the named instance's axis settings (user units; empty = default instance),
    /// the normalised location and the shaper's view of it.
    pub coords: Vec<([u8; 4], f32)>,
    location: Location,
    pub instance: Option<harfrust::ShaperInstance>,
    /// Basic Multilingual Plane coverage bitset, built on first use.
    bmp: std::sync::OnceLock<Box<[u64]>>,
    /// Colour glyph tables present (`is_color`), looked up on first use.
    color: std::sync::OnceLock<bool>,
}

/// A cheap `Copy` handle to a face. Faces are never unloaded, so the handle lives for the rest of
/// the process; unlike cloning an `Arc`, copying it touches no shared reference count (which made
/// parallel composition scale negatively).
#[derive(Clone, Copy)]
pub struct FaceRef(&'static FontFace);

impl FaceRef {
    /// The handle for a loaded face (memoised per face).
    pub fn of(face: &Arc<FontFace>) -> FaceRef {
        static LEAKED: RwLock<Vec<Option<&FontFace>>> = RwLock::new(Vec::new());
        let id = face.id as usize;
        if let Some(Some(f)) = LEAKED.read().unwrap_or_else(std::sync::PoisonError::into_inner).get(id) {
            return FaceRef(f);
        }
        let mut w = LEAKED.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        if w.len() <= id {
            w.resize(id + 1, None);
        }
        let f: &'static FontFace = w[id].unwrap_or_else(|| {
            let keep: &'static Arc<FontFace> = Box::leak(Box::new(face.clone()));
            keep
        });
        w[id] = Some(f);
        FaceRef(f)
    }
    pub fn get(self) -> &'static FontFace {
        self.0
    }
}

impl std::ops::Deref for FaceRef {
    type Target = FontFace;
    fn deref(&self) -> &FontFace {
        self.0
    }
}

impl std::fmt::Debug for FaceRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl PartialEq for FaceRef {
    fn eq(&self, o: &FaceRef) -> bool {
        self.0.id == o.0.id
    }
}

impl std::fmt::Debug for FontFace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FontFace({} {})", self.family, self.style)
    }
}

impl FontFace {
    /// Whether a document family name identifies this face, including localized and Windows names.
    pub fn has_family_name(&self, family: &str) -> bool {
        self.matches_family(family) || self.matches_legacy(family)
    }

    fn matches_family(&self, family: &str) -> bool {
        self.family.eq_ignore_ascii_case(family)
            || self.family_aliases.read().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(|a| a.eq_ignore_ascii_case(family))
    }

    fn matches_legacy(&self, family: &str) -> bool {
        self.legacy.as_ref().is_some_and(|(name, _)| name.eq_ignore_ascii_case(family))
            || self.legacy_aliases.read().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(|(name, _)| name.eq_ignore_ascii_case(family))
    }

    /// Match the requested Windows family with its own GDI style, including merged duplicates.
    fn matches_legacy_style(&self, family: &str, style: &str) -> bool {
        let matches = |(name, legacy_style): &(String, String)| name.eq_ignore_ascii_case(family) && norm(legacy_style) == style;
        self.legacy.as_ref().is_some_and(matches) || self.legacy_aliases.read().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(matches)
    }

    /// Enrich the retained face without replacing its bytes, metrics, ID or existing handles.
    /// Counts remain bounded across repeated font additions, as well as within each name table.
    fn merge_aliases(&self, other: &FontFace) {
        let incoming = other.family_aliases.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        let mut aliases = self.family_aliases.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        for name in incoming {
            if aliases.len() >= MAX_FACE_ALIASES {
                break;
            }
            if !aliases.iter().any(|a| a.eq_ignore_ascii_case(&name)) {
                aliases.push(name);
            }
        }
        drop(aliases);
        let incoming = other.legacy_aliases.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        let mut aliases = self.legacy_aliases.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        for (name, style) in other.legacy.iter().chain(&incoming) {
            if aliases.len() >= MAX_FACE_ALIASES {
                break;
            }
            if name.chars().count() <= MAX_NAME_CHARS
                && style.chars().count() <= MAX_NAME_CHARS
                && !aliases.iter().any(|(n, s)| n.eq_ignore_ascii_case(name) && s.eq_ignore_ascii_case(style))
            {
                aliases.push((name.clone(), style.clone()));
            }
        }
    }

    pub fn data(&self) -> &[u8] {
        match &self.bytes {
            FontBytes::Static(b) => b,
            FontBytes::Owned(v) => v,
        }
    }
    pub fn skrifa(&self) -> Option<skrifa::FontRef<'_>> {
        skrifa::FontRef::from_index(self.data(), self.index).ok()
    }
    /// Does the face draw colour glyphs (a `COLR`, `CBDT`, `sbix` or `SVG ` table, as colour emoji
    /// fonts have)?
    pub fn is_color(&self) -> bool {
        *self.color.get_or_init(|| has_color_tables(self.data(), self.index))
    }
    pub fn hb(&self) -> Option<harfrust::FontRef<'_>> {
        harfrust::FontRef::from_index(self.data(), self.index).ok()
    }
    /// Where in the design space glyphs, metrics and outlines come from.
    pub fn location(&self) -> LocationRef<'_> {
        (&self.location).into()
    }
    /// Is this a named instance of a variable font?
    pub fn is_variable(&self) -> bool {
        !self.coords.is_empty()
    }
    /// Face index within the font file (collections); 0 for plain fonts.
    pub fn index(&self) -> u32 {
        self.index
    }
    /// Unique id of this face within the process.
    pub fn id(&self) -> u32 {
        self.id
    }
    /// Does the face map `c` to a glyph?
    pub fn covers(&self, c: char) -> bool {
        let cp = c as u32;
        if cp < 0x1_0000 {
            let bits = self.bmp.get_or_init(|| {
                let mut b = vec![0u64; 1024].into_boxed_slice();
                if let Some(f) = self.skrifa() {
                    for (cp, _) in f.charmap().mappings() {
                        if cp < 0x1_0000 {
                            b[(cp / 64) as usize] |= 1 << (cp % 64);
                        }
                    }
                }
                b
            });
            return bits[(cp / 64) as usize] & (1 << (cp % 64)) != 0;
        }
        self.skrifa().is_some_and(|f| f.charmap().map(c).is_some())
    }
    /// Units per em.
    pub fn units_per_em(&self) -> f64 {
        self.upem
    }
    /// (ascent, descent) in font units, both positive.
    pub fn vertical_metrics(&self) -> (f64, f64) {
        (self.ascent, self.descent)
    }
    /// Every mapped character and its glyph id, sorted by code point (the Glyphs panel).
    pub fn chars(&self) -> Vec<(char, u32)> {
        let Some(f) = self.skrifa() else { return vec![] };
        let mut v: Vec<(char, u32)> = f.charmap().mappings().filter_map(|(cp, g)| char::from_u32(cp).map(|c| (c, g.to_u32()))).collect();
        v.sort_unstable_by_key(|x| x.0);
        v.dedup_by_key(|x| x.0);
        v
    }
    /// Advance width of glyph `gid` in font units.
    pub fn advance(&self, gid: u32) -> f64 {
        self.skrifa()
            .and_then(|f| f.glyph_metrics(Size::unscaled(), self.location()).advance_width(GlyphId::new(gid)))
            .map(|a| a as f64)
            .unwrap_or(self.upem * 0.5)
    }
    /// Glyph id for `c` (0 = .notdef).
    pub fn glyph_for(&self, c: char) -> u32 {
        self.skrifa().and_then(|f| f.charmap().map(c)).map(|g| g.to_u32()).unwrap_or(0)
    }
}

/// Process-wide font database.
pub struct FontDb {
    faces: RwLock<Vec<Arc<FontFace>>>,
    outlines: Mutex<OutlineCache>,
    catalog: Arc<Catalog>,
    scope: CatalogScope,
    /// Families (lower case) whose cataloged files have all been loaded: a family's files load
    /// together, so a lookup never settles for the one face another name loaded ("Segoe UI
    /// Semibold" loads a face of the family "Segoe UI").
    loaded_families: Mutex<(u64, std::collections::HashSet<String>)>,
    #[cfg(not(target_arch = "wasm32"))]
    catalog_aliases: catalog_aliases::CatalogAliases,
    /// System fallback state: enabled, and characters no system font covers.
    #[cfg(not(target_arch = "wasm32"))]
    sys: Mutex<SysFallback>,
    #[cfg(not(target_arch = "wasm32"))]
    coverage: Mutex<CoverageIndex>,
    /// Serializes broad coverage searches so parallel misses do not repeat file loads.
    #[cfg(not(target_arch = "wasm32"))]
    loading: Mutex<()>,
}

enum CatalogScope {
    Process,
    Isolated,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct SysFallback {
    enabled: bool,
    misses: std::collections::HashSet<char>,
    plain_misses: std::collections::HashSet<char>,
    color_misses: std::collections::HashSet<char>,
    tried: std::collections::HashSet<&'static str>,
    generation: u64,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct CoverageIndex {
    generation: u64,
    files: HashMap<std::path::PathBuf, Option<CodepointRanges>>,
}

#[cfg(not(target_arch = "wasm32"))]
struct CodepointRanges(Box<[(u32, u32)]>);

#[cfg(not(target_arch = "wasm32"))]
impl CoverageIndex {
    /// An unavailable or incomplete cmap is not evidence that the family lacks a glyph.
    fn family_may_cover(&mut self, generation: u64, faces: &[FaceInfo], family: &str, c: char) -> bool {
        if self.generation != generation {
            self.generation = generation;
            self.files.clear();
        }
        let cp = u32::from(c);
        faces.iter().filter(|face| face.family.eq_ignore_ascii_case(family)).any(|face| {
            let Some(path) = &face.path else { return true };
            let ranges = match self.files.get(path) {
                Some(ranges) => ranges,
                None => self.files.entry(path.clone()).or_insert_with(|| coverage_ranges(path)),
            };
            ranges.as_ref().is_none_or(|ranges| {
                let i = ranges.0.partition_point(|r| r.1 < cp);
                ranges.0.get(i).is_some_and(|r| r.0 <= cp)
            })
        })
    }
}

/// Read the SFNT directories and cmap tables, not the glyph/bitmap payload. A collection can
/// share a cmap across faces; read it once. Leave non-SFNT containers to the catalogue loader.
#[cfg(not(target_arch = "wasm32"))]
fn coverage_ranges(path: &std::path::Path) -> Option<CodepointRanges> {
    use std::io::{Read, Seek, SeekFrom};
    const MAX_CMAP_TABLE: usize = 4 << 20;
    const MAX_PREFLIGHT_BYTES: usize = 16 << 20;
    const MAX_MAPPINGS: usize = 4 * 0x11_0000;
    const MAX_RANGES: usize = 1 << 17;
    // A file may have been replaced since discovery. Opening a FIFO would block.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut bytes_left = MAX_PREFLIGHT_BYTES;
    let mut read_at = |offset: u64, buf: &mut [u8]| -> Option<()> {
        bytes_left = bytes_left.checked_sub(buf.len())?;
        file.seek(SeekFrom::Start(offset)).ok()?;
        file.read_exact(buf).ok()
    };
    let be32 = |bytes: &[u8]| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let is_sfnt = |head: &[u8]| matches!(&head[..4], b"OTTO" | b"\0\x01\0\0" | b"true" | b"typ1");
    let mut head = [0; 12];
    read_at(0, &mut head)?;
    let mut offsets = Vec::new();
    if head.starts_with(b"ttcf") {
        let count = be32(&head[8..]);
        if count == 0 || count > MAX_COLLECTION_FACES {
            return None;
        }
        offsets.resize(count as usize * 4, 0);
        read_at(12, &mut offsets)?;
    } else if !is_sfnt(&head) {
        return None;
    }

    let mut records = Vec::new();
    // One-table SFNT header and directory, so preflight uses the same cmap selection as a loaded face.
    let mut font = b"\0\x01\0\0\0\x01\0\x10\0\0\0\0cmap\0\0\0\0\0\0\0\x1c\0\0\0\0".to_vec();
    let mut seen_offsets = std::collections::HashSet::new();
    let mut seen_cmaps = std::collections::HashSet::new();
    let mut mappings_left = MAX_MAPPINGS;
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for start in offsets.as_chunks::<4>().0.iter().map(|offset| be32(offset)).chain(offsets.is_empty().then_some(0)) {
        if !seen_offsets.insert(start) {
            continue;
        }
        read_at(u64::from(start), &mut head)?;
        if !is_sfnt(&head) {
            return None;
        }
        let tables = usize::from(u16::from_be_bytes([head[4], head[5]]));
        records.resize(tables * 16, 0);
        read_at(u64::from(start) + 12, &mut records)?;
        let record = records.as_chunks::<16>().0.iter().find(|r| r.starts_with(b"cmap"))?;
        let (offset, len) = (be32(&record[8..12]), be32(&record[12..]));
        if !seen_cmaps.insert((offset, len)) {
            continue;
        }
        if len as usize > MAX_CMAP_TABLE {
            return None;
        }
        font[24..28].copy_from_slice(&len.to_be_bytes());
        font.resize(28 + len as usize, 0);
        read_at(offset.into(), &mut font[28..])?;
        let cmap = skrifa::FontRef::new(&font).ok()?.charmap();
        if !cmap.has_map() {
            return None;
        }
        for (cp, _) in cmap.mappings() {
            mappings_left = mappings_left.checked_sub(1)?;
            if let Some((start, end)) = ranges.last_mut()
                && cp >= *start
                && cp <= end.saturating_add(1)
            {
                *end = (*end).max(cp);
                continue;
            }
            if ranges.len() == MAX_RANGES {
                return None;
            }
            ranges.push((cp, cp));
        }
    }
    ranges.sort_unstable();
    let mut used = 0;
    for i in 0..ranges.len() {
        let (start, end) = ranges[i];
        if used > 0 && start <= ranges[used - 1].1.saturating_add(1) {
            ranges[used - 1].1 = ranges[used - 1].1.max(end);
        } else {
            ranges[used] = (start, end);
            used += 1;
        }
    }
    ranges.truncate(used);
    Some(CodepointRanges(ranges.into_boxed_slice()))
}

/// Does face `index` of `data` carry colour glyph tables?
fn has_color_tables(data: &[u8], index: u32) -> bool {
    use skrifa::raw::types::Tag;
    let Ok(f) = skrifa::FontRef::from_index(data, index) else { return false };
    [b"COLR", b"CBDT", b"sbix", b"SVG "].iter().any(|t| f.table_data(Tag::new(t)).is_some())
}

/// Families tried (when installed) for characters the loaded fonts lack: CJK, symbols, emoji.
#[cfg(not(target_arch = "wasm32"))]
const SYSTEM_FALLBACKS: &[&str] = &[
    "Helvetica Neue",
    "Arial",
    "Segoe UI",
    "Noto Sans",
    "DejaVu Sans",
    "PingFang SC",
    "Hiragino Sans",
    "Hiragino Kaku Gothic ProN",
    "Apple SD Gothic Neo",
    "Heiti SC",
    "STHeiti",
    "Microsoft YaHei",
    "Yu Gothic",
    "Malgun Gothic",
    "Noto Sans CJK SC",
    "Noto Sans CJK JP",
    "Arial Unicode MS",
    "Apple Symbols",
    "Segoe UI Symbol",
    "Noto Sans Symbols",
    "Noto Sans Symbols2",
    "Noto Emoji",
    "Segoe UI Emoji",
    "Apple Color Emoji",
    "Noto Color Emoji",
];

static NEXT_ID: AtomicU32 = AtomicU32::new(1);
const OUTLINE_CACHE_MAX: usize = 50_000;
/// Most path elements one glyph outline may expand to. Composite and `VARC` glyphs can draw a
/// shared outline many times over; a glyph past this draws nothing rather than holding megabytes.
const MAX_OUTLINE_ELEMENTS: usize = 1 << 15;
/// Most path elements the outline cache holds across all glyphs (about 230 MB at most) before it
/// starts over: distinct glyph ids can each expand one dense outline.
const OUTLINE_CACHE_MAX_ELEMENTS: usize = 1 << 22;

/// Glyph outlines by (face, glyph), with the path elements they hold.
#[derive(Default)]
struct OutlineCache {
    paths: HashMap<(u32, u32), Arc<BezPath>>,
    elements: usize,
}

impl OutlineCache {
    fn get(&self, key: &(u32, u32)) -> Option<Arc<BezPath>> {
        self.paths.get(key).cloned()
    }

    fn insert(&mut self, key: (u32, u32), path: Arc<BezPath>) {
        let n = path.elements().len();
        if let Some(old) = self.paths.remove(&key) {
            self.elements = self.elements.saturating_sub(old.elements().len());
        }
        if self.paths.len() >= OUTLINE_CACHE_MAX || self.elements.saturating_add(n) > OUTLINE_CACHE_MAX_ELEMENTS {
            self.paths.clear();
            self.elements = 0;
        }
        self.paths.insert(key, path);
        self.elements = self.elements.saturating_add(n);
    }
}

fn name(font: &skrifa::FontRef<'_>, ids: &[StringId]) -> Option<String> {
    ids.iter().find_map(|id| font.localized_strings(*id).english_or_first().map(|s| s.to_string()).filter(|s| !s.is_empty()))
}

/// A face's family and style names (the default instance's style for a variable font).
fn face_names(f: &skrifa::FontRef<'_>) -> Option<(String, String)> {
    let family = name(f, &[StringId::TYPOGRAPHIC_FAMILY_NAME, StringId::FAMILY_NAME])?;
    let style = name(f, &[StringId::TYPOGRAPHIC_SUBFAMILY_NAME, StringId::SUBFAMILY_NAME]).unwrap_or_else(|| "Regular".into());
    Some((family, style))
}

/// A face's Windows (GDI) family and style (`name` IDs 1 and 2) when that family differs from the
/// typographic `family`.
fn legacy_names(f: &skrifa::FontRef<'_>, family: &str) -> Option<(String, String)> {
    let legacy = name(f, &[StringId::FAMILY_NAME])?;
    if legacy.eq_ignore_ascii_case(family) {
        return None;
    }
    Some((legacy, name(f, &[StringId::SUBFAMILY_NAME]).unwrap_or_else(|| "Regular".into())))
}

/// Limits per retained face, including names merged from duplicate files.
const MAX_NAME_CHARS: usize = 1024;
const MAX_FACE_ALIASES: usize = 128;

/// Localized family names are lookup aliases, not additional faces or menu entries.
fn localized_names(f: &skrifa::FontRef<'_>, id: StringId) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // A name table is untrusted: bound both record count and decoded string length.
    for s in f.localized_strings(id).take(64) {
        let s: String = s.chars().take(MAX_NAME_CHARS + 1).collect();
        if !s.is_empty() && s.chars().count() <= MAX_NAME_CHARS && !out.iter().any(|n| n.eq_ignore_ascii_case(&s)) {
            out.push(s);
        }
    }
    out
}

fn family_aliases(f: &skrifa::FontRef<'_>, family: &str) -> (Vec<String>, Vec<String>) {
    let mut aliases = localized_names(f, StringId::TYPOGRAPHIC_FAMILY_NAME);
    let windows = localized_names(f, StringId::FAMILY_NAME);
    if legacy_names(f, family).is_some() {
        (aliases, windows)
    } else {
        for name in windows {
            if !aliases.iter().any(|alias| alias.eq_ignore_ascii_case(&name)) {
                aliases.push(name);
            }
        }
        (aliases, Vec::new())
    }
}

/// The Windows family and style a variable font's named instance answers to. Windows lists each
/// instance other than Regular, Italic, Bold and Bold Italic as a family of its own, as the
/// family's static files name themselves: "Montserrat ExtraBold" / "Regular" for the ExtraBold
/// instance, "Montserrat ExtraBold" / "Italic" for ExtraBold Italic.
fn instance_legacy_names(family: &str, style: &str) -> Option<(String, String)> {
    if style.contains('{') {
        return None;
    }
    let weight: Vec<&str> = style.split_whitespace().filter(|w| !matches!(norm(w).as_str(), "italic" | "oblique")).collect();
    let weight = weight.join(" ");
    if matches!(norm(&weight).as_str(), "" | "regular" | "bold") {
        return None;
    }
    Some((format!("{family} {weight}"), if style_italic(style) { "Italic" } else { "Regular" }.into()))
}

/// One face found in a font file: index, family, style and (variable fonts) the named instance's
/// axis settings.
type Found = (u32, String, String, Vec<([u8; 4], f32)>);

/// Maximum number of faces we enumerate from a single font collection.
const MAX_COLLECTION_FACES: u32 = 256;
/// Maximum collection entries inspected while looking for distinct table directories.
const MAX_COLLECTION_ENTRIES_SCANNED: u32 = 16_384;
/// Maximum named instances read from a single face.
const MAX_NAMED_INSTANCES_PER_FACE: usize = 1024;
/// Maximum faces (named instances counted separately) enumerated from one font file, across all
/// of a collection's faces: the per-collection and per-face limits multiply, and each face found
/// is then built with its own shaper.
const MAX_ENUMERATED_FACES: usize = 4096;

fn distinct_face_indices(entries: impl IntoIterator<Item = (u32, u32)>) -> Vec<u32> {
    let mut offsets = std::collections::HashSet::new();
    let mut indices = Vec::with_capacity(MAX_COLLECTION_FACES as usize);
    for (index, offset) in entries.into_iter().take(MAX_COLLECTION_ENTRIES_SCANNED as usize) {
        if offsets.insert(offset) {
            indices.push(index);
            if indices.len() == MAX_COLLECTION_FACES as usize {
                break;
            }
        }
    }
    indices
}

fn capped_named_instance_count(count: usize) -> usize {
    count.min(MAX_NAMED_INSTANCES_PER_FACE)
}

/// Parse every face in `data` (a font file or collection); a variable font yields one face per
/// named instance (InDesign lists them as styles).
fn enumerate_faces(data: &[u8]) -> Vec<Found> {
    let indices = match FileRef::new(data) {
        Ok(FileRef::Font(_)) => vec![0],
        Ok(FileRef::Collection(c)) => {
            let entries = (0..c.len().min(MAX_COLLECTION_ENTRIES_SCANNED)).filter_map(|i| {
                let start = 12usize.checked_add((i as usize).checked_mul(4)?)?;
                let end = start.checked_add(4)?;
                let offset = u32::from_be_bytes(data.get(start..end)?.try_into().ok()?);
                Some((i, offset))
            });
            distinct_face_indices(entries)
        }
        Err(_) => Vec::new(),
    };
    let mut out = Vec::new();
    // Named instances read and plain faces kept, across the whole file.
    let mut budget = MAX_ENUMERATED_FACES;
    for i in indices {
        if budget == 0 {
            break;
        }
        let Ok(f) = skrifa::FontRef::from_index(data, i) else { continue };
        let Some((family, style)) = face_names(&f) else { continue };
        let axes = f.axes();
        let mut named = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let instances = f.named_instances();
        for ni in instances.iter().take(capped_named_instance_count(instances.len())) {
            let Some(left) = budget.checked_sub(1) else { break };
            budget = left;
            let Some(style) = name(&f, &[ni.subfamily_name_id()]) else { continue };
            if !seen.insert(style.to_ascii_lowercase()) {
                continue;
            }
            let coords: Vec<([u8; 4], f32)> = axes.iter().zip(ni.user_coords()).map(|(a, v)| (a.tag().to_be_bytes(), v)).collect();
            named.push((i, style, coords));
        }
        if named.is_empty() {
            budget = budget.saturating_sub(1);
            out.push((i, family, style, Vec::new()));
        } else {
            out.extend(named.into_iter().map(|(i, s, c)| (i, family.clone(), s, c)));
        }
    }
    out
}

/// The compiled-in last-resort face, for a database that somehow has no usable faces at all.
pub(crate) fn last_resort_face() -> Arc<FontFace> {
    static FACE: std::sync::OnceLock<Arc<FontFace>> = std::sync::OnceLock::new();
    FACE.get_or_init(|| {
        // The font is compiled in (`include_bytes!`), so parsing it can't depend on input; the
        // `last_resort_face_parses` test proves it on every run.
        #[allow(clippy::expect_used)]
        let face = make_face(FontBytes::Static(epaint_default_fonts::UBUNTU_LIGHT), 0, LAST_RESORT_FAMILY.into(), "Regular".into(), Vec::new())
            .expect("the compiled-in last-resort face parses");
        Arc::new(face)
    })
    .clone()
}

/// The share of a line above the baseline (`FontFace::line_split`): OS/2 `usWinAscent` over
/// `usWinAscent + usWinDescent`, else the ascent over ascent plus descent. Fonts whose Windows
/// extent is huge (Gabriola, Cambria Math: over 1.5 em) get 0.81, where PowerPoint puts their
/// baseline (observed).
fn line_split(f: &skrifa::FontRef, ascent: f64, descent: f64, upem: f64) -> f64 {
    use skrifa::raw::TableProvider;
    let (a, d) = match f.os2() {
        Ok(os2) if os2.us_win_ascent() > 0 => (os2.us_win_ascent() as f64, os2.us_win_descent() as f64),
        _ => (ascent, descent),
    };
    let total = a + d;
    if !total.is_finite() || total <= 0.0 || a < 0.0 || d < 0.0 {
        return 0.8;
    }
    if total > upem * 1.5 { 0.81 } else { (a / total).clamp(0.5, 1.0) }
}

fn make_face(bytes: FontBytes, index: u32, family: String, style: String, coords: Vec<([u8; 4], f32)>) -> Option<FontFace> {
    let data: &[u8] = match &bytes {
        FontBytes::Static(b) => b,
        FontBytes::Owned(v) => v,
    };
    let f = skrifa::FontRef::from_index(data, index).ok()?;
    let settings: Vec<(skrifa::Tag, f32)> = coords.iter().map(|(t, v)| (skrifa::Tag::new(t), *v)).collect();
    let location = if coords.is_empty() { Location::default() } else { f.axes().location(settings.iter().copied()) };
    let m = f.metrics(Size::unscaled(), &location);
    let a = f.attributes();
    let hb = harfrust::FontRef::from_index(data, index).ok()?;
    let shaper = harfrust::ShaperData::new(&hb);
    let instance = (!coords.is_empty())
        .then(|| harfrust::ShaperInstance::from_variations(&hb, settings.iter().map(|(t, v)| harfrust::Variation { tag: *t, value: *v })));
    let axis = |tag: &[u8; 4]| coords.iter().find(|(t, _)| t == tag).map(|(_, v)| *v);
    let weight = axis(b"wght").unwrap_or(if coords.is_empty() { a.weight.value() } else { style_weight(&style) });
    let italic = axis(b"ital")
        .map(|v| v >= 0.5)
        .or(axis(b"slnt").map(|v| v.abs() > 0.1))
        .unwrap_or(!matches!(a.style, skrifa::attribute::Style::Normal) || style_italic(&style));
    let legacy = if coords.is_empty() { legacy_names(&f, &family) } else { instance_legacy_names(&family, &style) };
    let (family_aliases, legacy_aliases) = family_aliases(&f, &family);
    // Raw ID 1 aliases describe the file's default Windows family, not named instances.
    let legacy_aliases = legacy
        .as_ref()
        .filter(|(_, style)| coords.is_empty() && style.chars().count() <= MAX_NAME_CHARS)
        .map(|(_, style)| legacy_aliases.into_iter().map(|name| (name, style.clone())).collect())
        .unwrap_or_default();
    Some(FontFace {
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        family,
        style,
        legacy,
        family_aliases: Arc::new(RwLock::new(family_aliases)),
        legacy_aliases: RwLock::new(legacy_aliases),
        weight,
        italic,
        upem: m.units_per_em.max(1) as f64,
        ascent: m.ascent as f64,
        descent: -(m.descent as f64),
        cap_height: m.cap_height.map(|v| v as f64).filter(|v| *v > 0.0).unwrap_or(m.ascent as f64 * 0.72),
        x_height: m.x_height.map(|v| v as f64).filter(|v| *v > 0.0).unwrap_or(m.ascent as f64 * 0.5),
        line_split: line_split(&f, m.ascent as f64, -(m.descent as f64), m.units_per_em.max(1) as f64),
        underline: underline_metrics(m.underline, m.units_per_em.max(1) as f64),
        strikeout: strikeout_metrics(m.strikeout, m.units_per_em.max(1) as f64),
        shaper,
        coords,
        location,
        instance,
        bytes,
        index,
        bmp: std::sync::OnceLock::new(),
        color: std::sync::OnceLock::new(),
    })
}

/// The underline's top edge below the baseline and its thickness, font units, from the `post`
/// table (its position is the top edge: Arial's -217/2048 is where PowerPoint's underline starts,
/// 10 px below the baseline at 96 pt); fonts without a usable one get 0.1 em and 0.05 em.
fn underline_metrics(d: Option<skrifa::metrics::Decoration>, upem: f64) -> (f64, f64) {
    match d {
        Some(d) if d.thickness > 0.0 && (d.thickness as f64) < upem * 0.3 && (d.offset as f64).abs() < upem * 0.5 => {
            (-(d.offset as f64), d.thickness as f64)
        }
        _ => (upem * 0.1, upem * 0.05),
    }
}

/// The strikethrough's top edge above the baseline and its thickness, font units, from OS/2 (its
/// position is the top edge: Arial's 530/2048 is where PowerPoint's strikethrough starts, 25 px
/// above the baseline at 96 pt); fonts without a usable one get 0.26 em and 0.05 em.
fn strikeout_metrics(d: Option<skrifa::metrics::Decoration>, upem: f64) -> (f64, f64) {
    match d {
        Some(d) if d.thickness > 0.0 && (d.thickness as f64) < upem * 0.3 && d.offset > 0.0 && (d.offset as f64) < upem => {
            (d.offset as f64, d.thickness as f64)
        }
        _ => (upem * 0.26, upem * 0.05),
    }
}

/// The named style part of a style with axis settings (`Bold {wght:650}` → `Bold`).
pub fn base_style(style: &str) -> &str {
    style.split('{').next().unwrap_or(style).trim()
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Weight implied by a style name.
fn style_weight(style: &str) -> f32 {
    let s = norm(style);
    const TABLE: &[(&str, f32)] = &[
        ("extralight", 200.0),
        ("ultralight", 200.0),
        ("semibold", 600.0),
        ("demibold", 600.0),
        ("extrabold", 800.0),
        ("ultrabold", 800.0),
        ("hairline", 100.0),
        ("thin", 100.0),
        ("light", 300.0),
        ("medium", 500.0),
        ("bold", 700.0),
        ("black", 900.0),
        ("heavy", 900.0),
    ];
    TABLE.iter().find(|(k, _)| s.contains(k)).map(|(_, w)| *w).unwrap_or(400.0)
}

fn style_italic(style: &str) -> bool {
    let s = norm(style);
    s.contains("italic") || s.contains("oblique") || s == "it"
}

impl FontDb {
    /// An isolated database of bundled fonts and fonts discovered only in `font_dirs`.
    /// Neither platform services nor the process catalogue contribute fixture fonts.
    pub fn with_font_dirs(font_dirs: Vec<std::path::PathBuf>) -> Self {
        let catalog = Arc::new(Catalog::new(FontEnv { os: Os::None, ..FontEnv::default() }).with_font_service(false));
        catalog.set_app_dirs(font_dirs.clone());
        catalog.set_confined_dirs(font_dirs);
        Self::with_catalog(catalog, CatalogScope::Isolated)
    }

    fn with_catalog(catalog: Arc<Catalog>, scope: CatalogScope) -> Self {
        let mut faces = Vec::new();
        for data in bundled() {
            // Registration also makes the bundled faces available to the browser's picker.
            let _ = catalog.add_bytes(data.to_vec(), Source::Bundled, &Limits::default());
            for (i, family, style, coords) in enumerate_faces(data) {
                if let Some(f) = make_face(FontBytes::Static(data), i, family, style, coords) {
                    faces.push(Arc::new(f));
                }
            }
        }
        Self {
            faces: RwLock::new(faces),
            outlines: Mutex::new(OutlineCache::default()),
            catalog,
            scope,
            loaded_families: Mutex::new((0, std::collections::HashSet::new())),
            #[cfg(not(target_arch = "wasm32"))]
            catalog_aliases: catalog_aliases::CatalogAliases::default(),
            #[cfg(not(target_arch = "wasm32"))]
            sys: Mutex::new(SysFallback { enabled: true, ..Default::default() }),
            #[cfg(not(target_arch = "wasm32"))]
            coverage: Mutex::new(CoverageIndex::default()),
            #[cfg(not(target_arch = "wasm32"))]
            loading: Mutex::new(()),
        }
    }

    /// Enable or disable the lazy system-font fallback for characters the loaded fonts lack
    /// (native only; on by default).
    pub fn set_system_fallback(&self, on: bool) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.sys.lock().unwrap_or_else(std::sync::PoisonError::into_inner).enabled = on;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = on;
    }

    /// Whether automatic system-font lookups (fallback by character, symbol and script families)
    /// may touch installed fonts. Lookups of a family the document or host names are not gated.
    pub(crate) fn system_fallback_enabled(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.sys.lock().unwrap_or_else(std::sync::PoisonError::into_inner).enabled
        }
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// The document adapter over the same process catalogue used by the font picker.
    pub fn global() -> &'static FontDb {
        static DB: std::sync::OnceLock<FontDb> = std::sync::OnceLock::new();
        DB.get_or_init(|| FontDb::with_catalog(Catalog::global().clone(), CatalogScope::Process))
    }

    pub(crate) fn read_faces(&self) -> std::sync::RwLockReadGuard<'_, Vec<Arc<FontFace>>> {
        self.faces.read().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Family names available (loaded plus cataloged system fonts), sorted and deduplicated.
    pub fn families(&self) -> Vec<String> {
        let mut v: Vec<String> = self.read_faces().iter().map(|f| f.family.clone()).collect();
        v.extend(self.catalog.families().iter().cloned());
        v.sort_by_key(|a| a.to_lowercase());
        v.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        v
    }

    /// Style names available for `family` (Regular first, then by weight).
    pub fn styles(&self, family: &str) -> Vec<String> {
        // Resolve the same installed faces as a document does before selecting the name tier.
        self.prepare_family(family);
        let catalog_family = self.catalog.family(family);
        let faces = self.read_faces();
        let exact = faces.iter().any(|f| f.family.eq_ignore_ascii_case(family));
        let mut v: Vec<(bool, f32, String)> = faces
            .iter()
            .filter(|f| (if exact { f.family.eq_ignore_ascii_case(family) } else { f.matches_family(family) }) && !f.style.contains('{'))
            .map(|f| (f.italic, f.weight, f.style.clone()))
            .collect();
        if !exact && v.is_empty() {
            if let Some(canonical) = catalog_family {
                v.extend(
                    faces
                        .iter()
                        .filter(|f| f.family.eq_ignore_ascii_case(&canonical) && !f.style.contains('{'))
                        .map(|f| (f.italic, f.weight, f.style.clone())),
                );
            } else {
                let key = norm(family);
                for face in faces.iter().filter(|f| !f.style.contains('{')) {
                    let aliases = face.legacy_aliases.read().unwrap_or_else(std::sync::PoisonError::into_inner);
                    for (name, style) in face.legacy.iter().chain(aliases.iter()) {
                        if norm(name) == key && !v.iter().any(|(_, _, s)| s.eq_ignore_ascii_case(style)) {
                            v.push((style_italic(style), style_weight(style), style.clone()));
                        }
                    }
                }
            }
        }
        v.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        v.dedup_by(|a, b| a.2 == b.2);
        v.into_iter().map(|t| t.2).collect()
    }

    /// Add a user font (TTF/OTF/TTC bytes). Returns the number of faces added (0 if unparseable or
    /// every face was already present).
    pub fn add_font(&self, bytes: Vec<u8>) -> usize {
        let added = self.add_fonts(vec![bytes.clone()]);
        if added > 0 {
            let _ = self.catalog.add_bytes(bytes, Source::User, &Limits::default());
        }
        added
    }

    /// Add font files together: lookups see all of their faces or none, never part of a family.
    /// Returns the number of faces added.
    fn add_fonts(&self, files: Vec<Vec<u8>>) -> usize {
        let mut new = Vec::new();
        for bytes in files {
            let data: Arc<[u8]> = bytes.into();
            for (i, family, style, coords) in enumerate_faces(&data) {
                if let Some(f) = make_face(FontBytes::Owned(data.clone()), i, family, style, coords) {
                    new.push(Arc::new(f));
                }
            }
        }
        let mut faces = self.faces.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        new.into_iter().map(|f| usize::from(Self::retain_face(&mut faces, f))).sum()
    }

    fn retain_face(faces: &mut Vec<Arc<FontFace>>, face: Arc<FontFace>) -> bool {
        if let Some(retained) = faces.iter().find(|f| f.family.eq_ignore_ascii_case(&face.family) && f.style.eq_ignore_ascii_case(&face.style)) {
            retained.merge_aliases(&face);
            return false;
        }
        faces.push(face);
        true
    }

    /// Starts the catalogue's shared background discovery.
    pub fn scan_in_background(&'static self) {
        self.catalog.scan_in_background();
    }

    /// Refresh the shared discovery lifecycle, or only this database's isolated catalogue.
    /// Font data is loaded when a catalogued family is first resolved.
    /// Returns the number of faces cataloged.
    pub fn load_system_fonts(&self) -> usize {
        let count = match self.scope {
            CatalogScope::Process => {
                craft::font_catalog::app::rescan_now();
                self.catalog.faces().len()
            }
            CatalogScope::Isolated => self.catalog.rescan(),
        };
        self.invalidate_catalog();
        count
    }

    /// Invalidates derived family lookups and coverage misses after catalogue changes.
    pub fn invalidate_catalog(&self) {
        *self.loaded_families.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
            (self.catalog.generation(), std::collections::HashSet::new());
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut coverage = self.coverage.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            coverage.files.clear();
            self.refresh_misses(true);
        }
    }

    /// Load the faces of an installed family. A Windows family selects only its own styles.
    fn load_cataloged(&self, family: &str) {
        if let Some(canonical) = self.catalog.family(family) {
            if !canonical.eq_ignore_ascii_case(family) && self.read_faces().iter().any(|f| f.family.eq_ignore_ascii_case(family)) {
                return;
            }
            for face in self.catalog.load_family(&canonical).iter() {
                self.add_catalog_face_with_versions(&face.info, &face.data);
            }
            return;
        }
        let legacy = self.legacy_faces(family);
        if !legacy.is_empty() {
            for info in legacy {
                self.load_catalog_face(&info);
            }
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Several versions may advertise the same alias. Merge each version only once.
            let mut loaded = Vec::new();
            for info in self.catalog_aliases.matching(&self.catalog, family) {
                if !loaded.contains(info.as_ref()) {
                    loaded.extend(self.load_catalog_face(&info));
                }
            }
        }
    }

    fn load_catalog_face(&self, info: &FaceInfo) -> Vec<FaceInfo> {
        let Ok(data) = self.catalog.load(info) else { return Vec::new() };
        self.add_catalog_face_with_versions(info, &data)
    }

    fn add_catalog_face_with_versions(&self, info: &FaceInfo, data: &FontData) -> Vec<FaceInfo> {
        // Keep the face selected by the lookup, then merge aliases from its other versions.
        self.add_catalog_face(info, data);
        let mut versions = self.catalog.versions(info);
        versions.retain(|version| {
            let already_loaded = if info.path.is_some() {
                version.path == info.path && version.index == info.index
            } else {
                // FaceInfo equality includes the catalog's private ID for an in-memory blob.
                version == info
            };
            if already_loaded {
                return true;
            }
            let Ok(data) = self.catalog.load(version) else { return false };
            self.add_catalog_face(version, &data);
            true
        });
        versions
    }

    fn add_catalog_face(&self, info: &FaceInfo, data: &FontData) {
        let Some(face) =
            make_face(FontBytes::Owned(data.bytes.clone()), data.index, info.family.clone(), info.style.clone(), info.variations.clone())
        else {
            return;
        };
        let mut faces = self.faces.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::retain_face(&mut faces, Arc::new(face));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn refresh_misses(&self, force: bool) -> u64 {
        let mut sys = self.sys.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let generation = self.catalog.generation();
        if force || sys.generation != generation {
            sys.generation = generation;
            sys.misses.clear();
            sys.plain_misses.clear();
            sys.color_misses.clear();
            sys.tried.clear();
        }
        generation
    }

    /// Resolve a family + style to a face, falling back to the closest style of the family, then to
    /// an open substitute ([`substitutes`]), then to Inter. Installed system fonts are found by name
    /// whatever ran before.
    pub fn face(&self, family: &str, style: &str) -> Arc<FontFace> {
        if let Some(f) = self.try_family(family, style) {
            return f;
        }
        for sub in substitutes(family) {
            if let Some(f) = self.try_family(sub, style) {
                return f;
            }
        }
        for sub in [FALLBACK_FAMILY, "Helvetica Neue", "Arial", "Liberation Sans", "DejaVu Sans", "Segoe UI"] {
            if let Some(f) = self.try_family(sub, style) {
                return f;
            }
        }
        self.find(LAST_RESORT_FAMILY, "Regular")
            .or_else(|| self.find(FALLBACK_FAMILY, "Regular"))
            .or_else(|| self.read_faces().first().cloned())
            .unwrap_or_else(last_resort_face)
    }

    /// The face a document's text in `family` is drawn with, as PowerPoint draws it: the family
    /// when it is installed or bundled, or a metric-compatible stand-in (Carlito for Calibri,
    /// Liberation Sans for Arial…), or the family PowerPoint maps it to (Liberation Sans as Arial,
    /// see `office_twin`); any other missing family is drawn in Calibri (or Carlito).
    /// Monospaced families keep a monospaced substitute instead of falling back to Calibri.
    /// DeckCraft's own default family keeps [`FontDb::face`]'s fallbacks.
    pub fn document_face(&self, family: &str, style: &str) -> Arc<FontFace> {
        if family.eq_ignore_ascii_case(FALLBACK_FAMILY) || has_metric_twin(family) || is_office_cloud_font(family) || self.has_family(family) {
            return self.face(family, style);
        }
        if let Some(twin) = office_twin(family) {
            return self.face(twin, style);
        }
        if is_monospace_family(family) {
            return self.face(family, style);
        }
        self.face(MISSING_FONT_FAMILY, style)
    }

    fn prepare_family(&self, family: &str) {
        // Every installed file of the family first, so the best style is among the candidates. The
        // lock is held while the files load, so another thread looking up the family waits for
        // them rather than finding none and falling back to another family.
        let mut loaded = self.loaded_families.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // Snapshot discovery before recording its generation, including the first lazy scan.
        let _ = self.catalog.families();
        let generation = self.catalog.generation();
        if loaded.0 != generation {
            *loaded = (generation, std::collections::HashSet::new());
        }
        if loaded.1.insert(family.to_lowercase()) {
            self.load_cataloged(family);
        }
    }

    fn try_family(&self, family: &str, style: &str) -> Option<Arc<FontFace>> {
        self.prepare_family(family);
        self.find(family, style).or_else(|| {
            let (info, _) = self.catalog.resolve(family, base_style(style))?;
            if !info.family.eq_ignore_ascii_case(family) && self.read_faces().iter().any(|f| f.family.eq_ignore_ascii_case(family)) {
                return None;
            }
            self.load_catalog_face(&info);
            self.find(family, style).or_else(|| self.find(&info.family, if style.contains('{') { style } else { &info.style }))
        })
    }

    /// Is `family` available (loaded, or installed on the system)?
    pub fn has_family(&self, family: &str) -> bool {
        if self.is_loaded(family) || self.catalog.family(family).is_some() || !self.legacy_faces(family).is_empty() {
            return true;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !self.catalog_aliases.matching(&self.catalog, family).is_empty() {
            return true;
        }
        false
    }

    /// The cataloged faces whose Windows family is `family` ("Segoe UI Semibold"): the catalogue
    /// lists them under their typographic family only.
    fn legacy_faces(&self, family: &str) -> Vec<FaceInfo> {
        let key = norm(family);
        self.catalog.faces().iter().filter(|f| f.legacy_family.as_deref().is_some_and(|lf| norm(lf) == key)).cloned().collect()
    }

    pub(crate) fn is_loaded(&self, family: &str) -> bool {
        self.read_faces().iter().any(|f| f.matches_family(family) || f.matches_legacy(family))
    }

    /// The script cascade only tries faces in the named canonical family.
    pub(crate) fn has_script_fallback_family(&self, family: &str) -> bool {
        self.read_faces().iter().any(|f| f.family.eq_ignore_ascii_case(family))
            || (self.system_fallback_enabled() && self.catalog.family(family).is_some_and(|name| name.eq_ignore_ascii_case(family)))
    }

    /// System fallback priorities refer to canonical or Windows family names.
    #[cfg(not(target_arch = "wasm32"))]
    fn is_system_family_loaded(&self, family: &str) -> bool {
        self.read_faces()
            .iter()
            .any(|f| f.family.eq_ignore_ascii_case(family) || f.legacy.as_ref().is_some_and(|(name, _)| name.eq_ignore_ascii_case(family)))
    }

    /// A variable font's axes: (tag, name, min, default, max), empty for static fonts.
    pub fn axes(&self, family: &str, style: &str) -> Vec<(String, String, f32, f32, f32)> {
        let face = self.face(family, base_style(style));
        let Some(f) = face.skrifa() else { return vec![] };
        f.axes()
            .iter()
            .map(|a| {
                let tag = String::from_utf8_lossy(&a.tag().to_be_bytes()).to_string();
                let name = f.localized_strings(a.name_id()).english_or_first().map(|s| s.to_string()).unwrap_or_else(|| tag.clone());
                (tag, name, a.min_value(), a.default_value(), a.max_value())
            })
            .collect()
    }

    /// `Style {wght:650,wdth:90}`: the named style's font at those axis values, made on first use.
    fn instance(&self, family: &str, style: &str) -> Option<Arc<FontFace>> {
        let open = style.find('{')?;
        let base = self.find(family, style[..open].trim())?;
        let Some(font) = base.skrifa().filter(|f| !f.axes().is_empty()) else { return Some(base) };
        let axis_tags: Vec<[u8; 4]> = font.axes().iter().map(|a| a.tag().to_be_bytes()).collect();
        let mut coords = base.coords.clone();
        for kv in style[open + 1..].trim_end_matches('}').split(',') {
            let (k, v) = kv.split_once(':')?;
            let k = k.trim().as_bytes();
            let v: f32 = v.trim().parse().ok()?;
            if k.len() != 4 {
                return None;
            }
            let tag = [k[0], k[1], k[2], k[3]];
            // A tag the font has no axis for changes nothing; keeping it would grow the list with
            // every distinct tag in the style text.
            if !axis_tags.contains(&tag) {
                continue;
            }
            match coords.iter_mut().find(|(t, _)| *t == tag) {
                Some(c) => c.1 = v,
                None => coords.push((tag, v)),
            }
        }
        let mut f = make_face(base.bytes.clone(), base.index, base.family.clone(), style.to_string(), coords)?;
        f.family_aliases = base.family_aliases.clone();
        let f = Arc::new(f);
        self.faces.write().unwrap_or_else(std::sync::PoisonError::into_inner).push(f.clone());
        Some(f)
    }

    pub(crate) fn find(&self, family: &str, style: &str) -> Option<Arc<FontFace>> {
        let faces = self.read_faces();
        // Choose the family before ranking styles or reusing variable instances: another
        // family's localized name must never shadow an exact canonical family name.
        let mut cands: Vec<&Arc<FontFace>> = faces.iter().filter(|f| f.family.eq_ignore_ascii_case(family)).collect();
        if cands.is_empty() {
            cands = faces.iter().filter(|f| f.matches_family(family)).collect();
        }
        if style.contains('{') {
            if let Some(f) = cands.iter().find(|f| f.style == style) {
                return Some((*f).clone());
            }
            drop(cands);
            drop(faces);
            return self.instance(family, style);
        }
        let ns = norm(style);
        if cands.is_empty() {
            // A Windows family name ("Segoe UI Semibold", "Arial Black"): its faces, matched by
            // their Windows style ("Regular", "Bold"…).
            cands = faces.iter().filter(|f| f.matches_legacy(family)).collect();
            if let Some(f) = cands.iter().find(|f| f.matches_legacy_style(family, &ns)) {
                return Some((*f).clone());
            }
            // Bold of a family that is itself a weight (Semibold, Light): the face, made bolder
            // by the caller, as Windows does, rather than a face of another weight.
            if let Some(f) = cands.iter().find(|f| f.matches_legacy_style(family, if style_italic(style) { "italic" } else { "regular" })) {
                return Some((*f).clone());
            }
        }
        if cands.is_empty() {
            return None;
        }
        if let Some(f) = cands.iter().find(|f| norm(&f.style) == ns) {
            return Some((*f).clone());
        }
        let (tw, ti) = (style_weight(style), style_italic(style));
        cands
            .iter()
            .min_by(|a, b| {
                let sa = (a.weight - tw).abs() + if a.italic != ti { 1000.0 } else { 0.0 };
                let sb = (b.weight - tw).abs() + if b.italic != ti { 1000.0 } else { 0.0 };
                sa.total_cmp(&sb)
            })
            .map(|f| (*f).clone())
    }

    /// First face (fallback family first, then load order) that covers `c`; on native, system
    /// fonts are cataloged and loaded lazily the first time no loaded face covers a character.
    pub fn fallback_for(&self, c: char, exclude: u32) -> Option<Arc<FontFace>> {
        if let Some(f) = self.loaded_fallback(c, exclude) {
            return Some(f);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.system_fallback(c) {
            return self.loaded_fallback(c, exclude);
        }
        None
    }

    /// A covering fallback accepted by the caller (for example, an interface that cannot use
    /// colour or very large faces). Rejected faces do not stop the search for another face.
    /// A policy-specific miss is not stored as a general document-font miss.
    pub fn fallback_for_filtered(&self, c: char, exclude: u32, accept: impl Fn(&FontFace) -> bool) -> Option<Arc<FontFace>> {
        if let Some(f) = self.loaded_fallback_filtered(c, exclude, &accept) {
            return Some(f);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.system_fallback_filtered(c, &|f| f.id != exclude && accept(f), false) {
            return self.loaded_fallback_filtered(c, exclude, &accept);
        }
        None
    }

    fn loaded_fallback(&self, c: char, exclude: u32) -> Option<Arc<FontFace>> {
        self.loaded_fallback_filtered(c, exclude, &|_| true)
    }

    fn loaded_fallback_filtered(&self, c: char, exclude: u32, accept: &impl Fn(&FontFace) -> bool) -> Option<Arc<FontFace>> {
        let faces = self.read_faces();
        let mut order: Vec<&Arc<FontFace>> = faces.iter().filter(|f| f.id != exclude).collect();
        order.sort_by_key(|f| (!f.family.eq_ignore_ascii_case(FALLBACK_FAMILY), f.italic, (f.weight - 400.0).abs() as i32));
        order.into_iter().find(|f| f.covers(c) && accept(f)).cloned()
    }

    /// Load a system font covering `c` (preferred fallback families first, then any cataloged
    /// file under 40 MB). Returns true if one was loaded. Misses are remembered.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn system_fallback(&self, c: char) -> bool {
        self.system_fallback_filtered(c, &|_| true, true)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn system_fallback_filtered(&self, c: char, accept: &impl Fn(&FontFace) -> bool, remember_miss: bool) -> bool {
        if c.is_control() || c.is_whitespace() {
            return false;
        }
        let _ = self.catalog.families();
        self.refresh_misses(false);
        let seen = self.read_faces().len();
        {
            let sys = self.sys.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if !sys.enabled || sys.misses.contains(&c) {
                return false;
            }
        }
        let covered = |db: &FontDb| db.read_faces().iter().any(|f| f.covers(c) && accept(f));
        let _loading = self.loading.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let generation = self.refresh_misses(false);
        // Another thread may have loaded a face for `c` (faces are only ever added), or found
        // there is none, while this one waited.
        if self.read_faces().len() != seen && covered(self) {
            return true;
        }
        if self.sys.lock().unwrap_or_else(std::sync::PoisonError::into_inner).misses.contains(&c) {
            return false;
        }
        let cataloged = self.catalog.families();
        let faces = self.catalog.faces();
        for &fam in SYSTEM_FALLBACKS {
            if self.is_system_family_loaded(fam) || !cataloged.iter().any(|f| f.eq_ignore_ascii_case(fam)) {
                continue;
            }
            if self.sys.lock().unwrap_or_else(std::sync::PoisonError::into_inner).tried.contains(fam) {
                continue;
            }
            // A negative from a snapshot superseded during preflight is not safe to use.
            let may_cover = self.coverage.lock().unwrap_or_else(std::sync::PoisonError::into_inner).family_may_cover(generation, &faces, fam, c);
            if !may_cover && self.catalog.generation() == generation {
                continue;
            }
            self.load_cataloged(fam);
            let mut sys = self.sys.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if sys.generation == generation && self.catalog.generation() == generation {
                sys.tried.insert(fam);
            }
            drop(sys);
            if covered(self) {
                return true;
            }
        }
        if self.load_covering(c, 40 << 20, accept) {
            return true;
        }
        if remember_miss {
            let mut sys = self.sys.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if sys.generation == generation && self.catalog.generation() == generation {
                sys.misses.insert(c);
            }
        }
        false
    }

    /// A loaded colour face drawing all of `cluster`, loading an installed colour font that covers
    /// `key` if none is loaded yet. Misses are remembered.
    pub(crate) fn color_face_for(&self, key: char, cluster: &[char]) -> Option<Arc<FontFace>> {
        let pick = |db: &FontDb| {
            let faces = db.read_faces();
            let mut v: Vec<&Arc<FontFace>> = faces.iter().filter(|f| crate::covers_cluster(f, cluster) && f.is_color()).collect();
            v.sort_by_key(|f| (f.italic, (f.weight - 400.0).abs() as i32));
            v.first().map(|f| (*f).clone())
        };
        if let Some(f) = pick(self) {
            return Some(f);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.system_color_fallback(key) {
            return pick(self);
        }
        let _ = key;
        None
    }

    /// A loaded plain (not colour) face drawing all of `cluster`, loading an installed plain font
    /// that covers `key` if none is loaded yet. Misses are remembered.
    pub(crate) fn plain_face_for(&self, key: char, cluster: &[char]) -> Option<Arc<FontFace>> {
        // Symbol fonts first (PowerPoint draws ⚠ ♥ ⬆ from the system's symbol font), then the
        // usual fallback families in order, then any other.
        let rank = |f: &FontFace| {
            if f.family.contains("Symbol") {
                return 0;
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(i) = SYSTEM_FALLBACKS.iter().position(|s| s.eq_ignore_ascii_case(&f.family)) {
                return i + 1;
            }
            1000
        };
        let pick = |db: &FontDb| {
            let faces = db.read_faces();
            let mut v: Vec<&Arc<FontFace>> = faces.iter().filter(|f| !f.is_color() && crate::covers_cluster(f, cluster)).collect();
            v.sort_by_key(|f| (rank(f), f.italic, (f.weight - 400.0).abs() as i32));
            v.first().map(|f| (*f).clone())
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            let cataloged = if self.system_fallback_enabled() { self.catalog.families().to_vec() } else { Vec::new() };
            for fam in SYSTEM_FALLBACKS.iter().filter(|f| f.contains("Symbol")) {
                if !self.is_system_family_loaded(fam) && cataloged.iter().any(|f| f.eq_ignore_ascii_case(fam)) {
                    self.load_cataloged(fam);
                }
            }
        }
        if let Some(f) = pick(self) {
            return Some(f);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.system_plain_fallback(key) {
            return pick(self);
        }
        let _ = key;
        None
    }

    /// Load an installed font without colour tables covering `c`. True if one was loaded.
    #[cfg(not(target_arch = "wasm32"))]
    fn system_plain_fallback(&self, c: char) -> bool {
        if c.is_control() || c.is_whitespace() {
            return false;
        }
        let _ = self.catalog.families();
        self.refresh_misses(false);
        {
            let sys = self.sys.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if !sys.enabled || sys.plain_misses.contains(&c) {
                return false;
            }
        }
        if self.load_covering(c, 40 << 20, &|f| !f.is_color()) {
            return true;
        }
        self.sys.lock().unwrap_or_else(std::sync::PoisonError::into_inner).plain_misses.insert(c);
        false
    }

    /// Load an installed colour font covering `c`. True if one was loaded.
    #[cfg(not(target_arch = "wasm32"))]
    fn system_color_fallback(&self, c: char) -> bool {
        if c.is_control() || c.is_whitespace() {
            return false;
        }
        let _ = self.catalog.families();
        self.refresh_misses(false);
        {
            let sys = self.sys.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if !sys.enabled || sys.color_misses.contains(&c) {
                return false;
            }
        }
        if self.load_covering(c, 64 << 20, &FontFace::is_color) {
            return true;
        }
        self.sys.lock().unwrap_or_else(std::sync::PoisonError::into_inner).color_misses.insert(c);
        false
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load_covering(&self, c: char, max_bytes: u64, accept: &impl Fn(&FontFace) -> bool) -> bool {
        let faces = self.catalog.faces();
        let mut candidates: Vec<_> = faces.iter().collect();
        candidates.sort_by(|a, b| a.path.cmp(&b.path).then(a.index.cmp(&b.index)));
        // Keep one file alive between adjacent faces so the catalogue's weak byte cache shares
        // a collection or variable font's data instead of reading it once per named instance.
        let mut previous_bytes = None;
        for info in candidates {
            if info.file_bytes.is_some_and(|size| size > max_bytes) {
                continue;
            }
            let Ok(data) = self.catalog.load(info) else { continue };
            let _ = previous_bytes.replace(data.bytes.clone());
            if !skrifa::FontRef::from_index(&data.bytes, data.index).is_ok_and(|font| font.charmap().map(c).is_some()) {
                continue;
            }
            self.add_catalog_face(info, &data);
            if self.read_faces().iter().any(|face| face.covers(c) && accept(face)) {
                return true;
            }
        }
        false
    }

    /// Glyph outline in font units, y-down (flipped), cached per (face, glyph).
    pub fn outline(&self, face: &FontFace, gid: u32) -> Arc<BezPath> {
        let key = (face.id, gid);
        if let Some(p) = self.outlines.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&key) {
            return p;
        }
        let mut pen = FlipPen::new(MAX_OUTLINE_ELEMENTS);
        if let Some(f) = face.skrifa()
            && let Some(g) = f.outline_glyphs().get(GlyphId::new(gid))
        {
            let _ = g.draw(DrawSettings::unhinted(Size::unscaled(), face.location()), &mut pen);
        }
        let p = Arc::new(pen.finish());
        self.outlines.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(key, p.clone());
        p
    }
}

/// Collects a glyph outline, y flipped, up to `limit` path elements. Past the limit it ignores
/// what follows and [`FlipPen::finish`] gives an empty path: a cut-off outline would fill wrongly.
struct FlipPen {
    path: BezPath,
    limit: usize,
    over: bool,
}

impl FlipPen {
    fn new(limit: usize) -> Self {
        FlipPen { path: BezPath::new(), limit, over: false }
    }

    /// Room for one more element?
    fn room(&mut self) -> bool {
        if !self.over && self.path.elements().len() >= self.limit {
            self.over = true;
            self.path = BezPath::new();
        }
        !self.over
    }

    fn finish(self) -> BezPath {
        if self.over { BezPath::new() } else { self.path }
    }
}

impl OutlinePen for FlipPen {
    fn move_to(&mut self, x: f32, y: f32) {
        if self.room() {
            self.path.move_to((x as f64, -y as f64));
        }
    }
    fn line_to(&mut self, x: f32, y: f32) {
        if self.room() {
            self.path.line_to((x as f64, -y as f64));
        }
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        if self.room() {
            self.path.quad_to((cx0 as f64, -cy0 as f64), (x as f64, -y as f64));
        }
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        if self.room() {
            self.path.curve_to((cx0 as f64, -cy0 as f64), (cx1 as f64, -cy1 as f64), (x as f64, -y as f64));
        }
    }
    fn close(&mut self) {
        if self.room() {
            self.path.close_path();
        }
    }
}

#[cfg(test)]
mod alias_tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn catalog_duplicate_sorted_before_the_loaded_face_contributes_its_alias() {
        let dir = tempfile::tempdir().unwrap();
        let family = "DeckCraft Duplicate After Rescan";
        let primary = dir.path().join("z-primary.ttf");
        let duplicate = dir.path().join("a-duplicate.ttf");
        let font = |alias, metrics| crate::test_font::font(family, "Regular", 400, &[alias], metrics, false);
        std::fs::write(&primary, font("Primary Localized Name", (900, 100))).unwrap();
        let db = FontDb::with_font_dirs(vec![dir.path().into()]);
        let initial = db.catalog.load_family(family);
        let loaded = &initial[0];
        assert_eq!(loaded.info.path.as_deref(), Some(primary.as_path()));

        // A rescan can change the catalogue's preferred version after load_family returns.
        std::fs::write(&duplicate, font("Earlier Localized Name", (800, 200))).unwrap();
        db.catalog.rescan();
        let versions = db.catalog.versions(&loaded.info);
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].path.as_deref(), Some(duplicate.as_path()));
        assert_eq!(versions[1].path.as_deref(), Some(primary.as_path()));

        db.add_catalog_face_with_versions(&loaded.info, &loaded.data);
        let faces = db.read_faces();
        let face = faces.iter().find(|face| face.family == family).unwrap();
        assert!(face.has_family_name("Earlier Localized Name"));
        assert!(face.has_family_name("Primary Localized Name"));
        assert_eq!(face.data(), &*loaded.data.bytes);
    }

    #[test]
    fn duplicate_aliases_stay_bounded_and_case_insensitive() {
        let db = FontDb::with_font_dirs(Vec::new());
        let font = |alias: &str| crate::test_font::font("DeckCraft Bounded", "Semibold", 600, &[alias], (900, 100), false);
        assert_eq!(db.add_font(font("First Alias")), 1);
        let face = db.face("DeckCraft Bounded", "Semibold");
        let initial = face.family_aliases.read().unwrap().len();
        assert_eq!(db.add_font(font("first alias")), 0);
        assert_eq!(face.family_aliases.read().unwrap().len(), initial);
        let oversized = "X".repeat(MAX_NAME_CHARS + 1);
        assert_eq!(db.add_font(font(&oversized)), 0);
        assert!(!face.has_family_name(&oversized));
        for i in 0..MAX_FACE_ALIASES + 10 {
            assert_eq!(db.add_font(font(&format!("Alias {i}"))), 0);
        }
        assert_eq!(face.family_aliases.read().unwrap().len(), MAX_FACE_ALIASES);
        assert_eq!(face.legacy_aliases.read().unwrap().len(), MAX_FACE_ALIASES);
        assert!(face.has_family_name("First Alias"));
        assert!(face.has_family_name("First Alias Semibold"));
        assert_eq!(db.read_faces().iter().filter(|f| f.family == "DeckCraft Bounded").count(), 1);
    }
}

#[cfg(test)]
mod font_dir_tests {
    use super::*;

    #[cfg(unix)]
    fn assert_fixture_discovered_after_rescan(env: FontEnv, directory: &std::path::Path) {
        let catalog = Arc::new(Catalog::new(env.clone()).with_font_service(false));
        catalog.set_confined_dirs(vec![env.root]);
        let db = FontDb::with_catalog(catalog.clone(), CatalogScope::Isolated);
        assert!(!db.has_family("DeckCraft Legacy"));
        let missing = db.face("DeckCraft Legacy", "Regular");
        std::fs::create_dir_all(directory).unwrap();
        let file = directory.join("regular.ttf");
        std::fs::write(&file, include_bytes!("../tests/fixtures/legacy-regular.ttf")).unwrap();
        db.load_system_fonts();
        let (info, _) = catalog.resolve("DeckCraft Legacy", "Regular").unwrap();
        assert!(db.families().contains(&info.family));
        let face = db.face(&info.family, &info.style);
        assert_ne!(face.family, missing.family);
        assert_eq!(face.family, info.family);
        assert_eq!(face.style, info.style);
        assert!(face.covers('A'));
        assert!(!db.outline(&face, face.glyph_for('A')).elements().is_empty());
        let loaded = db.read_faces().len();
        db.load_system_fonts();
        assert_eq!(db.face(&info.family, &info.style).id(), face.id());
        assert_eq!(db.read_faces().len(), loaded);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn user_font_registration_is_shared_with_the_adapter_catalogue_and_is_idempotent() {
        let catalog = Arc::new(Catalog::new(FontEnv { os: Os::None, ..FontEnv::default() }).with_font_service(false));
        let db = FontDb::with_catalog(catalog.clone(), CatalogScope::Isolated);
        let bytes = include_bytes!("../tests/fixtures/legacy-semibold.ttf");
        assert!(catalog.family("DeckCraft Legacy Semibold").is_none());
        assert!(db.add_font(bytes.to_vec()) > 0);
        let (info, _) = catalog.resolve("DeckCraft Legacy Semibold", "Regular").unwrap();
        let face = db.face("DeckCraft Legacy Semibold", "Regular");
        assert_eq!(face.family, info.family);
        assert_eq!(face.style, info.style);
        let before = catalog.faces().len();
        assert_eq!(db.add_font(bytes.to_vec()), 0);
        assert_eq!(catalog.faces().len(), before);
        assert_eq!(db.face(&info.family, &info.style).id(), face.id());
    }

    #[test]
    fn catalogue_added_bytes_resolve_without_a_directory_scan() {
        let catalog = Arc::new(Catalog::new(FontEnv { os: Os::None, ..FontEnv::default() }).with_font_service(false));
        let db = FontDb::with_catalog(catalog.clone(), CatalogScope::Isolated);
        let family = "DeckCraft Legacy";
        let missing = db.face(family, "Regular");
        let infos = catalog.add_bytes(include_bytes!("../tests/fixtures/legacy-regular.ttf").to_vec(), Source::User, &Limits::default()).unwrap();
        let resolved = db.face(family, "Regular");
        assert_ne!(resolved.family, missing.family);
        assert!(infos.iter().any(|info| info.family == resolved.family && info.style == resolved.style));
        assert!(resolved.covers('A'));
    }

    #[test]
    fn duplicate_collection_offsets_do_not_consume_face_cap() {
        let mut entries = vec![(0, 7); MAX_COLLECTION_FACES as usize];
        entries.extend((0..MAX_COLLECTION_FACES).map(|i| (i + MAX_COLLECTION_FACES, i + 8)));
        let faces = distinct_face_indices(entries);
        assert_eq!(faces.len(), MAX_COLLECTION_FACES as usize);
        assert_eq!(faces.first(), Some(&0));
        assert_eq!(faces.get(1), Some(&MAX_COLLECTION_FACES));
        assert_eq!(faces.last(), Some(&(MAX_COLLECTION_FACES * 2 - 2)));
    }

    #[test]
    fn named_instance_limit_is_bounded_per_face() {
        assert_eq!(capped_named_instance_count(0), 0);
        assert_eq!(capped_named_instance_count(MAX_NAMED_INSTANCES_PER_FACE), MAX_NAMED_INSTANCES_PER_FACE);
        assert_eq!(capped_named_instance_count(MAX_NAMED_INSTANCES_PER_FACE + 1), MAX_NAMED_INSTANCES_PER_FACE);
    }

    #[test]
    fn faces_of_one_file_are_bounded_across_the_collection() {
        // The per-collection and per-face limits together would allow far more.
        assert!((MAX_COLLECTION_FACES as usize) * MAX_NAMED_INSTANCES_PER_FACE > 16 * MAX_ENUMERATED_FACES);
        for data in bundled() {
            assert!(enumerate_faces(data).len() <= MAX_ENUMERATED_FACES);
        }
    }

    #[test]
    fn an_outline_past_the_element_limit_draws_nothing() {
        let mut pen = FlipPen::new(8);
        pen.move_to(0.0, 0.0);
        pen.line_to(1.0, 1.0);
        pen.close();
        assert_eq!(pen.finish().elements().len(), 3);
        // A shared outline drawn over and over (composite and VARC glyphs).
        let mut pen = FlipPen::new(8);
        for i in 0..1_000_000 {
            pen.move_to(0.0, 0.0);
            pen.line_to(i as f32, 1.0);
            pen.close();
        }
        assert_eq!(pen.path.elements().len(), 0);
        assert!(pen.finish().elements().is_empty());
    }

    #[test]
    fn outline_cache_is_bounded_by_elements() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        for i in 1..MAX_OUTLINE_ELEMENTS {
            path.line_to((i as f64, 0.0));
        }
        let path = Arc::new(path);
        let mut cache = OutlineCache::default();
        let glyphs = 4 * OUTLINE_CACHE_MAX_ELEMENTS / MAX_OUTLINE_ELEMENTS;
        for gid in 0..glyphs as u32 {
            cache.insert((1, gid), path.clone());
            assert!(cache.elements <= OUTLINE_CACHE_MAX_ELEMENTS);
            assert_eq!(cache.elements, cache.paths.values().map(|p| p.elements().len()).sum::<usize>());
        }
        assert!(cache.get(&(1, glyphs as u32 - 1)).is_some());
        // Replacing an entry does not count it twice.
        let before = cache.elements;
        cache.insert((1, glyphs as u32 - 1), path.clone());
        assert_eq!(cache.elements, before);
    }

    // The catalogue keeps only host-absolute XDG entries, and `/nix/…` is absolute only on a Unix host.
    #[test]
    #[cfg(unix)]
    fn xdg_data_dirs_contribute_their_fonts_folders() {
        let root = std::env::temp_dir().join(format!("deckcraft-fonts-xdg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let home = root.join("home/ann");
        let env = FontEnv { os: Os::Unix, root: root.clone(), home: Some(home.clone()), ..FontEnv::default() };
        for directory in [home.join(".local/share/fonts"), root.join("usr/local/share/fonts"), root.join("usr/share/fonts")] {
            assert_fixture_discovered_after_rescan(env.clone(), &directory);
        }
        let data_home = root.join("data/ann");
        let env = FontEnv {
            xdg_data_home: Some(data_home.clone()),
            xdg_data_dirs: Some(std::env::join_paths(["/nix/profile/share", "relative", "/var/lib/flatpak/exports/share"]).unwrap()),
            ..env
        };
        for directory in [data_home.join("fonts"), root.join("nix/profile/share/fonts"), root.join("var/lib/flatpak/exports/share/fonts")] {
            assert_fixture_discovered_after_rescan(env.clone(), &directory);
        }
        let _ = std::fs::remove_dir_all(root);
    }

    // A `<dir>` of `/…` is absolute only on a Unix host; elsewhere it joins the configuration's folder.
    #[test]
    #[cfg(unix)]
    fn fontconfig_dir_entries_are_read() {
        let conf = r#"<?xml version="1.0"?>
<fontconfig>
  <dir>/usr/share/fonts</dir>
  <dir prefix="xdg">fonts</dir>
  <dir>~/.fonts</dir>
  <dir>relative/fonts</dir>
  <cachedir>/var/cache/fontconfig</cachedir>
  <dirname>ignored</dirname>
  <dir>/nix/store/abc-fonts/share/fonts</dir>
</fontconfig>"#;
        let root = std::env::temp_dir().join(format!("deckcraft-fontconfig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let home = root.join("home/ann");
        let file = root.join("fonts.conf");
        std::fs::write(&file, conf).unwrap();
        let env = FontEnv { os: Os::Unix, root: root.clone(), home: Some(home.clone()), fontconfig_file: Some(file.clone()), ..FontEnv::default() };
        for directory in [
            root.join("usr/share/fonts"),
            home.join(".local/share/fonts"),
            home.join(".fonts"),
            root.join("relative/fonts"),
            root.join("nix/store/abc-fonts/share/fonts"),
        ] {
            assert_fixture_discovered_after_rescan(env.clone(), &directory);
        }
        std::fs::write(&file, "<dir>/never closed").unwrap();
        let relative = root.join("relative/fonts");
        std::fs::write(relative.join("regular.ttf"), include_bytes!("../tests/fixtures/legacy-regular.ttf")).unwrap();
        let catalog = Arc::new(Catalog::new(env).with_font_service(false));
        catalog.set_confined_dirs(vec![root.clone()]);
        let db = FontDb::with_catalog(catalog.clone(), CatalogScope::Isolated);
        assert!(!db.has_family("DeckCraft Legacy"));
        let missing = db.face("DeckCraft Legacy", "Regular");
        std::fs::write(&file, conf).unwrap();
        db.load_system_fonts();
        let (info, _) = catalog.resolve("DeckCraft Legacy", "Regular").unwrap();
        let face = db.face(&info.family, &info.style);
        assert_ne!(face.family, missing.family);
        assert_eq!(face.family, info.family);
        assert_eq!(face.style, info.style);
        assert!(face.covers('A'));
        assert!(!db.outline(&face, face.glyph_for('A')).elements().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_dirs_include_flatpak_host_fonts_without_duplicates() {
        let root = std::env::temp_dir().join(format!("deckcraft-fonts-flatpak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("fonts.conf");
        std::fs::write(&file, "<fontconfig><dir>/run/host/user-fonts</dir><dir>/run/host/user-fonts</dir></fontconfig>").unwrap();
        let env = FontEnv { os: Os::Unix, root: root.clone(), flatpak: true, fontconfig_file: Some(file), ..FontEnv::default() };
        for directory in ["run/host/fonts", "run/host/local-fonts", "run/host/user-fonts"] {
            assert_fixture_discovered_after_rescan(env.clone(), &root.join(directory));
        }
        let _ = std::fs::remove_dir_all(root);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod fallback_coverage_tests {
    use super::*;

    #[test]
    fn preferred_fallback_skips_uncovered_family_and_rechecks_on_rescan() {
        const PREFERRED: &str = "Arial Unicode MS";
        const OTHER: &str = "Noto Color Emoji";
        let dir = std::env::temp_dir().join(format!("dc-fallback-cov-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let preferred = dir.join("z-preferred.ttf");
        let utf16 = |name: &str| name.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
        let fixture = |family: &str, map_b: bool| {
            // The CC0 fixture maps only A. Give it an equal-length name and optionally move
            // that one format-4 segment to B (end, sentinel, pad, start, sentinel, glyph delta).
            let mut bytes = include_bytes!("../tests/fixtures/legacy-regular.ttf").to_vec();
            let (old, new) = (utf16("DeckCraft Legacy"), utf16(family));
            while let Some(start) = bytes.windows(old.len()).position(|name| name == old) {
                bytes[start..start + old.len()].copy_from_slice(&new);
            }
            if map_b {
                let segment = [0, b'A', 255, 255, 0, 0, 0, b'A', 255, 255, 255, 192];
                let start = bytes.windows(segment.len()).position(|window| window == segment).unwrap();
                bytes[start + 1] = b'B';
                bytes[start + 7] = b'B';
                bytes[start + 11] -= 1;
                // Ensure catalogue discovery observes a change even on a coarse timestamp filesystem.
                bytes.push(0);
            }
            bytes
        };
        std::fs::write(&preferred, fixture(PREFERRED, false)).unwrap();
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        let accept = |face: &FontFace| face.family == PREFERRED || face.family == OTHER;
        assert!(db.catalog.families().iter().any(|f| f == PREFERRED));
        assert!(db.fallback_for_filtered('B', u32::MAX, accept).is_none());
        assert!(!db.is_loaded(PREFERRED), "an uncovered preferred family was loaded");

        std::fs::write(&preferred, fixture(PREFERRED, true)).unwrap();
        // The broad scan visits this file first, but preferred-family order must win.
        std::fs::write(dir.join("a-other.ttf"), fixture(OTHER, true)).unwrap();
        db.load_system_fonts();
        let selected = db.fallback_for_filtered('B', u32::MAX, accept).unwrap();
        assert_eq!(selected.family, PREFERRED);
        assert!(!db.is_loaded(OTHER));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
