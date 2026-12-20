//! The standard property set streams of a legacy presentation ([MS-OLEPS]): the title, subject,
//! author, keywords and comments come from `\u{5}SummaryInformation`; the category and company
//! from `\u{5}DocumentSummaryInformation`. A missing or damaged stream costs its fields, never
//! the deck.

use deckcraft_model::Properties;

use crate::cfb::{CompoundFile, u16_at, u32_at};

const SUMMARY_STREAM: &str = "\u{5}SummaryInformation";
const DOC_SUMMARY_STREAM: &str = "\u{5}DocumentSummaryInformation";

/// `FMTID_SummaryInformation` ([MS-OLEPS] §2.25.1).
const SUMMARY_FMTID: [u8; 16] = [0xE0, 0x85, 0x9F, 0xF2, 0xF9, 0x4F, 0x68, 0x10, 0xAB, 0x91, 0x08, 0x00, 0x2B, 0x27, 0xB3, 0xD9];
/// `FMTID_DocSummaryInformation`, the Office document-summary format id.
const DOC_SUMMARY_FMTID: [u8; 16] = [0x02, 0xD5, 0xCD, 0xD5, 0x9C, 0x2E, 0x1B, 0x10, 0x93, 0x97, 0x08, 0x00, 0x2B, 0x2C, 0xF9, 0xAE];

const VT_I2: u32 = 0x0002;
const VT_LPSTR: u32 = 0x001E;
const VT_LPWSTR: u32 = 0x001F;

/// The built-in document properties the two standard streams hold.
pub(crate) fn read(file: &CompoundFile<'_>) -> Properties {
    let mut props = Properties::default();
    if let Ok(bytes) = file.read_root_stream(SUMMARY_STREAM)
        && let Some(set) = section(&bytes, &SUMMARY_FMTID)
    {
        let cp = code_page(set);
        props.title = string(set, 2, cp).unwrap_or_default();
        props.subject = string(set, 3, cp).unwrap_or_default();
        props.author = string(set, 4, cp).unwrap_or_default();
        props.keywords = string(set, 5, cp).unwrap_or_default();
        props.comments = string(set, 6, cp).unwrap_or_default();
    }
    if let Ok(bytes) = file.read_root_stream(DOC_SUMMARY_STREAM)
        && let Some(set) = section(&bytes, &DOC_SUMMARY_FMTID)
    {
        let cp = code_page(set);
        props.category = string(set, 2, cp).unwrap_or_default();
        props.company = string(set, 15, cp).unwrap_or_default();
    }
    props
}

/// The section whose format id is `fmtid` in a property set stream ([MS-OLEPS] §2.20–2.21).
fn section<'a>(stream: &'a [u8], fmtid: &[u8; 16]) -> Option<&'a [u8]> {
    if u16_at(stream, 0)? != 0xFFFE {
        return None;
    }
    // A property set stream holds one or two sections ([MS-OLEPS] §2.21).
    let listed = u32_at(stream, 24)? as usize;
    let count = listed.min(2);
    for i in 0..count {
        let at = 28 + i * 20;
        if stream.get(at..at + 16)? == fmtid.as_slice() {
            let off = u32_at(stream, at + 16)? as usize;
            // A section follows the header and its whole section list, four-byte aligned, as a
            // value follows its section's table and is aligned ([MS-OLEPS] A2.19, A2.21).
            if off < 28 + listed * 20 || !off.is_multiple_of(4) {
                return None;
            }
            let size = u32_at(stream, off)? as usize;
            if size < 8 {
                return None;
            }
            return stream.get(off..off.checked_add(size)?);
        }
    }
    None
}

/// The type and value position of property `id` in a section ([MS-OLEPS] §2.19, §2.15).
fn value(section: &[u8], id: u32) -> Option<(u32, usize)> {
    let count = (u32_at(section, 4)? as usize).min(section.len().saturating_sub(8) / 8);
    // Property values follow the whole table, four-byte aligned ([MS-OLEPS] §2.19).
    let table_end = 8 + count * 8;
    for i in 0..count {
        let at = 8 + i * 8;
        if u32_at(section, at)? == id {
            let off = u32_at(section, at + 4)? as usize;
            if off < table_end || !off.is_multiple_of(4) {
                return None;
            }
            // The type is the first 4 bytes of the value; checking it also proves `off + 4` fits.
            return Some((u32_at(section, off)?, off + 4));
        }
    }
    None
}

/// The section's code page ([MS-OLEPS] §2.18.2, property 1), or Windows-1252 when absent, zero,
/// or truncated before the next value.
fn code_page(section: &[u8]) -> u16 {
    value(section, 1)
        .filter(|(vt, at)| *vt == VT_I2 && at + 2 <= value_end(section, at - 4))
        .and_then(|(_, at)| u16_at(section, at))
        .filter(|cp| *cp != 0)
        .unwrap_or(1252)
}

/// The smallest property value offset after `start`, or the section end ([MS-OLEPS] §2.19).
fn value_end(section: &[u8], start: usize) -> usize {
    let count = u32_at(section, 4).map_or(0, |n| (n as usize).min(section.len().saturating_sub(8) / 8));
    (0..count).filter_map(|i| u32_at(section, 8 + i * 8 + 4)).map(|off| off as usize).filter(|off| *off > start).min().unwrap_or(section.len())
}

/// The string value of property `id`, decoded with `code_page` ([MS-OLEPS] §2.5, §2.7).
fn string(section: &[u8], id: u32, code_page: u16) -> Option<String> {
    let (vt, at) = value(section, id)?;
    // `at` is the length field; the value's type starts four bytes earlier.
    let end = value_end(section, at - 4).min(section.len());
    match vt {
        VT_LPSTR => {
            let len = u32_at(section, at)? as usize;
            let start = at.checked_add(4)?;
            if start.checked_add(len)? > end {
                return None;
            }
            let bytes = section.get(start..start.checked_add(len)?)?;
            let mut text = decode_lpstr(bytes, code_page);
            if let Some(end) = text.find('\0') {
                text.truncate(end);
            }
            Some(text)
        }
        VT_LPWSTR => {
            let units = u32_at(section, at)? as usize;
            let start = at.checked_add(4)?;
            let len = units.checked_mul(2)?;
            if start.checked_add(len)? > end {
                return None;
            }
            let bytes = section.get(start..start.checked_add(len)?)?;
            let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|u| *u != 0).collect();
            Some(String::from_utf16_lossy(&units))
        }
        _ => None,
    }
}

/// Decode an 8-bit property string ([MS-OLEPS] §2.5): UTF-8 and UTF-16LE by code page,
/// otherwise one character per byte in the declared single-byte code page.
fn decode_lpstr(bytes: &[u8], code_page: u16) -> String {
    match code_page {
        65001 => String::from_utf8_lossy(bytes).into_owned(),
        1200 => {
            let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            String::from_utf16_lossy(&units)
        }
        page => bytes
            .iter()
            .copied()
            .map(|b| match craft_codepage::dos_upper(page) {
                Some(table) if b >= 0x80 => table[usize::from(b - 0x80)],
                // Below 0x80 these are text controls, not the OEM display glyphs.
                Some(_) => b as char,
                None => craft_codepage::code_page_byte(page, b),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::{VT_I2, VT_LPSTR, VT_LPWSTR, code_page, decode_lpstr, section, string};

    /// [MS-OLEPS] §2.5: 1200 makes an LPSTR UTF-16LE, 65001 is UTF-8, and a missing code page
    /// is Windows-1252.
    #[test]
    fn lpstr_code_pages_follow_the_property_set_header() {
        let utf16: Vec<u8> = "Ключ".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode_lpstr(&utf16, 1200), "Ключ");
        assert_eq!(decode_lpstr("作者".as_bytes(), 65001), "作者");
        assert_eq!(decode_lpstr(b"Caf\xe9 \x80", 0), "Café €");
        assert_eq!(decode_lpstr(b"Caf\x82", 437), "Café");
        assert_eq!(decode_lpstr(&[0x83], 775), "ā");
        assert_eq!(decode_lpstr("plain".as_bytes(), 932), "plain");
        assert_eq!(decode_lpstr(b"\xff\xfe", 65001), "\u{FFFD}\u{FFFD}");
    }

    /// [MS-OLEPS] §2.19: a value offset must follow the property table and be four-byte aligned.
    /// [MS-OLEPS] A2.21: a section offset follows the header and its section list, aligned.
    #[test]
    fn a_section_offset_inside_the_header_is_rejected() {
        let fmtid = [0x11u8; 16];
        let mut stream = vec![0u8; 48];
        stream[0..2].copy_from_slice(&0xFFFEu16.to_le_bytes());
        stream[24..28].copy_from_slice(&1u32.to_le_bytes());
        stream[28..44].copy_from_slice(&fmtid);
        for bad in [0u32, 28, 46] {
            stream[44..48].copy_from_slice(&bad.to_le_bytes());
            assert_eq!(section(&stream, &fmtid), None, "offset {bad} is inside the header, the list or unaligned");
        }
    }

    #[test]
    fn property_offsets_inside_the_table_are_rejected() {
        let mut section = vec![0u8; 31];
        section[0..4].copy_from_slice(&31u32.to_le_bytes()); // size, also VT_LPWSTR
        section[4..8].copy_from_slice(&1u32.to_le_bytes()); // one property
        section[8..12].copy_from_slice(&2u32.to_le_bytes()); // property 2 is the title
        // Offset 0 is the section header, which the old reader read as VT_LPWSTR.
        section[12..16].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(string(&section, 2, 1252), None);
        // Offset 12 is aligned but still inside the table.
        section[12..16].copy_from_slice(&12u32.to_le_bytes());
        assert_eq!(string(&section, 2, 1252), None);
        // Offset 17 follows the table but is not four-byte aligned.
        section[12..16].copy_from_slice(&17u32.to_le_bytes());
        assert_eq!(string(&section, 2, 1252), None);
        // Offset 16 follows the table and is aligned, so the value reads.
        section[12..16].copy_from_slice(&16u32.to_le_bytes());
        section[16..20].copy_from_slice(&VT_LPWSTR.to_le_bytes());
        section[20..24].copy_from_slice(&1u32.to_le_bytes());
        section[24..26].copy_from_slice(&[b'A', 0]);
        assert_eq!(string(&section, 2, 1252).as_deref(), Some("A"));
    }

    /// [MS-OLEPS] §2.19: a value's declared length must not run into the next property value.
    #[test]
    fn property_strings_do_not_overlap_another_value() {
        let mut section = vec![0u8; 60];
        section[0..4].copy_from_slice(&60u32.to_le_bytes()); // size
        section[4..8].copy_from_slice(&2u32.to_le_bytes()); // two properties
        section[8..12].copy_from_slice(&2u32.to_le_bytes()); // title
        section[12..16].copy_from_slice(&32u32.to_le_bytes());
        section[16..20].copy_from_slice(&3u32.to_le_bytes()); // subject
        section[20..24].copy_from_slice(&44u32.to_le_bytes());
        // The title declares eight bytes from 40, but the subject starts at 44.
        section[32..36].copy_from_slice(&0x001Eu32.to_le_bytes()); // VT_LPSTR
        section[36..40].copy_from_slice(&8u32.to_le_bytes());
        section[40..48].copy_from_slice(b"ABCDEFGH");
        section[44..48].copy_from_slice(&VT_LPWSTR.to_le_bytes()); // the subject's type
        section[48..52].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(string(&section, 2, 1252), None);
        // The subject itself is still readable.
        assert_eq!(string(&section, 3, 1252).as_deref(), Some(""));
    }

    /// [MS-OLEPS] §2.19: the next value can start immediately after a value's type.
    #[test]
    fn property_strings_do_not_read_the_next_type_as_their_length() {
        let mut section = vec![0u8; 100];
        section[0..4].copy_from_slice(&100u32.to_le_bytes()); // size
        section[4..8].copy_from_slice(&2u32.to_le_bytes()); // two properties
        section[8..12].copy_from_slice(&2u32.to_le_bytes()); // title
        section[12..16].copy_from_slice(&32u32.to_le_bytes());
        section[16..20].copy_from_slice(&3u32.to_le_bytes()); // subject
        section[20..24].copy_from_slice(&36u32.to_le_bytes());
        section[32..36].copy_from_slice(&VT_LPWSTR.to_le_bytes()); // title type
        // The subject starts where the title's length would be; its type is 30, which the title
        // must not read as 30 UTF-16 units.
        section[36..40].copy_from_slice(&0x001Eu32.to_le_bytes());
        section[40..44].copy_from_slice(&4u32.to_le_bytes()); // subject length
        section[44..48].copy_from_slice(b"ABCD");
        assert_eq!(string(&section, 2, 1252), None);
        assert_eq!(string(&section, 3, 1252).as_deref(), Some("ABCD"));
    }

    /// [MS-OLEPS] §2.19, §2.18.2: a code page value must fit before the next property value; a
    /// truncated one falls back to Windows-1252, while a valid trailing one is still read.
    #[test]
    fn a_truncated_code_page_falls_back_to_windows_1252() {
        let mut section = vec![0u8; 48];
        section[0..4].copy_from_slice(&48u32.to_le_bytes()); // size
        section[4..8].copy_from_slice(&2u32.to_le_bytes()); // two properties
        section[8..12].copy_from_slice(&1u32.to_le_bytes()); // code page
        section[12..16].copy_from_slice(&24u32.to_le_bytes());
        section[16..20].copy_from_slice(&2u32.to_le_bytes()); // title
        section[20..24].copy_from_slice(&28u32.to_le_bytes());
        section[24..28].copy_from_slice(&VT_I2.to_le_bytes()); // no room for the value
        section[28..32].copy_from_slice(&VT_LPSTR.to_le_bytes()); // title type
        assert_eq!(code_page(&section), 1252);
        // A valid code page last in the section, with only its two value bytes after the type,
        // still reads: the bound must not force 1252 on a complete value at the section end.
        let mut section = vec![0u8; 22];
        section[0..4].copy_from_slice(&22u32.to_le_bytes()); // size
        section[4..8].copy_from_slice(&1u32.to_le_bytes()); // one property
        section[8..12].copy_from_slice(&1u32.to_le_bytes()); // code page
        section[12..16].copy_from_slice(&16u32.to_le_bytes());
        section[16..20].copy_from_slice(&VT_I2.to_le_bytes());
        section[20..22].copy_from_slice(&1251u16.to_le_bytes());
        assert_eq!(code_page(&section), 1251);
    }

    /// CP437 text controls below 0x80 stay text, not the OEM display glyphs.
    #[test]
    fn oem_comments_keep_their_line_breaks() {
        let mut section = vec![0u8; 40];
        section[0..4].copy_from_slice(&40u32.to_le_bytes()); // size
        section[4..8].copy_from_slice(&1u32.to_le_bytes()); // one property
        section[8..12].copy_from_slice(&6u32.to_le_bytes()); // comments
        section[12..16].copy_from_slice(&16u32.to_le_bytes());
        section[16..20].copy_from_slice(&VT_LPSTR.to_le_bytes());
        section[20..24].copy_from_slice(&5u32.to_le_bytes()); // "A\r\nB\0"
        section[24..29].copy_from_slice(b"A\r\nB\0");
        assert_eq!(string(&section, 6, 437).as_deref(), Some("A\r\nB"));
    }
}
