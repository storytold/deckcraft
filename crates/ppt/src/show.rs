//! How the presentation is shown, and its named selections of slides ([MS-PPT] §2.4.17).

use std::collections::HashMap;

use deckcraft_color::Rgba;
use deckcraft_model::{CustomShow, ShowSettings, SlideId};

use crate::doc::{cstring, rt};
use crate::record::Rec;

/// How the presentation is shown (`SlideShowDocInfoAtom`).
pub fn settings(document: &Rec) -> Option<ShowSettings> {
    let info = document.child(rt::SLIDE_SHOW_DOC_INFO)?;
    let flags = info.u16(76)?;
    let on = |bit: u16| flags & (1 << bit) != 0;
    let named = || Some(cstring(info.data.get(12..76)?)).filter(|name| !name.is_empty());
    let range = || info.u16(8).zip(info.u16(10)).filter(|&(from, to)| from > 0 && to >= from).map(|(from, to)| (from.into(), to.into()));
    let mut out = ShowSettings {
        use_timings: on(0),
        without_animation: on(1),
        range: on(2).then(range).flatten(),
        custom_show: (on(3) && !on(2)).then(named).flatten(),
        without_narration: on(6),
        loop_until_esc: on(7),
        ..Default::default()
    };
    if on(4) || on(5) {
        out.show_type = if on(5) { "kiosk" } else { "browsed" }.into();
    }
    // A `ColorIndexStruct` with a colour of its own, not one of the scheme's.
    if info.u8(3) == Some(0xFE)
        && let (Some(r), Some(g), Some(b)) = (info.u8(0), info.u8(1), info.u8(2))
    {
        out.pen_color = Rgba::rgb(r, g, b);
    }
    Some(out)
}

/// The named selections of slides (`NamedShowsContainer`). Slides that are not in the file are left
/// out, and so is a selection with none.
pub fn custom_shows(document: &Rec, slides: &HashMap<u32, SlideId>) -> Vec<CustomShow> {
    let Some(list) = document.child(rt::NAMED_SHOWS) else { return vec![] };
    let show = |r: Rec| {
        let name = cstring(r.child(rt::CSTRING)?.data);
        let ids = r.child(rt::NAMED_SHOW_SLIDES)?;
        let slides: Vec<SlideId> = (0..ids.data.len() / 4).filter_map(|i| slides.get(&ids.u32(i * 4)?).copied()).collect();
        (!slides.is_empty()).then_some(CustomShow { name, slides })
    };
    list.children_of(rt::NAMED_SHOW).filter_map(show).collect()
}
