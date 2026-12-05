//! Animation effects and slide transitions in OpenDocument terms: SMIL transition filters and the
//! `presentation:preset-id` names office suites show, shared by the .odp reader and writer.

use deckcraft_model::anim::AnimClass;

/// Effect id, class and preset name (the `presentation:preset-id` after its class prefix).
const PRESETS: &[(&str, AnimClass, &str)] = &[
    ("appear", AnimClass::Entrance, "appear"),
    ("fade", AnimClass::Entrance, "fade-in"),
    ("fly", AnimClass::Entrance, "fly-in"),
    ("float", AnimClass::Entrance, "ascend"),
    ("float", AnimClass::Entrance, "descend"),
    ("split", AnimClass::Entrance, "split"),
    ("wipe", AnimClass::Entrance, "wipe"),
    ("circle", AnimClass::Entrance, "circle"),
    ("shape", AnimClass::Entrance, "plus"),
    ("wheel", AnimClass::Entrance, "wheel"),
    ("randomBars", AnimClass::Entrance, "random-bars"),
    ("grow", AnimClass::Entrance, "turn-and-grow"),
    ("zoom", AnimClass::Entrance, "fade-in-and-zoom"),
    ("swivel", AnimClass::Entrance, "fade-in-and-swivel"),
    ("bounce", AnimClass::Entrance, "bounce"),
    ("blinds", AnimClass::Entrance, "venetian-blinds"),
    ("box", AnimClass::Entrance, "box"),
    ("checkerboard", AnimClass::Entrance, "checkerboard"),
    ("diamond", AnimClass::Entrance, "diamond"),
    ("dissolve", AnimClass::Entrance, "dissolve-in"),
    ("peek", AnimClass::Entrance, "peek-in"),
    ("strips", AnimClass::Entrance, "diagonal-squares"),
    ("expand", AnimClass::Entrance, "expand"),
    ("rise", AnimClass::Entrance, "rise-up"),
    ("spinner", AnimClass::Entrance, "spin-in"),
    ("pulse", AnimClass::Emphasis, "flash-bulb"),
    ("colorPulse", AnimClass::Emphasis, "flicker"),
    ("teeter", AnimClass::Emphasis, "teeter"),
    ("spin", AnimClass::Emphasis, "spin"),
    ("growShrink", AnimClass::Emphasis, "grow-and-shrink"),
    ("desaturate", AnimClass::Emphasis, "desaturate"),
    ("darken", AnimClass::Emphasis, "darken"),
    ("lighten", AnimClass::Emphasis, "lighten"),
    ("transparency", AnimClass::Emphasis, "transparency"),
    ("objectColor", AnimClass::Emphasis, "color-blend"),
    ("complementaryColor", AnimClass::Emphasis, "complementary-color"),
    ("lineColor", AnimClass::Emphasis, "line-color"),
    ("fillColor", AnimClass::Emphasis, "fill-color"),
    ("fontColor", AnimClass::Emphasis, "font-color"),
    ("underline", AnimClass::Emphasis, "reveal-underline"),
    ("boldFlash", AnimClass::Emphasis, "bold-flash"),
    ("wave", AnimClass::Emphasis, "wave"),
    ("disappear", AnimClass::Exit, "disappear"),
    ("fadeOut", AnimClass::Exit, "fade-out"),
    ("flyOut", AnimClass::Exit, "fly-out"),
    ("floatOut", AnimClass::Exit, "descend"),
    ("floatOut", AnimClass::Exit, "ascend"),
    ("splitOut", AnimClass::Exit, "split"),
    ("wipeOut", AnimClass::Exit, "wipe"),
    ("shapeOut", AnimClass::Exit, "circle"),
    ("wheelOut", AnimClass::Exit, "wheel"),
    ("randomBarsOut", AnimClass::Exit, "random-bars"),
    ("shrinkTurn", AnimClass::Exit, "turn-and-grow"),
    ("zoomOut", AnimClass::Exit, "fade-out-and-zoom"),
    ("swivelOut", AnimClass::Exit, "fade-out-and-swivel"),
    ("bounceOut", AnimClass::Exit, "bounce"),
    ("dissolveOut", AnimClass::Exit, "dissolve"),
    ("blindsOut", AnimClass::Exit, "venetian-blinds"),
    ("boxOut", AnimClass::Exit, "box"),
    ("checkerboardOut", AnimClass::Exit, "checkerboard"),
    ("diamondOut", AnimClass::Exit, "diamond"),
    ("peekOut", AnimClass::Exit, "peek-out"),
    ("stripsOut", AnimClass::Exit, "diagonal-squares"),
    ("sinkDown", AnimClass::Exit, "sink-down"),
    ("spinnerOut", AnimClass::Exit, "spin-out"),
    ("contract", AnimClass::Exit, "contract"),
    ("lines", AnimClass::Path, "up"),
    ("arcs", AnimClass::Path, "arc-down"),
    ("turns", AnimClass::Path, "turn-up"),
    ("shapes", AnimClass::Path, "circle"),
    ("loops", AnimClass::Path, "curvy-right"),
    ("diagonalDownRight", AnimClass::Path, "diagonal-down-right"),
    ("diagonalUpRight", AnimClass::Path, "diagonal-up-right"),
    ("zigzag", AnimClass::Path, "zigzag"),
    ("sineWave", AnimClass::Path, "sine-wave"),
    ("pathWave", AnimClass::Path, "wave"),
    ("decayingWave", AnimClass::Path, "decaying-wave"),
    ("heartbeat", AnimClass::Path, "heartbeat"),
    ("sCurve1", AnimClass::Path, "s-curve-1"),
    ("sCurve2", AnimClass::Path, "s-curve-2"),
    ("stairsDown", AnimClass::Path, "stairs-down"),
    ("bounceRight", AnimClass::Path, "bounce-right"),
    ("bounceLeft", AnimClass::Path, "bounce-left"),
    ("spiralRight", AnimClass::Path, "spiral-right"),
    ("spiralLeft", AnimClass::Path, "spiral-left"),
    ("spring", AnimClass::Path, "spring"),
    ("funnel", AnimClass::Path, "funnel"),
    ("swoosh", AnimClass::Path, "swoosh"),
    ("star4", AnimClass::Path, "4-point-star"),
    ("star5", AnimClass::Path, "5-point-star"),
    ("star6", AnimClass::Path, "6-point-star"),
    ("star8", AnimClass::Path, "8-point-star"),
    ("heart", AnimClass::Path, "heart"),
    ("crescentMoon", AnimClass::Path, "crescent-moon"),
    ("teardrop", AnimClass::Path, "teardrop"),
    ("football", AnimClass::Path, "oval"),
    ("plusPath", AnimClass::Path, "clover"),
    ("rightTriangle", AnimClass::Path, "right-triangle"),
    ("curvedSquare", AnimClass::Path, "curved-square"),
    ("figure8Horizontal", AnimClass::Path, "horizontal-figure-8"),
    ("figure8Vertical", AnimClass::Path, "vertical-figure-8"),
    ("loopDeLoop", AnimClass::Path, "loop-de-loop"),
    ("bean", AnimClass::Path, "bean"),
    ("peanut", AnimClass::Path, "peanut"),
    ("neutron", AnimClass::Path, "neutron"),
    ("customPath", AnimClass::Path, "custom"),
];

/// Effect options and the `presentation:preset-sub-type` each is written as.
const SUBTYPES: &[(&[&str], &[(&str, &str)])] = &[
    (
        &["fly", "flyOut"],
        &[
            ("b", "from-bottom"),
            ("lb", "from-bottom-left"),
            ("l", "from-left"),
            ("lt", "from-top-left"),
            ("t", "from-top"),
            ("rt", "from-top-right"),
            ("r", "from-right"),
            ("rb", "from-bottom-right"),
        ],
    ),
    (&["wipe", "wipeOut", "peek", "peekOut"], &[("b", "from-bottom"), ("l", "from-left"), ("t", "from-top"), ("r", "from-right")]),
    (&["split", "splitOut"], &[("horzIn", "vertical-in"), ("horzOut", "horizontal-out"), ("vertIn", "horizontal-in"), ("vertOut", "vertical-out")]),
    (&["wheel", "wheelOut"], &[("1", "1"), ("2", "2"), ("3", "3"), ("4", "4"), ("8", "8")]),
    (&["randomBars", "randomBarsOut", "blinds", "blindsOut", "swivel", "swivelOut"], &[("horz", "vertical"), ("vert", "horizontal")]),
    (&["zoom", "zoomOut", "box", "boxOut", "circle", "diamond", "diamondOut"], &[("in", "in"), ("out", "out")]),
    (&["shapeOut"], &[("circleIn", "in"), ("circleOut", "out")]),
    (&["shape"], &[("plusIn", "in"), ("plusOut", "out")]),
    (&["checkerboard", "checkerboardOut"], &[("across", "across"), ("down", "downward")]),
    (&["strips", "stripsOut"], &[("lu", "left-to-top"), ("ru", "right-to-top"), ("ld", "left-to-bottom"), ("rd", "right-to-bottom")]),
    (&["lines", "arcs", "turns"], &[("down", "4"), ("up", "1"), ("right", "2"), ("left", "8")]),
];

fn class_prefix(c: AnimClass) -> Option<&'static str> {
    Some(match c {
        AnimClass::Entrance => "ooo-entrance-",
        AnimClass::Exit => "ooo-exit-",
        AnimClass::Emphasis => "ooo-emphasis-",
        AnimClass::Path => "ooo-motionpath-",
        AnimClass::Media => return None,
    })
}

/// The `presentation:preset-class` of a class.
pub fn class_name(c: AnimClass) -> Option<&'static str> {
    Some(match c {
        AnimClass::Entrance => "entrance",
        AnimClass::Exit => "exit",
        AnimClass::Emphasis => "emphasis",
        AnimClass::Path => "motion-path",
        AnimClass::Media => "media-call",
    })
}

/// The class a `presentation:preset-class` names.
pub fn class_of(name: &str) -> Option<AnimClass> {
    Some(match name {
        "entrance" => AnimClass::Entrance,
        "exit" => AnimClass::Exit,
        "emphasis" => AnimClass::Emphasis,
        "motion-path" => AnimClass::Path,
        "media-call" => AnimClass::Media,
        _ => return None,
    })
}

/// The `shape` entrance draws a circle, box or diamond as those effects do; the writer names it so.
fn canonical<'a>(effect: &'a str, option: &'a str) -> (&'a str, &'a str) {
    match (effect, option) {
        ("shape", "circleIn") => ("circle", "in"),
        ("shape", "circleOut") => ("circle", "out"),
        ("shape", "boxIn") => ("box", "in"),
        ("shape", "boxOut") => ("box", "out"),
        ("shape", "diamondIn") => ("diamond", "in"),
        ("shape", "diamondOut") => ("diamond", "out"),
        ("shape", "") => ("circle", "in"),
        _ => (effect, option),
    }
}

/// Can an .odp file keep this effect?
pub fn effect_supported(effect: &str) -> bool {
    PRESETS.iter().any(|p| p.0 == effect) || media_command(effect).is_some()
}

/// The `anim:command` a media effect runs.
pub fn media_command(effect: &str) -> Option<&'static str> {
    Some(match effect {
        "play" => "play",
        "pause" => "togglepause",
        "stop" => "stop",
        _ => return None,
    })
}

/// The media effect an `anim:command` names.
pub fn media_effect(command: &str) -> Option<&'static str> {
    Some(match command {
        "play" => "play",
        "togglepause" => "pause",
        "stop" | "stopaudio" => "stop",
        _ => return None,
    })
}

/// The effects an .odp file keeps.
pub fn effects() -> impl Iterator<Item = &'static str> {
    let mut seen: Vec<&str> = Vec::new();
    PRESETS.iter().map(|p| p.0).chain(["play", "pause", "stop"]).filter(move |e| {
        let new = !seen.contains(e);
        seen.push(e);
        new
    })
}

/// `presentation:preset-id` and `presentation:preset-sub-type` for an effect.
pub fn preset(effect: &str, class: AnimClass, option: &str) -> Option<(String, Option<&'static str>)> {
    let (effect, option) = canonical(effect, option);
    let prefix = class_prefix(class)?;
    let name = match (effect, option) {
        ("float", "d") | ("floatOut", "u") => "descend",
        ("float", _) | ("floatOut", _) => "ascend",
        _ => PRESETS.iter().find(|p| p.0 == effect && p.1 == class)?.2,
    };
    let sub = SUBTYPES.iter().find(|s| s.0.contains(&effect)).and_then(|s| s.1.iter().find(|o| o.0 == option)).map(|o| o.1);
    Some((format!("{prefix}{name}"), sub))
}

/// Effect and option for a `presentation:preset-id` and sub-type, when the name is a known one.
pub fn effect_of(class: AnimClass, preset_id: &str, sub: Option<&str>) -> Option<(&'static str, String)> {
    let name = preset_id.strip_prefix(class_prefix(class)?)?;
    let effect = PRESETS.iter().find(|p| p.1 == class && p.2 == name)?.0;
    let option = match (effect, name) {
        ("float", "descend") | ("floatOut", "ascend") => "d".to_string(),
        ("float", _) | ("floatOut", _) => "u".to_string(),
        _ => sub
            .and_then(|s| SUBTYPES.iter().find(|t| t.0.contains(&effect)).and_then(|t| t.1.iter().find(|o| o.1 == s)).map(|o| o.0.to_string()))
            .unwrap_or_default(),
    };
    Some((effect, option))
}

/// The SMIL transition filter (`smil:type`, `smil:subtype`, reversed) an effect reveals or hides
/// its shape with.
pub fn filter(effect: &str, option: &str) -> (&'static str, &'static str, bool) {
    let (effect, option) = canonical(effect, option);
    let base = effect.strip_suffix("Out").unwrap_or(effect);
    match base {
        "wipe" => match option {
            "t" => ("barWipe", "topToBottom", true),
            "l" => ("barWipe", "leftToRight", true),
            "r" => ("barWipe", "leftToRight", false),
            _ => ("barWipe", "topToBottom", false),
        },
        "split" => match option {
            "horzOut" => ("barnDoorWipe", "horizontal", false),
            "vertIn" => ("barnDoorWipe", "vertical", true),
            "vertOut" => ("barnDoorWipe", "vertical", false),
            _ => ("barnDoorWipe", "horizontal", true),
        },
        "randomBars" => ("randomBarWipe", if option == "vert" { "vertical" } else { "horizontal" }, false),
        "blinds" => ("blindsWipe", if option == "vert" { "vertical" } else { "horizontal" }, false),
        "box" => ("irisWipe", "rectangle", option != "out"),
        "circle" | "shape" if effect == "shape" && option.starts_with("plus") => ("fourBoxWipe", "cornersIn", option == "plusOut"),
        "circle" | "shape" => ("ellipseWipe", "horizontal", !option.ends_with("ut")),
        "diamond" => ("irisWipe", "diamond", option != "out"),
        "checkerboard" => ("checkerBoardWipe", if option == "down" { "down" } else { "across" }, false),
        "dissolve" => ("dissolve", "defaultSubtype", false),
        "wheel" => (
            "pinWheelWipe",
            match option {
                "2" => "twoBladeVertical",
                "3" => "threeBlade",
                "4" => "fourBlade",
                "8" => "eightBlade",
                _ => "oneBlade",
            },
            false,
        ),
        "strips" => match option {
            "ru" => ("waterfallWipe", "horizontalRight", true),
            "ld" => ("waterfallWipe", "horizontalRight", false),
            "rd" => ("waterfallWipe", "horizontalLeft", false),
            _ => ("waterfallWipe", "horizontalLeft", true),
        },
        "peek" => (
            "slideWipe",
            match option {
                "t" => "fromTop",
                "l" => "fromLeft",
                "r" => "fromRight",
                _ => "fromBottom",
            },
            false,
        ),
        _ => ("fade", "crossfade", false),
    }
}

/// Slide transitions: kind, option, `smil:type`, `smil:subtype`, reversed, `smil:fadeColor`.
const TRANSITIONS: &[(&str, &str, &str, &str, bool, Option<&str>)] = &[
    ("fade", "smoothly", "fade", "crossfade", false, None),
    ("fade", "throughBlack", "fade", "fadeOverColor", false, Some("#000000")),
    ("flash", "", "fade", "fadeOverColor", false, Some("#ffffff")),
    ("push", "u", "pushWipe", "fromBottom", false, None),
    ("push", "d", "pushWipe", "fromTop", false, None),
    ("push", "l", "pushWipe", "fromLeft", false, None),
    ("push", "r", "pushWipe", "fromRight", false, None),
    ("wipe", "r", "barWipe", "leftToRight", false, None),
    ("wipe", "l", "barWipe", "leftToRight", true, None),
    ("wipe", "u", "barWipe", "topToBottom", true, None),
    ("wipe", "d", "barWipe", "topToBottom", false, None),
    ("wipe", "ru", "diagonalWipe", "topRight", false, None),
    ("wipe", "lu", "diagonalWipe", "topLeft", false, None),
    ("wipe", "rd", "diagonalWipe", "topRight", true, None),
    ("wipe", "ld", "diagonalWipe", "topLeft", true, None),
    ("split", "vertOut", "barnDoorWipe", "vertical", false, None),
    ("split", "vertIn", "barnDoorWipe", "vertical", true, None),
    ("split", "horzOut", "barnDoorWipe", "horizontal", false, None),
    ("split", "horzIn", "barnDoorWipe", "horizontal", true, None),
    ("cut", "throughBlack", "barWipe", "fadeOverColor", false, Some("#000000")),
    ("randomBar", "vert", "randomBarWipe", "vertical", false, None),
    ("randomBar", "horz", "randomBarWipe", "horizontal", false, None),
    ("shape", "circle", "ellipseWipe", "circle", false, None),
    ("shape", "diamond", "irisWipe", "diamond", false, None),
    ("shape", "plus", "fourBoxWipe", "cornersOut", false, None),
    ("shape", "in", "irisWipe", "rectangle", true, None),
    ("shape", "out", "irisWipe", "rectangle", false, None),
    ("uncover", "l", "slideWipe", "fromLeft", true, None),
    ("uncover", "r", "slideWipe", "fromRight", true, None),
    ("uncover", "u", "slideWipe", "fromBottom", true, None),
    ("uncover", "d", "slideWipe", "fromTop", true, None),
    ("uncover", "lu", "slideWipe", "fromBottomRight", true, None),
    ("uncover", "ru", "slideWipe", "fromBottomLeft", true, None),
    ("uncover", "ld", "slideWipe", "fromTopRight", true, None),
    ("uncover", "rd", "slideWipe", "fromTopLeft", true, None),
    ("cover", "l", "slideWipe", "fromLeft", false, None),
    ("cover", "r", "slideWipe", "fromRight", false, None),
    ("cover", "u", "slideWipe", "fromBottom", false, None),
    ("cover", "d", "slideWipe", "fromTop", false, None),
    ("cover", "lu", "slideWipe", "fromBottomRight", false, None),
    ("cover", "ru", "slideWipe", "fromBottomLeft", false, None),
    ("cover", "ld", "slideWipe", "fromTopRight", false, None),
    ("cover", "rd", "slideWipe", "fromTopLeft", false, None),
    ("fallOver", "l", "miscShapeWipe", "leftToRight", false, None),
    ("dissolve", "", "dissolve", "defaultSubtype", false, None),
    ("checker", "horz", "checkerBoardWipe", "across", false, None),
    ("checker", "vert", "checkerBoardWipe", "down", false, None),
    ("blinds", "vert", "blindsWipe", "vertical", false, None),
    ("blinds", "horz", "blindsWipe", "horizontal", false, None),
    ("clock", "clockwise", "clockWipe", "clockwiseTwelve", false, None),
    ("clock", "counterClockwise", "clockWipe", "clockwiseTwelve", true, None),
    ("clock", "wedge", "fanWipe", "centerTop", false, None),
    ("ripple", "center", "miscShapeWipe", "horizontal", false, None),
    ("honeycomb", "", "miscShapeWipe", "heart", false, None),
    ("glitter", "l", "miscShapeWipe", "diamond", false, None),
    ("vortex", "l", "miscShapeWipe", "vertical", false, None),
    ("cube", "l", "miscShapeWipe", "cornersOut", false, None),
    ("box", "l", "miscShapeWipe", "cornersIn", false, None),
    ("comb", "horz", "pushWipe", "combHorizontal", false, None),
    ("comb", "vert", "pushWipe", "combVertical", false, None),
    ("zoom", "rotate", "zoom", "rotateIn", false, None),
    ("random", "", "random", "", false, None),
];

/// Can an .odp file keep this transition (`none` included)?
pub fn transition_supported(kind: &str) -> bool {
    matches!(kind, "none" | "" | "cut") || TRANSITIONS.iter().any(|t| t.0 == kind)
}

/// The options of `kind` an .odp file keeps; empty when the kind has no options to choose or
/// keeps none.
pub fn transition_options(kind: &str) -> Vec<&'static str> {
    TRANSITIONS.iter().filter(|t| t.0 == kind && !t.1.is_empty()).map(|t| t.1).collect()
}

/// The transitions an .odp file keeps.
pub fn transitions() -> impl Iterator<Item = &'static str> {
    let mut seen: Vec<&str> = vec!["none", "cut"];
    ["none", "cut"].into_iter().chain(TRANSITIONS.iter().map(|t| t.0).filter(move |k| {
        let new = !seen.contains(k);
        seen.push(k);
        new
    }))
}

/// `smil:type`, `smil:subtype`, reversed and fade colour for a transition; `None` when it has none
/// (no transition, a cut) or ODF can't name it.
pub fn transition_smil(kind: &str, option: &str) -> Option<(&'static str, &'static str, bool, Option<&'static str>)> {
    let t = TRANSITIONS.iter().find(|t| t.0 == kind && t.1 == option).or_else(|| TRANSITIONS.iter().find(|t| t.0 == kind && t.0 != "cut"))?;
    Some((t.2, t.3, t.4, t.5))
}

/// The transition kind and option a SMIL filter on a page names.
pub fn transition_of(ty: &str, sub: &str, reverse: bool, fade_color: Option<&str>) -> Option<(&'static str, &'static str)> {
    let white = fade_color.is_some_and(|c| c.eq_ignore_ascii_case("#ffffff"));
    if ty == "fade" && sub == "fadeOverColor" {
        return Some(if white { ("flash", "") } else { ("fade", "throughBlack") });
    }
    TRANSITIONS
        .iter()
        .find(|t| t.2 == ty && t.3 == sub && t.4 == reverse)
        .or_else(|| TRANSITIONS.iter().find(|t| t.2 == ty && t.3 == sub))
        .or_else(|| TRANSITIONS.iter().find(|t| t.2 == ty))
        .map(|t| (t.0, t.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_reads_back_as_itself() {
        use deckcraft_model::anim::ANIMATIONS;
        for (id, _, class, _, _, opts) in ANIMATIONS.iter().filter(|a| effect_supported(a.0) && a.2 != AnimClass::Media) {
            for opt in opts.iter().copied().chain([""]).take(opts.len().max(1)) {
                let (pid, sub) = preset(id, *class, opt).expect("preset");
                let (back, back_opt) = effect_of(*class, &pid, sub).expect("known preset");
                let want = canonical(id, opt);
                // Spin and grow/shrink options come back from the nodes; shapes keep their path.
                let opt_kept = !matches!(*id, "spin" | "growShrink" | "shapes");
                assert_eq!(back, want.0, "{id} {opt} -> {pid} {sub:?}");
                assert!(!opt_kept || back_opt == want.1, "{id} {opt} -> {pid} {sub:?} -> {back_opt}");
            }
        }
    }

    #[test]
    fn every_transition_option_reads_back() {
        for t in TRANSITIONS {
            let (ty, sub, rev, color) = transition_smil(t.0, t.1).expect("smil");
            let back = transition_of(ty, sub, rev, color).expect("known");
            assert_eq!(back, (t.0, t.1));
        }
    }
}
