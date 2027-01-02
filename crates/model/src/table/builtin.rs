//! PowerPoint's own table styles. A table names one by its id, and a file needn't define it:
//! PowerPoint writes the definition only of those applied in it, not of a table pasted or made by
//! another program.

use std::sync::OnceLock;

use deckcraft_color::{ColorTransform, SchemeSlot};

use super::{TableBorder, TablePart, TablePartStyle, TableStyleDef};
use crate::style::{ColorRef, Fill, Line};

/// Styles that differ only in their colour.
struct Family {
    name: &'static str,
    /// The colour of the style that names none.
    base: SchemeSlot,
    /// The accent (0: none) and the id of each style.
    ids: &'static [(u8, &'static str)],
    /// `part key=value…; …`: `bold`, `text`, `fill`, a `theme` fill (`index:colour`) and borders. The
    /// letters of a border's key are its sides (left, right, top, bottom, inside horizontal and
    /// vertical) and its value the points or the index in the theme, and the colour. A colour is a slot
    /// of the theme, `accent` or, in a style of two accents, `accentB`, and a tint (`%`), a
    /// shade (`/`) or an opacity (`~`).
    parts: &'static str,
}

const FAMILIES: &[Family] = &[
    Family {
        name: "No Style, No Grid",
        base: SchemeSlot::Tx1,
        ids: &[(0, "{2D5ABB26-0587-4C30-8999-92F81FD0307C}")],
        parts: "wholeTbl text=accent fill=none lrtbhv=none",
    },
    Family {
        name: "No Style, Table Grid",
        base: SchemeSlot::Tx1,
        ids: &[(0, "{5940675A-B579-460E-94D1-54222C63F5DA}")],
        parts: "wholeTbl text=accent fill=none lrtbhv=1:accent",
    },
    Family {
        name: "Themed Style 1",
        base: SchemeSlot::Dk1,
        ids: &[
            (1, "{3C2FFA5D-87B4-456A-9821-1D502468CF0F}"),
            (2, "{284E427A-3D55-4303-BF80-6455036E1DE7}"),
            (3, "{69C7853C-536D-4A76-A0AE-DD22124D55A5}"),
            (4, "{775DCB02-9BB8-47FD-8907-85C794F793BA}"),
            (5, "{35758FB7-9AC5-4552-8A53-C91805E547FA}"),
            (6, "{08FB837D-C827-4EFA-A057-4D05807E0F7C}"),
        ],
        parts: "tblBg theme=2:accent; \
         wholeTbl text=dk1 fill=none lrtbhv=theme1:accent; \
         band1H fill=accent~40; \
         band1V fill=accent~40 tb=theme1:accent; \
         lastCol bold l=theme2:accent rtbh=theme1:accent v=none; \
         firstCol bold ltbh=theme1:accent r=theme2:accent v=none; \
         lastRow bold fill=none lr=theme1:accent tb=theme2:accent hv=none; \
         firstRow bold text=lt1 fill=accent lrt=theme1:accent b=theme2:lt1 hv=none",
    },
    Family {
        name: "Themed Style 2",
        base: SchemeSlot::Dk1,
        ids: &[
            (1, "{D113A9D2-9D6B-4929-AA2D-F23B5EE8CBE7}"),
            (2, "{18603FDC-E32A-4AB5-989C-0864C3EAD2B8}"),
            (3, "{306799F8-075E-4A3A-A7F6-7FBC6576F1A4}"),
            (4, "{E269D01E-BC32-4049-B463-5C60D7B0CCD2}"),
            (5, "{327F97BB-C833-4FB7-BDE5-3F7075034690}"),
            (6, "{638B1855-1B75-4FBE-930C-398BA8C253C6}"),
        ],
        parts: "tblBg theme=3:accent; \
         wholeTbl text=lt1 fill=none lrtb=theme1:accent%50 hv=none; \
         band1H fill=lt1~20; \
         band1V fill=lt1~20; \
         lastCol bold l=theme2:lt1; \
         firstCol bold r=theme2:lt1; \
         lastRow bold fill=none t=theme2:lt1; \
         seCell lt=none; \
         swCell rt=none; \
         firstRow bold fill=none b=theme3:lt1; \
         neCell b=none",
    },
    Family {
        name: "Light Style 1",
        base: SchemeSlot::Tx1,
        ids: &[
            (0, "{9D7B26C5-4107-4FEC-AEDC-1716B250A1EF}"),
            (1, "{3B4B98B0-60AC-42C2-AFA5-B58CD77FA1E5}"),
            (2, "{0E3FDE45-AF77-4B5C-9715-49D594BDF05E}"),
            (3, "{C083E6E3-FA7D-4D7B-A595-EF9225AFEA82}"),
            (4, "{D27102A9-8310-4765-A935-A1911B00CA55}"),
            (5, "{5FD0F851-EC5A-4D38-B0AD-8093EC10F338}"),
            (6, "{68D230F3-CF80-4859-8CE7-A43EE81993B5}"),
        ],
        parts: "wholeTbl text=tx1 fill=none lrhv=none tb=1:accent; \
         band1H fill=accent~20; \
         band1V fill=accent~20; \
         lastCol bold; \
         firstCol bold; \
         lastRow bold fill=none t=1:accent; \
         firstRow bold fill=none b=1:accent",
    },
    Family {
        name: "Light Style 2",
        base: SchemeSlot::Tx1,
        ids: &[
            (0, "{7E9639D4-E3E2-4D34-9284-5A2195B3D0D7}"),
            (1, "{69012ECD-51FC-41F1-AA8D-1B2483CD663E}"),
            (2, "{72833802-FEF1-4C79-8D5D-14CF1EAF98D9}"),
            (3, "{F2DE63D5-997A-4646-A377-4702673A728D}"),
            (4, "{17292A2E-F333-43FB-9621-5CBBE7FDCDCB}"),
            (5, "{5A111915-BE36-4E01-A7E5-04B1672EAD32}"),
            (6, "{912C8C85-51F0-491E-9774-3900AFEF0FD7}"),
        ],
        parts: "wholeTbl text=tx1 fill=none lrtb=theme1:accent hv=none; \
         band1H tb=theme1:accent; \
         band1V lr=theme1:accent; \
         band2V lr=theme1:accent; \
         lastCol bold; \
         firstCol bold; \
         lastRow bold t=4dbl:accent; \
         firstRow bold text=bg1 theme=1:accent",
    },
    Family {
        name: "Light Style 3",
        base: SchemeSlot::Tx1,
        ids: &[
            (0, "{616DA210-FB5B-4158-B5E0-FEB733F419BA}"),
            (1, "{BC89EF96-8CEA-46FF-86C4-4CE0E7609802}"),
            (2, "{5DA37D80-6434-44D0-A028-1B22A696006F}"),
            (3, "{8799B23B-EC83-4686-B30A-512413B5E67A}"),
            (4, "{ED083AE6-46FA-4A59-8FB0-9F97EB10719F}"),
            (5, "{BDBED569-4797-4DF1-A0F4-6AAB3CD982D8}"),
            (6, "{E8B1032C-EA38-4F05-BA0D-38AFFFC7BED3}"),
        ],
        parts: "wholeTbl text=tx1 fill=none lrtbhv=1:accent; \
         band1H fill=accent~20; \
         band1V fill=accent~20; \
         lastCol bold; \
         firstCol bold; \
         lastRow bold fill=none t=4dbl:accent; \
         firstRow bold fill=none b=2:accent",
    },
    Family {
        name: "Medium Style 1",
        base: SchemeSlot::Dk1,
        ids: &[
            (0, "{793D81CF-94F2-401A-BA57-92F5A7B2D0C5}"),
            (1, "{B301B821-A1FF-4177-AEE7-76D212191A09}"),
            (2, "{9DCAF9ED-07DC-4A11-8D7F-57B35C25682E}"),
            (3, "{1FECB4D8-DB02-4DC6-A0A2-4F2EBAE1DC90}"),
            (4, "{1E171933-4619-4E11-9A3F-F7608DF75F80}"),
            (5, "{FABFCF23-3B69-468F-B69F-88F6DE6A72F2}"),
            (6, "{10A1B5D5-9B99-4C35-A422-299274C87663}"),
        ],
        parts: "wholeTbl text=dk1 fill=lt1 lrtbh=1:accent v=none; \
         band1H fill=accent%20; \
         band1V fill=accent%20; \
         lastCol bold; \
         firstCol bold; \
         lastRow bold fill=lt1 t=4dbl:accent; \
         firstRow bold text=lt1 fill=accent",
    },
    Family {
        name: "Medium Style 2",
        base: SchemeSlot::Dk1,
        ids: &[
            (0, "{073A0DAA-6AF3-43AB-8588-CEC1D06C72B9}"),
            (1, "{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}"),
            (2, "{21E4AEA4-8DFA-4A89-87EB-49C32662AFE0}"),
            (3, "{F5AB1C69-6EDB-4FF4-983F-18BD219EF322}"),
            (4, "{00A15C55-8517-42AA-B614-E9B94910E393}"),
            (5, "{7DF18680-E054-41AD-8BC1-D1AEF772440D}"),
            (6, "{93296810-A885-4BE3-A3E7-6D5BEEA58F35}"),
        ],
        parts: "wholeTbl text=dk1 fill=accent%20 lrtbhv=1:lt1; \
         band1H fill=accent%40; \
         band1V fill=accent%40; \
         lastCol bold text=lt1 fill=accent; \
         firstCol bold text=lt1 fill=accent; \
         lastRow bold text=lt1 fill=accent t=3:lt1; \
         firstRow bold text=lt1 fill=accent b=3:lt1",
    },
    Family {
        name: "Medium Style 3",
        base: SchemeSlot::Dk1,
        ids: &[
            (0, "{8EC20E35-A176-4012-BC5E-935CFFF8708E}"),
            (1, "{6E25E649-3F16-4E02-A733-19D2CDBF48F0}"),
            (2, "{85BE263C-DBD7-4A20-BB59-AAB30ACAA65A}"),
            (3, "{EB344D84-9AFB-497E-A393-DC336BA19D2E}"),
            (4, "{EB9631B5-78F2-41C9-869B-9F39066F8104}"),
            (5, "{74C1A8A3-306A-4EB7-A6B1-4F7E0EB9C5D6}"),
            (6, "{2A488322-F2BA-4B5B-9748-0D474271808F}"),
        ],
        parts: "wholeTbl text=dk1 fill=lt1 lrhv=none tb=2:dk1; \
         band1H fill=dk1%20; \
         band1V fill=dk1%20; \
         lastCol bold text=lt1 fill=accent; \
         firstCol bold text=lt1 fill=accent; \
         lastRow bold fill=lt1 t=4dbl:dk1; \
         seCell bold text=dk1; \
         swCell bold text=dk1; \
         firstRow bold text=lt1 fill=accent b=2:dk1",
    },
    Family {
        name: "Medium Style 4",
        base: SchemeSlot::Dk1,
        ids: &[
            (0, "{D7AC3CCA-C797-4891-BE02-D94E43425B78}"),
            (1, "{69CF1AB2-1976-4502-BF36-3FF5EA218861}"),
            (2, "{8A107856-5554-42FB-B03E-39F5DBC370BA}"),
            (3, "{0505E3EF-67EA-436B-97B2-0124C06EBD24}"),
            (4, "{C4B1156A-380E-4F78-BDF5-A606A8083BF9}"),
            (5, "{22838BEF-8BB2-4498-84A7-C5851F593DF1}"),
            (6, "{16D9F66E-5EB9-4882-86FB-DCBF35E3C3E4}"),
        ],
        parts: "wholeTbl text=dk1 fill=accent%20 lrtbhv=1:accent; \
         band1H fill=accent%40; \
         band1V fill=accent%40; \
         lastCol bold; \
         firstCol bold; \
         lastRow bold fill=accent%20 t=2:accent; \
         firstRow bold fill=accent%20",
    },
    Family {
        name: "Dark Style 1",
        base: SchemeSlot::Dk1,
        ids: &[(0, "{E8034E78-7F5D-4C2E-B375-FC64B27BC917}")],
        parts: "wholeTbl text=lt1 fill=accent%20 lrtbhv=none; \
         band1H fill=accent%40; \
         band1V fill=accent%40; \
         lastCol bold fill=accent%60 l=2:lt1; \
         firstCol bold fill=accent%60 r=2:lt1; \
         lastRow bold fill=accent%60 t=2:lt1; \
         seCell l=none; \
         swCell r=none; \
         firstRow bold fill=accent b=2:lt1; \
         neCell l=none; \
         nwCell r=none",
    },
    Family {
        name: "Dark Style 1",
        base: SchemeSlot::Dk1,
        ids: &[
            (1, "{125E5076-3810-47DD-B79F-674D7AD40C01}"),
            (2, "{37CE84F3-28C3-443E-9E96-99CF82512B78}"),
            (3, "{D03447BB-5D67-496B-8E87-E561075AD55C}"),
            (4, "{E929F9F4-4A8F-4326-A1B4-22849713DDAB}"),
            (5, "{8FD4443E-F989-4FC4-A0C8-D5A2AF1F390B}"),
            (6, "{AF606853-7671-496A-8E4F-DF71F8EC918B}"),
        ],
        parts: "wholeTbl text=lt1 fill=accent lrtbhv=none; \
         band1H fill=accent/60; \
         band1V fill=accent/60; \
         lastCol bold fill=accent/60 l=2:lt1; \
         firstCol bold fill=accent/60 r=2:lt1; \
         lastRow bold fill=accent/40 t=2:lt1; \
         seCell l=none; \
         swCell r=none; \
         firstRow bold fill=dk1 b=2:lt1; \
         neCell l=none; \
         nwCell r=none",
    },
    Family {
        name: "Dark Style 2",
        base: SchemeSlot::Dk1,
        ids: &[
            (0, "{5202B0CA-FC54-4496-8BCA-5EF66A818D29}"),
            (1, "{0660B408-B3CF-4A94-85FC-2B1E0A45F4A2}"),
            (3, "{91EBBBCC-DAD2-459C-BE2E-F6DE35CF9A28}"),
            (5, "{46F890A9-2807-4EBB-B81D-B2AA78EC7F39}"),
        ],
        parts: "wholeTbl text=dk1 fill=accent%20 lrtbhv=none; \
         band1H fill=accent%40; \
         band1V fill=accent%40; \
         lastCol bold; \
         firstCol bold; \
         lastRow bold fill=accent%20 t=4dbl:dk1; \
         firstRow bold text=lt1 fill=accentB",
    },
];

const ACCENTS: [SchemeSlot; 6] =
    [SchemeSlot::Accent1, SchemeSlot::Accent2, SchemeSlot::Accent3, SchemeSlot::Accent4, SchemeSlot::Accent5, SchemeSlot::Accent6];

/// The built-in style with this id.
pub fn builtin_style(id: &str) -> Option<&'static TableStyleDef> {
    static ALL: OnceLock<Vec<TableStyleDef>> = OnceLock::new();
    let all = ALL.get_or_init(|| FAMILIES.iter().flat_map(|f| f.ids.iter().map(|(accent, id)| build(f, usize::from(*accent), id))).collect());
    all.iter().find(|d| d.id.eq_ignore_ascii_case(id))
}

fn build(f: &Family, accent: usize, id: &str) -> TableStyleDef {
    let slot = |i: usize| i.checked_sub(1).and_then(|i| ACCENTS.get(i)).copied().unwrap_or(f.base);
    let colours = (slot(accent), slot(if accent == 0 { 0 } else { accent + 1 }));
    let mut def = TableStyleDef { id: id.into(), name: f.name.into(), ..Default::default() };
    if accent > 0 {
        def.name += &format!(" - Accent {accent}");
    }
    for part in f.parts.split(';') {
        let mut words = part.split_whitespace();
        let name = words.next().unwrap_or("");
        let style = part_style(words, colours);
        match TablePart::from_xml(name) {
            Some(p) => def.parts.push((p, style)),
            None => def.background = Some(style),
        }
    }
    def
}

fn part_style<'a>(words: impl Iterator<Item = &'a str>, colours: (SchemeSlot, SchemeSlot)) -> TablePartStyle {
    let mut out = TablePartStyle::default();
    for word in words {
        let (key, value) = word.split_once('=').unwrap_or((word, ""));
        let (size, last) = value.split_once(':').unwrap_or(("", value));
        let colour = colour(last, colours);
        match key {
            "bold" => out.bold = Some(true),
            "text" => out.text_color = Some(colour),
            "fill" => out.fill = Some(if value == "none" { Fill::None } else { Fill::solid(colour) }),
            "theme" => out.fill_ref = Some((size.parse().unwrap_or(1), colour)),
            sides => {
                let border = if value == "none" {
                    TableBorder::Line { line: Line::none() }
                } else if let Some(idx) = size.strip_prefix("theme") {
                    TableBorder::Ref { idx: idx.parse().unwrap_or(1), color: colour }
                } else {
                    let double = size.strip_suffix("dbl");
                    let mut line = Line::solid(colour, double.unwrap_or(size).parse().unwrap_or(1.0));
                    line.compound = double.map(|_| crate::style::Compound::Double);
                    TableBorder::Line { line }
                };
                for (slot, _) in out.borders.iter_mut().zip("lrtbhv".chars()).filter(|(_, side)| sides.contains(*side)) {
                    *slot = Some(border.clone());
                }
            }
        }
    }
    out
}

fn colour(word: &str, (accent, second): (SchemeSlot, SchemeSlot)) -> ColorRef {
    let at = word.find(['%', '/', '~']).unwrap_or(word.len());
    let (name, change) = word.split_at(at);
    let slot = match name {
        "accent" => accent,
        "accentB" => second,
        "lt1" => SchemeSlot::Lt1,
        "bg1" => SchemeSlot::Bg1,
        "tx1" => SchemeSlot::Tx1,
        _ => SchemeSlot::Dk1,
    };
    let mut out = ColorRef::scheme(slot);
    let kind = change.chars().next();
    let amount = change.get(1..).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0) * 1000;
    out.mods.extend(match kind {
        Some('%') => Some(ColorTransform::Tint(amount)),
        Some('/') => Some(ColorTransform::Shade(amount)),
        Some('~') => Some(ColorTransform::Alpha(amount)),
        _ => None,
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_built_in_style_has_its_own_parts_and_colour() {
        let ids: Vec<_> = FAMILIES.iter().flat_map(|f| f.ids).collect();
        assert_eq!(ids.len(), 74);
        // Light Style 2 - Accent 6: a filled header and lines between the rows.
        let s = builtin_style("{912c8c85-51f0-491e-9774-3900afef0fd7}").expect("built in");
        assert_eq!(s.name, "Light Style 2 - Accent 6");
        let accent = ColorRef::scheme(SchemeSlot::Accent6);
        assert_eq!(s.part(TablePart::FirstRow).and_then(|p| p.fill_ref.clone()), Some((1, accent.clone())));
        let whole = s.part(TablePart::WholeTbl).expect("whole table");
        assert_eq!(whole.fill, Some(Fill::None));
        assert_eq!(whole.borders[2], Some(TableBorder::Ref { idx: 1, color: accent }));
        assert_eq!(whole.borders[4], Some(TableBorder::Line { line: Line::none() }));
        // Dark Style 2 pairs two accents.
        let s = builtin_style("{91EBBBCC-DAD2-459C-BE2E-F6DE35CF9A28}").expect("built in");
        assert_eq!(s.part(TablePart::FirstRow).and_then(|p| p.fill.clone()), Some(Fill::solid(ColorRef::scheme(SchemeSlot::Accent4))));
        assert!(builtin_style("{00000000-0000-0000-0000-000000000000}").is_none());
    }
}
