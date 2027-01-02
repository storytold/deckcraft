//! How a slide comes in and goes, and the named selections of slides ([MS-PPT] §2.4.17, §2.6.6).

use deckcraft_model::Transition;
use deckcraft_model::anim::TRANSITIONS;

use crate::doc::rt;
use crate::record::Rec;

/// A slide's transition and its automatic timing (`SlideShowSlideInfoAtom`), if it has either.
pub fn transition(slide: &Rec) -> Option<Transition> {
    let info = slide.child(rt::SLIDE_SHOW_SLIDE_INFO)?;
    let flags = info.u16(10)?;
    // fManualAdvance and fAutoAdvance.
    let on_click = flags & 0x1 != 0;
    let after = (flags & 0x400 != 0).then(|| info.u32(0)).flatten().filter(|&ms| ms <= MAX_TIME);
    let (kind, option) = effect(info.u8(9)?, info.u8(8)?);
    if kind == "none" && on_click && after.is_none() {
        return None;
    }
    let usual = TRANSITIONS.iter().find(|t| t.0 == kind).map_or(1000, |t| t.3);
    // The three speeds last what they do in a .pptx.
    let duration_ms = match info.u8(12) {
        Some(0) => usual.max(1000),
        Some(1) => 750,
        _ => 500,
    };
    Some(Transition {
        kind: kind.into(),
        option: option.into(),
        duration_ms,
        advance_on_click: on_click,
        advance_after_ms: after,
        ..Default::default()
    })
}

/// Longest wait for the next slide: a day, as a .pptx is read.
const MAX_TIME: u32 = 86_400_000;

/// The transition and its option for an `effectType` and `effectDirection`.
fn effect(kind: u8, direction: u8) -> (&'static str, &'static str) {
    // Sides, then corners, by where things move.
    let to = ["l", "u", "r", "d", "lu", "ru", "ld", "rd"].get(usize::from(direction)).copied().unwrap_or("l");
    let of_two = |first, second| if direction == 1 { second } else { first };
    match kind {
        0 if direction == 1 => ("cut", "throughBlack"),
        1 => ("random", ""),
        2 => ("blinds", of_two("vert", "horz")),
        3 => ("checker", of_two("horz", "vert")),
        4 => ("cover", to),
        5 => ("dissolve", ""),
        6 => ("fade", "throughBlack"),
        7 => ("uncover", to),
        8 => ("randomBar", of_two("horz", "vert")),
        9 | 10 => ("wipe", to),
        11 => ("shape", of_two("out", "in")),
        13 => ("split", ["horzOut", "horzIn", "vertOut", "vertIn"].get(usize::from(direction)).copied().unwrap_or("horzOut")),
        17 => ("shape", "diamond"),
        18 => ("shape", "plus"),
        19 => ("clock", "wedge"),
        20 => ("push", if direction < 4 { to } else { "l" }),
        21 => ("comb", of_two("horz", "vert")),
        22 => ("zoom", "rotate"),
        23 => ("fade", "smoothly"),
        26 => ("clock", "clockwise"),
        27 => ("shape", "circle"),
        _ => ("none", ""),
    }
}
