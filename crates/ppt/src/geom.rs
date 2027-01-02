//! Shape geometry: OfficeArt shape types (`MSOSPT`, [MS-ODRAW] §2.4.24) as DrawingML preset
//! names, and freeform paths from the vertices and segment properties (§2.3.6).

use deckcraft_geom::preset::FillMode;
use deckcraft_model::{CustomPath, Geom};

use crate::adjust;
use crate::draw::{Props, prop};

/// The preset for a shape type, `None` for a freeform (`msosptNotPrimitive`) or a type with no
/// preset counterpart.
pub fn preset_name(shape_type: u16) -> Option<&'static str> {
    Some(match shape_type {
        1 | 75 | 202 | 201 => "rect",
        2 => "roundRect",
        3 => "ellipse",
        4 => "diamond",
        5 => "triangle",
        6 => "rtTriangle",
        7 => "parallelogram",
        8 => "trapezoid",
        9 => "hexagon",
        10 => "octagon",
        11 => "plus",
        12 => "star5",
        13 | 14 => "rightArrow",
        15 => "homePlate",
        16 => "cube",
        17 => "wedgeRoundRectCallout",
        18 => "star16",
        19 => "arc",
        20 => "line",
        21 => "plaque",
        22 => "can",
        23 => "donut",
        32 => "straightConnector1",
        33 => "bentConnector2",
        34 => "bentConnector3",
        35 => "bentConnector4",
        36 => "bentConnector5",
        37 => "curvedConnector2",
        38 => "curvedConnector3",
        39 => "curvedConnector4",
        40 => "curvedConnector5",
        41 | 178 => "callout1",
        42 => "callout2",
        43 => "callout3",
        44 | 179 => "accentCallout1",
        45 => "accentCallout2",
        46 => "accentCallout3",
        47 | 180 => "borderCallout1",
        48 => "borderCallout2",
        49 => "borderCallout3",
        50 | 181 => "accentBorderCallout1",
        51 => "accentBorderCallout2",
        52 => "accentBorderCallout3",
        53 => "ribbon",
        54 => "ribbon2",
        55 => "chevron",
        56 => "pentagon",
        57 => "noSmoking",
        58 => "star8",
        59 => "star16",
        60 => "star32",
        61 => "wedgeRectCallout",
        62 => "wedgeRoundRectCallout",
        63 => "wedgeEllipseCallout",
        64 => "wave",
        65 => "foldedCorner",
        66 => "leftArrow",
        67 => "downArrow",
        68 => "upArrow",
        69 => "leftRightArrow",
        70 => "upDownArrow",
        71 => "irregularSeal1",
        72 => "irregularSeal2",
        73 => "lightningBolt",
        74 => "heart",
        76 => "quadArrow",
        77 => "leftArrowCallout",
        78 => "rightArrowCallout",
        79 => "upArrowCallout",
        80 => "downArrowCallout",
        81 => "leftRightArrowCallout",
        82 => "upDownArrowCallout",
        83 => "quadArrowCallout",
        84 => "bevel",
        85 => "leftBracket",
        86 => "rightBracket",
        87 => "leftBrace",
        88 => "rightBrace",
        89 => "leftUpArrow",
        90 => "bentUpArrow",
        91 => "bentArrow",
        92 => "star24",
        93 => "stripedRightArrow",
        94 => "notchedRightArrow",
        95 => "blockArc",
        96 => "smileyFace",
        97 => "verticalScroll",
        98 => "horizontalScroll",
        99 | 100 => "circularArrow",
        101 => "uturnArrow",
        102 => "curvedRightArrow",
        103 => "curvedLeftArrow",
        104 => "curvedUpArrow",
        105 => "curvedDownArrow",
        106 => "cloudCallout",
        107 => "ellipseRibbon",
        108 => "ellipseRibbon2",
        109 => "flowChartProcess",
        110 => "flowChartDecision",
        111 => "flowChartInputOutput",
        112 => "flowChartPredefinedProcess",
        113 => "flowChartInternalStorage",
        114 => "flowChartDocument",
        115 => "flowChartMultidocument",
        116 => "flowChartTerminator",
        117 => "flowChartPreparation",
        118 => "flowChartManualInput",
        119 => "flowChartManualOperation",
        120 => "flowChartConnector",
        121 => "flowChartPunchedCard",
        122 => "flowChartPunchedTape",
        123 => "flowChartSummingJunction",
        124 => "flowChartOr",
        125 => "flowChartCollate",
        126 => "flowChartSort",
        127 => "flowChartExtract",
        128 => "flowChartMerge",
        129 => "flowChartOfflineStorage",
        130 => "flowChartOnlineStorage",
        131 => "flowChartMagneticTape",
        132 => "flowChartMagneticDisk",
        133 => "flowChartMagneticDrum",
        134 => "flowChartDisplay",
        135 => "flowChartDelay",
        176 => "flowChartAlternateProcess",
        177 => "flowChartOffpageConnector",
        182 => "leftRightUpArrow",
        183 => "sun",
        184 => "moon",
        185 => "bracketPair",
        186 => "bracePair",
        187 => "star4",
        188 => "doubleWave",
        189 => "actionButtonBlank",
        190 => "actionButtonHome",
        191 => "actionButtonHelp",
        192 => "actionButtonInformation",
        193 => "actionButtonForwardNext",
        194 => "actionButtonBackPrevious",
        195 => "actionButtonEnd",
        196 => "actionButtonBeginning",
        197 => "actionButtonReturn",
        198 => "actionButtonDocument",
        199 => "actionButtonSound",
        200 => "actionButtonMovie",
        // WordArt text shapes (24–31, 136–175) draw their text as plain text in a rectangle.
        24..=31 | 136..=175 => "rect",
        _ => return None,
    })
}

/// Whether a shape type is a connector.
pub fn is_connector(shape_type: u16) -> bool {
    (32..=40).contains(&shape_type)
}

/// The geometry of a shape `w` by `h`: its freeform path, else its preset (checked against the presets
/// DeckCraft draws) with its adjustments, else a rectangle.
pub fn geometry(shape_type: u16, props: &Props, w: f64, h: f64) -> Geom {
    let value = |i: usize| u16::try_from(i).ok().and_then(|i| props.get(prop::ADJUST_VALUE + i)).map(|v| v as i32);
    let of_its_type = || adjust::outline(shape_type, value, props.get(prop::GEO_RIGHT), props.get(prop::GEO_BOTTOM));
    // An arc's points without segments are the boxes and ends of its two arcs, not a line through them.
    let arc = if shape_type == 19 && props.array(prop::SEGMENT_INFO).is_none() { of_its_type() } else { None };
    // A shape with vertices of its own is a freeform, whatever its type: newer versions save the ones
    // that older versions had no type for as one they won't change.
    if let Some(paths) = arc.or_else(|| custom_path(props)).or_else(of_its_type) {
        return Geom::Custom { paths };
    }
    if let Some(name) = preset_name(shape_type).filter(|n| deckcraft_geom::preset::build(n, 100.0, 100.0, &[]).is_some()) {
        return Geom::Preset { name: name.into(), adj: adjust::preset_adj(shape_type, w, h, value) };
    }
    Geom::default()
}

/// Segments followed at most in one path.
const MAX_SEGMENTS: usize = 1 << 16;

/// A freeform's paths in its geometry box, each filled and outlined on its own.
fn custom_path(props: &Props) -> Option<Vec<CustomPath>> {
    let (size, verts) = props.array(prop::VERTICES)?;
    let points: Vec<(f64, f64)> = match size {
        8 => verts
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| (f64::from(i32::from_le_bytes([c[0], c[1], c[2], c[3]])), f64::from(i32::from_le_bytes([c[4], c[5], c[6], c[7]]))))
            .collect(),
        4 => verts
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| (f64::from(i16::from_le_bytes([c[0], c[1]])), f64::from(i16::from_le_bytes([c[2], c[3]]))))
            .collect(),
        _ => return None,
    };
    // A place that is a formula's result (`0x8000` and its number) is not worked out.
    let formula = |v: f64| size == 8 && (v as i32) as u32 >> 16 == 0x8000;
    if points.is_empty() || points.iter().any(|p| formula(p.0) || formula(p.1)) {
        return None;
    }
    let left = f64::from(props.get(prop::GEO_LEFT).unwrap_or(0) as i32);
    let top = f64::from(props.get(prop::GEO_TOP).unwrap_or(0) as i32);
    let right = f64::from(props.get(prop::GEO_RIGHT).unwrap_or(21600) as i32);
    let bottom = f64::from(props.get(prop::GEO_BOTTOM).unwrap_or(21600) as i32);
    let (w, h) = ((right - left).abs().max(1.0), (bottom - top).abs().max(1.0));
    let mut pts = points.iter().map(|(x, y)| (x - left, y - top));
    let mut paths = vec![];
    let blank = || CustomPath { w, h, ..Default::default() };
    let mut path = blank();
    let push = |path: &mut CustomPath, cmd: &str, ps: &[(f64, f64)]| {
        if !path.d.is_empty() {
            path.d.push(' ');
        }
        path.d.push_str(cmd);
        for (x, y) in ps {
            path.d.push_str(&format!(" {x} {y}"));
        }
    };
    match props.array(prop::SEGMENT_INFO) {
        Some((2, segs)) => {
            for c in segs.as_chunks::<2>().0.iter().take(MAX_SEGMENTS) {
                let v = u16::from_le_bytes(*c);
                let count = usize::from(v & 0x1FFF);
                match v >> 13 {
                    // lineTo
                    0 => {
                        for _ in 0..count.max(1) {
                            let Some(p) = pts.next() else { break };
                            push(&mut path, "L", &[p]);
                        }
                    }
                    // curveTo: three points per segment
                    1 => {
                        for _ in 0..count.max(1) {
                            let ps: Vec<_> = pts.by_ref().take(3).collect();
                            if ps.len() < 3 {
                                break;
                            }
                            push(&mut path, "C", &ps);
                        }
                    }
                    2 => {
                        let Some(p) = pts.next() else { break };
                        push(&mut path, "M", &[p]);
                    }
                    3 => push(&mut path, "Z", &[]),
                    // The end of this path; another may come after it.
                    4 => paths.push(std::mem::replace(&mut path, blank())),
                    5 => {
                        let count = usize::from(v & 0xFF);
                        match v >> 8 & 0x1F {
                            // Arcs, on from the last point or on their own, against the clock and with it.
                            escape @ 3..=6 => {
                                for _ in 0..count / 4 {
                                    let ps: Vec<_> = pts.by_ref().take(4).collect();
                                    let Ok(ps) = <[_; 4]>::try_from(ps) else { break };
                                    let first = if escape % 2 == 0 || path.d.is_empty() { "M" } else { "L" };
                                    for (i, p) in arc(ps, escape >= 5).into_iter().enumerate() {
                                        push(&mut path, if i == 0 { first } else { "L" }, &[p]);
                                    }
                                }
                            }
                            // Quarters of ellipses, each to the next point. The first sets off
                            // across (7) or down (8), and each of the others the other way.
                            escape @ 7..=8 => {
                                for i in 0..count {
                                    let Some(to) = pts.next() else { break };
                                    match last_point(&path.d) {
                                        Some(from) => push(&mut path, "C", &quarter(from, to, (usize::from(escape) + i) % 2 == 1)),
                                        None => push(&mut path, "M", &[to]),
                                    }
                                }
                            }
                            1 | 2 | 9 => pts.by_ref().take(count).for_each(drop),
                            10 => path.fill = FillMode::None,
                            11 => path.stroke = false,
                            // How the points can be edited.
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
        // No segments: a polyline through every vertex.
        _ => {
            for (i, p) in pts.enumerate() {
                push(&mut path, if i == 0 { "M" } else { "L" }, &[p]);
            }
        }
    }
    paths.push(path);
    paths.retain(|p| p.d.starts_with('M'));
    Some(paths).filter(|p| !p.is_empty())
}

/// Where a path is at: the last point of its last command, `None` at its start or once closed.
fn last_point(d: &str) -> Option<(f64, f64)> {
    let mut back = d.rsplit(' ');
    let y = back.next()?.parse().ok()?;
    Some((back.next()?.parse().ok()?, y))
}

/// A quarter of an ellipse as a curve's points: it sets off across or down, and ends the other way.
fn quarter((x0, y0): (f64, f64), (x1, y1): (f64, f64), across: bool) -> [(f64, f64); 3] {
    // How far along its tangent a control point of a quarter of a circle is.
    const K: f64 = 0.552_284_75;
    let (near, far) = (K, 1.0 - K);
    let at = |t: f64, u: f64| (x0 + (x1 - x0) * t, y0 + (y1 - y0) * u);
    if across { [at(near, 0.0), at(1.0, far), (x1, y1)] } else { [at(0.0, near), at(far, 1.0), (x1, y1)] }
}

/// Points along the ellipse in the box from `a` to `b`, from where the line from its middle to `start`
/// crosses it to where the one to `end` does. All of it when those are the same place.
fn arc([a, b, start, end]: [(f64, f64); 4], clockwise: bool) -> Vec<(f64, f64)> {
    let (cx, cy) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let (rx, ry) = (((b.0 - a.0) / 2.0).abs().max(0.5), ((b.1 - a.1) / 2.0).abs().max(0.5));
    let angle = |p: (f64, f64)| ((p.1 - cy) / ry).atan2((p.0 - cx) / rx).to_degrees();
    let (from, to) = if clockwise { (start, end) } else { (end, start) };
    let (from, to) = (angle(from), angle(to));
    let mut round = adjust::around((0.0, 0.0), 1.0, from, if start == end { from + 180.0 } else { to });
    if start == end {
        round.extend(adjust::around((0.0, 0.0), 1.0, from + 180.0, from + 360.0).into_iter().skip(1));
    }
    let mut points: Vec<_> = round.iter().map(|(x, y)| (cx + x * rx, cy + y * ry)).collect();
    if !clockwise {
        points.reverse();
    }
    points
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::record::Rec;
    use crate::record::build::atom;

    fn props(entries: &[(u16, u32)], complex: &[u8]) -> Vec<u8> {
        let mut b = vec![];
        for (id, op) in entries {
            b.extend_from_slice(&id.to_le_bytes());
            b.extend_from_slice(&op.to_le_bytes());
        }
        b.extend_from_slice(complex);
        atom(crate::doc::rt::FOPT, entries.len() as u16, &b)
    }

    fn array(size: u16, elems: &[u8]) -> Vec<u8> {
        let n = (elems.len() / usize::from(size)) as u16;
        [&n.to_le_bytes()[..], &n.to_le_bytes(), &size.to_le_bytes(), elems].concat()
    }

    #[test]
    fn every_mapped_preset_is_one_deckcraft_draws() {
        for t in 0..=255u16 {
            if let Some(name) = preset_name(t) {
                assert!(deckcraft_geom::preset::build(name, 100.0, 100.0, &[]).is_some(), "type {t}: {name}");
            }
        }
    }

    fn freeform(verts: &[(i16, i16)], segs: &[u16]) -> Vec<CustomPath> {
        let v = array(4, &verts.iter().flat_map(|(x, y)| [x.to_le_bytes(), y.to_le_bytes()].concat()).collect::<Vec<u8>>());
        let s = array(2, &segs.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>());
        let sizes = [(0x8000 | prop::VERTICES, v.len() as u32), (0x8000 | prop::SEGMENT_INFO, s.len() as u32)];
        let t = props(&[&[(prop::GEO_RIGHT, 100), (prop::GEO_BOTTOM, 100)][..], &sizes].concat(), &[v, s].concat());
        let mut p = Props::default();
        p.add_table(&Rec::at(&t, 0).unwrap());
        let Geom::Custom { paths } = geometry(0, &p, 100.0, 100.0) else { panic!("not custom") };
        paths
    }

    /// A shape of several paths, as a box with a line in it: the line isn't filled.
    #[test]
    fn reads_every_path_of_a_freeform() {
        let verts = [(0, 0), (100, 0), (100, 100), (50, 0), (50, 100)];
        let paths = freeform(&verts, &[0x4000, 0x0002, 0x6001, 0x8000, 0x4000, 0x0001, 0xAA00, 0x8000]);
        let d: Vec<_> = paths.iter().map(|p| p.d.as_str()).collect();
        assert_eq!(d, ["M 0 0 L 100 0 L 100 100 Z", "M 50 0 L 50 100"]);
        assert_eq!((paths[0].fill == FillMode::None, paths[1].fill == FillMode::None), (false, true));
    }

    /// Half of the ellipse in the box, over or under its middle by the way round it goes.
    #[test]
    fn an_arc_goes_the_way_it_says() {
        let through = |escape: u16| {
            let paths = freeform(&[(0, 0), (100, 100), (0, 50), (100, 50)], &[0xA004 | escape << 8, 0x8000]);
            let ys: Vec<f64> = paths[0].d.split_whitespace().filter_map(|v| v.parse().ok()).skip(1).step_by(2).collect();
            (ys[0], ys[ys.len() / 2], ys[ys.len() - 1])
        };
        let ((from, over, to), (_, under, _)) = (through(6), through(4));
        assert!((from - 50.0).abs() < 1.0 && (to - 50.0).abs() < 1.0, "{from} {to}");
        assert!(over < 1.0 && under > 99.0, "{over} {under}");
    }

    /// One that ends where it starts goes all the way round.
    #[test]
    fn an_arc_to_where_it_starts_is_the_whole_ellipse() {
        let paths = freeform(&[(0, 0), (100, 100), (100, 50), (100, 50)], &[0xA604, 0x8000]);
        let v: Vec<f64> = paths[0].d.split_whitespace().filter_map(|v| v.parse().ok()).collect();
        for side in [0, 1] {
            let along = || v.iter().skip(side).step_by(2);
            assert!(along().any(|v| *v < 1.0) && along().any(|v| *v > 99.0), "{}", paths[0].d);
        }
    }

    /// Two quarters of a circle, from the left over the top to the right.
    #[test]
    fn quarters_of_an_ellipse_are_drawn() {
        let paths = freeform(&[(0, 50), (50, 0), (100, 50)], &[0x4000, 0xA802, 0x8000]);
        let v: Vec<f64> = paths[0].d.split_whitespace().filter_map(|v| v.parse().ok()).collect();
        assert_eq!(paths[0].d.matches('C').count(), 2);
        assert_eq!((v[2], v[5], v[6], v[7]), (0.0, 0.0, 50.0, 0.0), "up, then across: {}", paths[0].d);
        assert_eq!((v[9], v[10], v[12], v[13]), (0.0, 100.0, 100.0, 50.0), "across, then down: {}", paths[0].d);
        // Setting off across from there first.
        let paths = freeform(&[(0, 50), (50, 0)], &[0x4000, 0xA701, 0x8000]);
        assert!(paths[0].d.starts_with("M 0 50 C 27.6"), "{}", paths[0].d);
    }

    /// The points of its own that a shape has are its outline, whatever its type draws.
    #[test]
    fn points_of_its_own_go_before_the_outline_of_its_type() {
        let verts = array(4, &[0i16, 100, 50, 0, 100, 100].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>());
        let t = props(&[(prop::GEO_RIGHT, 100), (prop::GEO_BOTTOM, 100), (0x8000 | prop::VERTICES, verts.len() as u32)], &verts);
        let mut p = Props::default();
        p.add_table(&Rec::at(&t, 0).unwrap());
        for shape_type in [0, 8, 99] {
            let Geom::Custom { paths } = geometry(shape_type, &p, 100.0, 100.0) else { panic!("not custom") };
            assert_eq!(paths[0].d, "M 0 100 L 50 0 L 100 100", "{shape_type}");
        }
    }

    /// An arc of PowerPoint 97 has its points without segments: two boxes, and where each arc starts
    /// and ends in them.
    #[test]
    fn an_arc_with_points_and_no_segments_is_an_arc() {
        let points = [0i16, 0, 21600, 21600, 0, 10800, 21600, 10800, 0, 0, 21600, 21600, 0, 10800, 21600, 10800, 10800, 10800];
        let verts = array(4, &points.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>());
        let t = props(&[(0x8000 | prop::VERTICES, verts.len() as u32)], &verts);
        let mut p = Props::default();
        p.add_table(&Rec::at(&t, 0).unwrap());
        assert_eq!(geometry(19, &p, 100.0, 100.0), geometry(19, &Props::default(), 100.0, 100.0));
    }

    /// An array of no bytes takes none from what follows it.
    #[test]
    fn an_empty_array_leaves_the_next_value_alone() {
        let name: Vec<u8> = [0x41u16, 0x42, 0xFFF0, 0x43].iter().flat_map(|u| u.to_le_bytes()).collect();
        let t = props(&[(0x8000 | prop::VERTICES, 0), (0x8000 | prop::NAME, name.len() as u32)], &name);
        let mut p = Props::default();
        p.add_table(&Rec::at(&t, 0).unwrap());
        assert_eq!(p.string(prop::NAME).as_deref(), Some("AB\u{FFF0}C"));
    }

    #[test]
    fn reads_a_freeform_triangle() {
        let verts: Vec<u8> = [(0i16, 100i16), (50, 0), (100, 100)].iter().flat_map(|(x, y)| [x.to_le_bytes(), y.to_le_bytes()].concat()).collect();
        // moveTo, lineTo ×2, close, end
        let segs: Vec<u8> = [0x4000u16, 0x0002, 0x6001, 0x8000].iter().flat_map(|v| v.to_le_bytes()).collect();
        let v = array(4, &verts);
        let s = array(2, &segs);
        let t = props(
            &[
                (prop::GEO_RIGHT, 100),
                (prop::GEO_BOTTOM, 100),
                (0x8000 | prop::VERTICES, v.len() as u32),
                (0x8000 | prop::SEGMENT_INFO, s.len() as u32),
            ],
            &[v, s].concat(),
        );
        let mut p = Props::default();
        p.add_table(&Rec::at(&t, 0).unwrap());
        let Geom::Custom { paths } = geometry(0, &p, 100.0, 100.0) else { panic!("not custom") };
        assert_eq!(paths[0].d, "M 0 100 L 50 0 L 100 100 Z");
        assert_eq!((paths[0].w, paths[0].h), (100.0, 100.0));
    }

    /// The size of an array of points stored as two halves leaves out its header, so what follows
    /// it starts six bytes later. A freeform saved under another shape's type is still a freeform.
    #[test]
    fn reads_points_whose_size_leaves_out_the_header() {
        let verts: Vec<u8> = [(0i16, 100i16), (50, 0), (100, 100)].iter().flat_map(|(x, y)| [x.to_le_bytes(), y.to_le_bytes()].concat()).collect();
        let segs: Vec<u8> = [0x4000u16, 0x0002, 0x6001, 0x8000].iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut v = array(4, &verts);
        v[4..6].copy_from_slice(&0xFFF0u16.to_le_bytes());
        let s = array(2, &segs);
        let t = props(
            &[
                (prop::GEO_RIGHT, 100),
                (prop::GEO_BOTTOM, 100),
                (0x8000 | prop::VERTICES, verts.len() as u32),
                (0x8000 | prop::SEGMENT_INFO, s.len() as u32),
            ],
            &[v, s].concat(),
        );
        let mut p = Props::default();
        p.add_table(&Rec::at(&t, 0).unwrap());
        for shape_type in [0, 100] {
            let Geom::Custom { paths } = geometry(shape_type, &p, 100.0, 100.0) else { panic!("not custom") };
            assert_eq!(paths[0].d, "M 0 100 L 50 0 L 100 100 Z");
        }
    }

    #[test]
    fn a_rounded_rectangle_keeps_its_corner() {
        let t = props(&[(prop::ADJUST_VALUE, 5400)], &[]);
        let mut p = Props::default();
        p.add_table(&Rec::at(&t, 0).unwrap());
        assert_eq!(geometry(2, &p, 100.0, 100.0), Geom::Preset { name: "roundRect".into(), adj: vec![25000.0] });
        assert_eq!(geometry(9999, &Props::default(), 100.0, 100.0), Geom::default());
    }
}
