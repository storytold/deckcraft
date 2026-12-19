//! Additional family names that the shared catalogue's lookup does not expose.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use craft::font_catalog::{Catalog, FaceInfo, FontData};

use super::{MAX_NAME_CHARS, family_aliases};

type AliasIndex = HashMap<String, Vec<Arc<FaceInfo>>>;
type FamilyNames = (Vec<String>, Vec<String>);

/// Keep the additional aliases with the catalogue generation they were read from.
#[derive(Default)]
pub(super) struct CatalogAliases {
    index: Mutex<Option<(u64, AliasIndex)>>,
}

impl CatalogAliases {
    /// Look up a name after the shared catalogue's usual lookup missed it. The first miss in a
    /// generation collects alternate versions and ID 1 names without a matching ID 2 language.
    pub(super) fn matching(&self, catalog: &Catalog, family: &str) -> Vec<Arc<FaceInfo>> {
        let Some(key) = alias_key(family) else { return Vec::new() };
        // Trigger lazy discovery before taking its generation.
        let _ = catalog.families();
        let mut index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
        let generation = catalog.generation();
        if index.as_ref().is_none_or(|(cached, _)| *cached != generation) {
            *index = Some((generation, collect_aliases(catalog)));
        }
        index.as_ref().and_then(|(_, names)| names.get(&key)).cloned().unwrap_or_default()
    }
}

fn alias_key(name: &str) -> Option<String> {
    (!name.is_empty() && name.chars().take(MAX_NAME_CHARS + 1).count() <= MAX_NAME_CHARS).then(|| name.to_ascii_lowercase())
}

fn collect_aliases(catalog: &Catalog) -> AliasIndex {
    let listed = catalog.faces();
    let scanned = catalog.scanned_faces();
    let mut index = AliasIndex::new();
    let mut seen = HashSet::new();
    let mut files = HashMap::new();
    let mut blobs = HashMap::new();
    // The catalogue's chosen faces come first, followed by the additional scanned versions.
    for info in listed.iter().chain(&scanned) {
        let parsed = if let Some(path) = info.path.as_deref() {
            if !seen.insert((path, info.index, info.style.as_str())) {
                continue;
            }
            files.entry((path, info.index)).or_insert_with(|| names_from_file(catalog, info, path))
        } else if let Ok(data) = catalog.load(info) {
            blobs.entry((data.bytes.as_ptr(), data.index)).or_insert_with(|| names_from_data(&data, &info.family))
        } else {
            continue;
        };
        let mut keys = HashSet::new();
        let localized = info.localized_families.iter().map(|name| name.name.as_str());
        let legacy = parsed.1.iter().filter(|_| info.variations.is_empty());
        let names = localized.chain(info.legacy_family.as_deref()).chain(parsed.0.iter().chain(legacy).map(String::as_str));
        for name in names.filter(|name| !name.eq_ignore_ascii_case(&info.family)) {
            if let Some(key) = alias_key(name) {
                keys.insert(key);
            }
        }
        if !keys.is_empty() {
            let info = Arc::new(info.clone());
            for key in keys {
                index.entry(key).or_default().push(Arc::clone(&info));
            }
        }
    }
    index
}

fn names_from_data(data: &FontData, family: &str) -> FamilyNames {
    skrifa::FontRef::from_index(&data.bytes, data.index).map(|font| family_aliases(&font, family)).unwrap_or_default()
}

fn names_from_file(catalog: &Catalog, info: &FaceInfo, path: &Path) -> FamilyNames {
    let Ok(meta) = path.metadata() else { return FamilyNames::default() };
    if !meta.is_file() {
        return FamilyNames::default();
    }
    // macOS suitcase fonts use a resource fork. Let the catalogue extract that sfnt. Ordinary
    // files are probed by table offset so a missing name never requires reading a full CJK font.
    if cfg!(target_os = "macos") && meta.len() == 0 && info.file_bytes.is_some_and(|bytes| bytes <= 256 << 20) {
        return catalog.load(info).map(|data| names_from_data(&data, &info.family)).unwrap_or_default();
    }
    let Some(data) = name_table_font(path, info.index) else { return FamilyNames::default() };
    skrifa::FontRef::new(&data).map(|font| family_aliases(&font, &info.family)).unwrap_or_default()
}

/// Read the name table of one already-catalogued sfnt face, including an index in a collection.
/// Wrap the table in a one-table sfnt for the same parser used when loading an actual face.
fn name_table_font(path: &Path, index: u32) -> Option<Vec<u8>> {
    const MAX_NAME_TABLE: u32 = 1 << 20;
    let mut file = File::open(path).ok()?;
    let mut header = [0; 12];
    file.read_exact(&mut header).ok()?;
    let offset = if header.starts_with(b"ttcf") {
        if index >= be_u32(&header, 8)? {
            return None;
        }
        file.seek(SeekFrom::Start(12 + u64::from(index) * 4)).ok()?;
        let mut directory = [0; 4];
        file.read_exact(&mut directory).ok()?;
        u64::from(u32::from_be_bytes(directory))
    } else if index == 0 {
        0
    } else {
        return None;
    };
    file.seek(SeekFrom::Start(offset)).ok()?;
    file.read_exact(&mut header).ok()?;
    let count = usize::from(u16::from_be_bytes([header[4], header[5]]));
    let mut records = vec![0; count * 16];
    file.read_exact(&mut records).ok()?;
    let record = records.as_chunks::<16>().0.iter().find(|record| record.starts_with(b"name"))?;
    let offset = be_u32(record, 8)?;
    let len = be_u32(record, 12)?;
    if len > MAX_NAME_TABLE {
        return None;
    }
    let mut font = Vec::with_capacity(28 + len as usize);
    font.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
    font.extend_from_slice(&[0, 1, 0, 16, 0, 0, 0, 0]);
    font.extend_from_slice(b"name");
    for word in [0_u32, 28, len] {
        font.extend_from_slice(&word.to_be_bytes());
    }
    font.resize(28 + len as usize, 0);
    file.seek(SeekFrom::Start(u64::from(offset))).ok()?;
    file.read_exact(font.get_mut(28..)?).ok()?;
    Some(font)
}

fn be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes.get(offset..offset + 4)?.try_into().ok().map(u32::from_be_bytes)
}
