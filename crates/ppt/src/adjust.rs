//! Shape adjustments: what an OfficeArt shape type's adjust values ([MS-ODRAW] §2.3.6, places in a
//! box of 21600 by 21600 stretched over the shape) are in its DrawingML preset, whose lengths are
//! 100000ths of the shape's shorter side.

use deckcraft_geom::preset::FillMode;
use deckcraft_model::CustomPath;

/// The side of the box adjust values are in.
const SIDE: f64 = 21600.0;
const HALF: f64 = SIDE / 2.0;
const WHOLE: f64 = 100_000.0;

/// The adjust values of the preset for a shape of type `shape_type` that is `w` by `h`. `get` gives
/// the shape's own value `i`, `None` where it has the type's usual one. Empty for the preset's own.
pub fn preset_adj(shape_type: u16, w: f64, h: f64, get: impl Fn(usize) -> Option<i32>) -> Vec<f64> {
    let short = w.min(h);
    // How many times the shorter side the width and the height are.
    let (wide, tall) = if short > 0.0 { (w / short, h / short) } else { (1.0, 1.0) };
    let a = |i: usize, usual: i32| f64::from(get(i).unwrap_or(usual));
    let part = |v: f64| v / SIDE * WHOLE;
    let clear = |v: f64| part(SIDE - v);
    // The thickness of something centred that starts at `v`.
    let centred = |v: f64| part(SIDE - 2.0 * v);
    let angle = |v: f64| (v / 65536.0).rem_euclid(360.0) * 60_000.0;
    let own = || (0..8).any(|i| get(i).is_some());
    match shape_type {
        // Measured on the shorter side, as in the preset.
        2 | 10 | 11 | 16 | 21 | 23 | 84 | 97 | 98 | 183 | 184 | 185 | 186 if get(0).is_some() => vec![part(a(0, 0)).clamp(0.0, WHOLE)],
        5 | 34 | 38 if get(0).is_some() => vec![part(a(0, 0))],
        35 | 39 if own() => vec![part(a(0, 10800)), part(a(1, 10800))],
        36 | 40 if own() => vec![part(a(0, 10800)), part(a(1, 10800)), part(a(2, 10800))],
        7 | 9 => vec![part(a(0, 5400)) * wide],
        15 | 55 => vec![clear(a(0, 16200)) * wide],
        22 => vec![part(a(0, 5400)) * tall],
        // Arrows: where the head starts, then where the shaft does across.
        13 | 93 | 94 => vec![centred(a(1, 5400)), clear(a(0, 16200)) * wide],
        66 => vec![centred(a(1, 5400)), part(a(0, 5400)) * wide],
        67 => vec![centred(a(1, 5400)), clear(a(0, 16200)) * tall],
        68 => vec![centred(a(1, 5400)), part(a(0, 5400)) * tall],
        69 => vec![centred(a(1, 5400)), part(a(0, 4320)) * wide],
        70 => vec![centred(a(0, 5400)), part(a(1, 4320)) * tall],
        76 => vec![centred(a(1, 8640)), centred(a(0, 6480)) / 2.0, part(a(2, 4320))],
        // Boxes with an arrow: the box's edge, the head's side, where the head starts, the shaft's side.
        77 => vec![centred(a(3, 8100)) * tall, centred(a(1, 5400)) / 2.0 * tall, part(a(2, 3600)) * wide, clear(a(0, 7200))],
        78 => vec![centred(a(3, 8100)) * tall, centred(a(1, 5400)) / 2.0 * tall, clear(a(2, 18000)) * wide, part(a(0, 14400))],
        79 => vec![centred(a(3, 8100)) * wide, centred(a(1, 5400)) / 2.0 * wide, part(a(2, 3600)) * tall, clear(a(0, 7200))],
        80 => vec![centred(a(3, 8100)) * wide, centred(a(1, 5400)) / 2.0 * wide, clear(a(2, 18000)) * tall, part(a(0, 14400))],
        81 => vec![centred(a(3, 8100)) * tall, centred(a(1, 5400)) / 2.0 * tall, part(a(2, 2700)) * wide, centred(a(0, 5400))],
        82 => vec![centred(a(3, 8100)) * wide, centred(a(1, 5400)) / 2.0 * wide, part(a(2, 2700)) * tall, centred(a(0, 5400))],
        // Curved arrows: the head's near side, the shaft's far side, where the head starts.
        102..=105 => {
            let (near, far) = (a(0, 12960), a(1, 19440));
            let (across, along) = if shape_type < 104 { (tall, wide) } else { (wide, tall) };
            let head = match shape_type {
                102 | 105 => clear(a(2, 14400)),
                _ => part(a(2, 7200)),
            };
            vec![part(2.0 * far - near - SIDE) * across, clear(near) * across, head * along]
        }
        // Callouts: the point, from the middle.
        61..=63 | 106 => vec![part(a(0, 1350) - HALF), part(a(1, 25920) - HALF)],
        // Line callouts have the line's points from its far end, across before down.
        41 | 44 | 47 | 50 | 178..=181 if own() => vec![part(a(3, 4050)), part(a(2, -1800)), part(a(1, 24300)), part(a(0, -8280))],
        42 | 45 | 48 | 51 if own() => {
            [(5, 4050), (4, -1800), (3, 4050), (2, -3600), (1, 24300), (0, -10080)].map(|(i, usual)| part(a(i, usual))).to_vec()
        }
        43 | 46 | 49 | 52 if own() => {
            let points = [(7, 4050), (6, 23400), (5, 4050), (4, 25200), (3, 21600), (2, 25200), (1, 24400), (0, 23400)];
            points.map(|(i, usual)| part(a(i, usual))).to_vec()
        }
        53 => vec![part(a(1, 2700)), centred(a(0, 5400))],
        54 => vec![clear(a(1, 18900)), centred(a(0, 5400))],
        107 => vec![part(a(1, 5400)), centred(a(0, 5400)), clear(a(2, 18900))],
        108 => vec![clear(a(1, 16200)), centred(a(0, 5400)), part(a(2, 2700))],
        57 => vec![part(a(0, 2700))],
        // Stars: how far in the inner corners are.
        58 => vec![part(HALF - a(0, 2538))],
        59 | 60 | 92 => vec![part(HALF - a(0, 2700))],
        187 => vec![part(HALF - a(0, 8100))],
        64 => vec![part(a(0, 2809)), part(a(1, 10800) - HALF)],
        188 => vec![part(a(0, 1404)), part(a(1, 10800) - HALF)],
        65 => vec![clear(a(0, 18900))],
        85 | 86 => vec![part(a(0, 1800)) * tall],
        87 | 88 => vec![part(a(0, 1800)) * tall, part(a(1, 10800))],
        95 => {
            let from = a(0, 180 << 16);
            vec![angle(from), angle(f64::from(180 << 16) - from), part(HALF - a(1, 5400))]
        }
        96 if own() => vec![part(a(0, 17520) - 16515.0)],
        _ => vec![],
    }
}

/// The outline of a type the presets have no equal of, in the size of the box it is in: a trapezoid,
/// which is wider at the top, an arc, which fills its box, or an arrow that turns round.
pub fn outline(shape_type: u16, get: impl Fn(usize) -> Option<i32>, right: Option<u32>, bottom: Option<u32>) -> Option<Vec<CustomPath>> {
    let a = |i: usize, usual: i32| f64::from(get(i).unwrap_or(usual));
    let path = |d: String| CustomPath { w: SIDE, h: SIDE, d, ..Default::default() };
    match shape_type {
        8 => {
            let x = a(0, 5400).clamp(0.0, HALF);
            Some(vec![path(format!("M 0 0 L {x} {SIDE} L {} {SIDE} L {SIDE} 0 Z", SIDE - x))])
        }
        19 => {
            // Part of a circle as big as the box, whose middle is where the last two values say.
            let (from, to) = (a(0, -90 << 16) / 65536.0, a(1, 0) / 65536.0);
            let (x, y) = (a(2, 0), a(3, 21600));
            let line = curve(&around((x, y), SIDE, from, to), 'M');
            let side = |v: Option<u32>| v.map_or(SIDE, |v| f64::from(v as i32)).max(1.0);
            let (w, h) = (side(right), side(bottom));
            // What it holds goes to the middle; only the arc has a line.
            let slice = CustomPath { w, h, d: format!("{line}L {x} {y} Z"), stroke: false, ..Default::default() };
            Some(vec![slice, CustomPath { w, h, d: line, fill: FillMode::None, ..Default::default() }])
        }
        99 => {
            let (from, to) = (a(0, -180 << 16) / 65536.0, a(1, 0) / 65536.0);
            let inner = a(2, 5400).clamp(0.0, HALF);
            let (centre, middle) = ((HALF, HALF), (HALF + inner) / 2.0);
            // The head reaches a quarter of the radius past the edge, and as far ahead as to its sides.
            let half = HALF * 1.25 - middle;
            let on = |r: f64| around(centre, r, to, to).first().copied().unwrap_or(centre);
            let (sin, cos) = to.to_radians().sin_cos();
            let point = (on(middle).0 - sin * half, on(middle).1 + cos * half);
            let mut back = around(centre, inner, from, to);
            back.reverse();
            let head = curve(&[on(middle + half), point, on(middle - half)], 'L');
            Some(vec![path(format!("{}{head}{}Z", curve(&around(centre, HALF, from, to), 'M'), curve(&back, 'L')))])
        }
        _ => None,
    }
}

/// Points round `centre` from one angle clockwise to another, in degrees.
pub fn around(centre: (f64, f64), r: f64, from: f64, to: f64) -> Vec<(f64, f64)> {
    let turn = (to - from).rem_euclid(360.0);
    let steps = (turn / 3.0).ceil().max(1.0);
    let at = |i: f64| (from + turn * i / steps).to_radians().sin_cos();
    (0..=steps as usize).map(|i| at(i as f64)).map(|(sin, cos)| (centre.0 + r * cos, centre.1 + r * sin)).collect()
}

/// A path through `points`, moving (`M`) or going on (`L`) to the first.
fn curve(points: &[(f64, f64)], first: char) -> String {
    points.iter().enumerate().map(|(i, (x, y))| format!("{} {x:.1} {y:.1} ", if i == 0 { first } else { 'L' })).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A long arrow's head is a part of its length in the file, and a part of its height in the preset.
    #[test]
    fn an_arrows_head_keeps_its_length() {
        let head = |shape_type: u16, w: f64, h: f64, at: i32| preset_adj(shape_type, w, h, |i| (i == 0).then_some(at))[1] / WHOLE * w.min(h);
        assert_eq!(head(13, 400.0, 100.0, 16200), 100.0);
        assert_eq!(head(66, 400.0, 100.0, 5400), 100.0);
        assert_eq!(head(67, 100.0, 400.0, 16200), 100.0);
        assert_eq!(head(68, 100.0, 400.0, 2700), 50.0);
    }

    /// A ribbon that goes up has its fold from the top, and one that goes down from the foot.
    #[test]
    fn a_ribbons_fold_keeps_its_height() {
        let fold = |shape_type: u16, at: i32| preset_adj(shape_type, 300.0, 100.0, |i| (i == 1).then_some(at))[0];
        for (shape_type, at) in [(53, 3600), (54, 18000)] {
            assert!((fold(shape_type, at) - 16_666.67).abs() < 0.01, "{shape_type}");
        }
    }

    #[test]
    fn a_callout_points_where_it_did() {
        // The point's place, from the middle of the shape, in parts of its size.
        let at = |x: i32, y: i32| preset_adj(62, 200.0, 100.0, |i| [x, y].get(i).copied());
        assert_eq!(at(0, 0), [-50_000.0, -50_000.0]);
        assert_eq!(at(21600, 10800), [50_000.0, 0.0]);
        let usual = preset_adj(62, 200.0, 100.0, |_| None);
        assert!(usual[0] < 0.0 && usual[1] > 50_000.0, "below, to the left: {usual:?}");
    }

    #[test]
    fn an_arc_fills_its_box() {
        let paths = outline(19, |_| None, None, None).unwrap_or_default();
        let points: Vec<f64> = paths.iter().flat_map(|p| p.d.split_whitespace()).filter_map(|v| v.parse().ok()).collect();
        assert!(points.iter().all(|v| (0.0..=SIDE).contains(v)), "{points:?}");
        assert_eq!((points.first(), points.get(1)), (Some(&0.0), Some(&0.0)), "from the top left");
        assert!(paths.iter().any(|p| !p.stroke) && paths.iter().any(|p| p.fill == FillMode::None));
    }
}
