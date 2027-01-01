//! The document's properties (title, author, dates…) from its two property set streams, per the
//! public [MS-OLEPS] and [MS-OSHARED] specifications.

use chrono::{DateTime, SecondsFormat};
use deckcraft_model::Properties;

use crate::cfb::{CompoundFile, u16_at, u32_at};

const SUMMARY: &str = "\u{5}SummaryInformation";
const DOCUMENT_SUMMARY: &str = "\u{5}DocumentSummaryInformation";

/// Most bytes of one text property: PowerPoint keeps them to 255 characters.
const MAX_TEXT: usize = 1 << 16;
/// Most properties looked at in a stream; PowerPoint writes about fifteen.
const MAX_PROPERTIES: usize = 256;

pub fn read(file: &CompoundFile) -> Properties {
    let stream = |name| file.read_root_stream(name).unwrap_or_default();
    let (summary, document) = (stream(SUMMARY), stream(DOCUMENT_SUMMARY));
    let (summary, document) = (Set::new(&summary), Set::new(&document));
    let text = |set: &Option<Set>, id| set.as_ref().and_then(|s| s.text(id)).unwrap_or_default();
    let date = |id| summary.as_ref().and_then(|s| s.date(id)).unwrap_or_default();
    Properties {
        title: text(&summary, 2),
        subject: text(&summary, 3),
        author: text(&summary, 4),
        keywords: text(&summary, 5),
        comments: text(&summary, 6),
        last_modified_by: text(&summary, 8),
        revision: text(&summary, 9).trim().parse().unwrap_or(0),
        created: date(12),
        modified: date(13),
        category: text(&document, 2),
        company: text(&document, 15),
    }
}

/// The first property set of a stream.
struct Set<'a> {
    /// From the set's start: the properties' offsets count from it.
    data: &'a [u8],
    code_page: u16,
}

impl<'a> Set<'a> {
    fn new(stream: &'a [u8]) -> Option<Self> {
        let data = stream.get(u32_at(stream, 44)? as usize..)?;
        let mut set = Set { data, code_page: 1252 };
        // PIDSI_CODEPAGE, a VT_I2.
        if let Some(page) = set.value(1).filter(|v| u32_at(v, 0) == Some(2)).and_then(|v| u16_at(v, 4)) {
            set.code_page = page;
        }
        Some(set)
    }

    /// The typed value of property `id`.
    fn value(&self, id: u32) -> Option<&'a [u8]> {
        let count = (u32_at(self.data, 4)? as usize).min(MAX_PROPERTIES);
        let at = (0..count).map(|i| 8 + i * 8).find(|&at| u32_at(self.data, at) == Some(id))?;
        self.data.get(u32_at(self.data, at + 4)? as usize..)
    }

    fn text(&self, id: u32) -> Option<String> {
        let v = self.value(id)?;
        let size = u32_at(v, 4)? as usize;
        let wide = |bytes: &[u8]| {
            let units = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|&u| u != 0);
            String::from_utf16_lossy(&units.collect::<Vec<_>>())
        };
        // The length of a VT_LPSTR (30) is in bytes, and of a VT_LPWSTR (31) in characters.
        let bytes = |len: usize| v.get(8..8 + len.min(MAX_TEXT).min(v.len().checked_sub(8)?));
        match u32_at(v, 0)? {
            30 if self.code_page == 1200 => Some(wide(bytes(size)?)),
            30 => narrow(bytes(size)?.split(|&b| b == 0).next()?, self.code_page),
            31 => Some(wide(bytes(size.saturating_mul(2))?)),
            _ => None,
        }
    }

    /// A VT_FILETIME (64) as ISO 8601. Zero is no date.
    fn date(&self, id: u32) -> Option<String> {
        let v = self.value(id).filter(|v| u32_at(v, 0) == Some(64))?;
        let ticks = u64::from(u32_at(v, 8)?) << 32 | u64::from(u32_at(v, 4)?);
        // 100 ns steps since 1601, 11,644,473,600 s before 1970.
        let seconds = i64::try_from(ticks / 10_000_000).ok()?.checked_sub(11_644_473_600)?;
        let date = DateTime::from_timestamp(seconds, 0).filter(|_| ticks != 0)?;
        Some(date.to_rfc3339_opts(SecondsFormat::Secs, true))
    }
}

/// `None` in a code page this can't read, rather than the wrong letters.
fn narrow(bytes: &[u8], code_page: u16) -> Option<String> {
    if code_page == 65001 || bytes.is_ascii() {
        return Some(String::from_utf8_lossy(bytes).into_owned());
    }
    craft_codepage::is_byte_code_page(code_page).then(|| bytes.iter().map(|&b| craft_codepage::code_page_byte(code_page, b)).collect())
}
