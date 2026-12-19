use super::layout::layout_raw;
use super::nodes::Item;
use super::{
    Align, AutoFit, ColorRef, ColorTransform, Diagram, DiagramNode, Effects, Fill, Geom, Gradient, GradientShape, GradientStop, Line, MAX_LEVEL,
    Paragraph, SchemeSlot, Shadow, Shape, ShapeStyle, TextBody, Xfrm,
};
use deckcraft_geom::Affine;
use deckcraft_model::text::RunKind;

fn slot(i: usize) -> SchemeSlot {
    [SchemeSlot::Accent1, SchemeSlot::Accent2, SchemeSlot::Accent3, SchemeSlot::Accent4, SchemeSlot::Accent5, SchemeSlot::Accent6][i % 6]
}

/// The accent shape `i` is drawn in under Change Colors: `colorful` cycles the accents, `accentN`
/// keeps one.
pub(super) fn accent(d: &Diagram, i: usize) -> SchemeSlot {
    let digit = |s: &str, k: usize| s.chars().nth(k).and_then(|c| c.to_digit(10)).map(|n| n as usize);
    if let Some(r) = d.colors.strip_prefix("range")
        && let Some(a @ 1..=6) = digit(r, 0)
    {
        // Colorful Range: alternate between two neighbouring accents.
        return slot(a - 1 + i % 2);
    }
    match d.colors.strip_prefix("accent").and_then(|r| digit(r, 0)) {
        Some(n @ 1..=6) => slot(n - 1),
        _ => slot(i),
    }
}

/// Gradient Range: each shape a step darker than the one before (the steps cycle).
pub(super) fn shade(d: &Diagram, i: usize) -> Option<ColorTransform> {
    d.colors.ends_with("Grad").then(|| ColorTransform::LumMod(100_000 - (i % 4) as i32 * 15_000))
}

/// The 3-D XML (`scene3d` + `sp3d`) for a 3-D SmartArt Style: a top bevel (`w`, `h` in points)
/// lit by the three-point rig.
fn three_d(bevel: &str, w: f64, h: f64, camera: &str) -> String {
    format!(
        "<a:scene3d><a:camera prst=\"{camera}\"/><a:lightRig rig=\"threePt\" dir=\"t\"/></a:scene3d><a:sp3d prstMaterial=\"matte\"><a:bevelT w=\"{}\" h=\"{}\" prst=\"{bevel}\"/></a:sp3d>",
        (w * 12700.0).round() as i64,
        (h * 12700.0).round() as i64
    )
}

/// Brick Scene's camera: the diagram's shapes seen from above and to the side.
pub const BRICK_CAMERA: &str = "isometricOffAxis2Top";

/// Whether `style` is one of the 3-D SmartArt Styles.
pub fn is_3d(style: &str) -> bool {
    matches!(style, "polished" | "inset" | "cartoon" | "powder" | "brick")
}

/// Fill, outline, text colour and effects for the SmartArt style. `light` shapes (the bullet
/// boxes of the bullet lists) are a pale tint of the accent with dark text.
pub(super) fn paint(d: &Diagram, sh: &mut Shape, i: usize, light: bool) {
    let a = accent(d, i);
    let base = match shade(d, i) {
        Some(t) => ColorRef::scheme(a).with(t),
        None => ColorRef::scheme(a),
    };
    let tint = |pct: i32| ColorRef::scheme(a).with(ColorTransform::LumMod(100_000 - pct * 1000)).with(ColorTransform::LumOff(pct * 1000));
    let dark_text = light || matches!(d.style.as_str(), "outline" | "powder");
    sh.style = Some(ShapeStyle::accent(a));
    match d.style.as_str() {
        _ if light => {
            sh.fill = Some(Fill::solid(tint(80)));
            sh.line = Some(Line::solid(tint(60), 1.0));
        }
        "outline" => {
            sh.fill = Some(Fill::solid(ColorRef::scheme(SchemeSlot::Lt1)));
            sh.line = Some(Line::solid(base.clone(), 2.25));
        }
        "subtle" => {
            sh.fill = Some(Fill::solid(base.clone()));
            sh.line = Some(Line::solid(ColorRef::scheme(SchemeSlot::Lt1), 1.5));
            sh.effects = Some(Effects { outer_shadow: Some(shadow(4.0, 3.0)), ..Default::default() });
        }
        "polished" | "inset" | "cartoon" | "powder" | "brick" => {
            let (bevel, bw, line, fill) = match d.style.as_str() {
                "polished" => ("circle", 12.0, Some(Line::solid(ColorRef::scheme(SchemeSlot::Lt1), 0.75)), base.clone()),
                "inset" => ("relaxedInset", 10.0, None, base.clone()),
                "cartoon" => ("softRound", 8.0, Some(Line::solid(ColorRef::scheme(SchemeSlot::Tx1), 2.0)), base.clone()),
                "powder" => ("convex", 14.0, None, tint(40)),
                _ => ("slope", 6.0, Some(Line::solid(ColorRef::scheme(SchemeSlot::Lt1), 1.0)), base.clone()),
            };
            sh.fill = Some(Fill::solid(fill));
            sh.line = Some(line.unwrap_or_else(|| Line { fill: Some(Fill::None), ..Default::default() }));
            sh.effects = Some(Effects {
                outer_shadow: (d.style != "inset").then(|| shadow(6.0, 4.0)),
                bevel: Some(bevel.into()),
                raw3d: Some(three_d(bevel, bw, bw * 0.6, if d.style == "brick" { BRICK_CAMERA } else { "orthographicFront" })),
                ..Default::default()
            });
        }
        "intense" => {
            sh.fill = Some(Fill::Gradient(Gradient {
                stops: vec![
                    GradientStop { pos: 0.0, color: tint(30) },
                    GradientStop { pos: 1.0, color: base.clone().with(ColorTransform::LumMod(75_000)) },
                ],
                shape: GradientShape::Linear { angle: 90.0, scaled: false },
                rotate_with_shape: true,
                tile: [0.0; 4],
                flip: None,
            }));
            sh.line = Some(Line::solid(ColorRef::scheme(SchemeSlot::Lt1), 1.0));
            sh.effects = Some(Effects { outer_shadow: Some(shadow(8.0, 5.0)), ..Default::default() });
        }
        _ => {
            sh.fill = Some(Fill::solid(base.clone()));
            sh.line = Some(Line::solid(ColorRef::scheme(SchemeSlot::Lt1), 1.5));
        }
    }
    if let Some(body) = &mut sh.text {
        let c = if dark_text { ColorRef::scheme(SchemeSlot::Tx1) } else { ColorRef::scheme(SchemeSlot::Lt1) };
        for p in &mut body.paragraphs {
            for r in &mut p.runs {
                r.props.fill = Some(Fill::solid(c.clone()));
            }
        }
    }
}

fn shadow(blur: f64, dist: f64) -> Shadow {
    Shadow {
        color: ColorRef::rgb(deckcraft_model::Rgba { r: 0, g: 0, b: 0, a: 255 }).with(ColorTransform::Alpha(40_000)),
        blur,
        dist,
        dir: 90.0,
        inner: false,
        sx: 1.0,
        sy: 1.0,
        kx: 0.0,
        ky: 0.0,
        align: String::new(),
        rotate_with_shape: false,
    }
}

/// A shape with text: the first line as the title (centred, larger), the rest as bullets. With
/// `title` false every line is a bullet (the bullet boxes of the bullet lists).
pub(super) fn text_shape(preset: &str, x: Xfrm, lines: &[&DiagramNode], title: bool) -> Shape {
    let mut body = TextBody::default();
    body.body.autofit = Some(AutoFit::Shrink { font_scale: Some(1.0), line_reduction: 0.0 });
    let top = lines.first().map(|n| if title { n.level } else { n.level.saturating_sub(1) }).unwrap_or(0);
    for (k, n) in lines.iter().enumerate() {
        let mut para = Paragraph::new(&n.text);
        let head = title && k == 0;
        if head {
            para.props.align = Some(Align::Center);
        } else {
            para.level = n.level.saturating_sub(top).saturating_sub(1).min(MAX_LEVEL);
            para.props.align = Some(Align::Left);
            para.props.bullet = Some(deckcraft_model::text::Bullet::Char { char: "•".into() });
            para.props.margin_left = Some(12.0 * (para.level as f64 + 1.0));
            para.props.indent = Some(-10.0);
        }
        let size = if head { 20.0 } else { 14.0 };
        for r in &mut para.runs {
            r.props.size = Some(size);
        }
        para.end_props.size = Some(size);
        body.paragraphs.push(para);
    }
    if body.paragraphs.is_empty() {
        body.paragraphs.push(Paragraph::new(""));
    }
    if !title {
        body.body.anchor = Some(deckcraft_model::text::Anchor::Top);
    }
    Shape { name: "Diagram shape".into(), xfrm: Some(x), geom: Geom::preset(preset), text: Some(body), ..Default::default() }
}

/// A plain shape with no text (arrows between steps).
pub(super) fn deco(preset: &str, x: Xfrm, rot: f64) -> Shape {
    let mut x = x;
    x.rot = rot;
    Shape { name: "Diagram arrow".into(), xfrm: Some(x), geom: Geom::preset(preset), ..Default::default() }
}

pub(super) fn line_shape(a: (f64, f64), b: (f64, f64)) -> Shape {
    let mut x = Xfrm::new(a.0.min(b.0), a.1.min(b.1), (b.0 - a.0).abs(), (b.1 - a.1).abs());
    x.flip_h = (b.0 < a.0) != (b.1 < a.1);
    Shape {
        name: "Diagram connector".into(),
        xfrm: Some(x),
        geom: Geom::preset("line"),
        fill: Some(Fill::None),
        line: Some(Line::solid(ColorRef::scheme(SchemeSlot::Accent1).with(ColorTransform::LumMod(60_000)), 1.25)),
        ..Default::default()
    }
}

/// The diagram's shapes laid out in `area` (ids not yet assigned).
pub fn layout(d: &Diagram, area: Xfrm) -> Vec<Shape> {
    layout_items(d, area).into_iter().map(|(s, _)| s).collect()
}

/// Lay out `d`, painted with its style and colours, each shape with the nodes it shows. All the
/// text of a graphic is sized alike, as PowerPoint does: the one scale that lets every shape's
/// longest word fit on a line, or the size the user set (`Diagram::font_size`) for every node.
/// Text that still overflows down a shape is fitted on the slide by [`share_shrink`], again at
/// one scale for every shape.
pub(super) fn layout_items(d: &Diagram, area: Xfrm) -> Vec<Item> {
    let mut v = layout_raw(d, area);
    let scale = v.iter().map(|(sh, _)| word_scale(sh, 1.0, &OWN_SIZE)).fold(1.0_f64, f64::min);
    for (sh, _) in &mut v {
        // A set size replaces the automatic one outright: the long word's scale would otherwise
        // still narrow the bullets' indents.
        match d.font_size.filter(|z| z.is_finite() && *z > 0.0) {
            Some(size) => set_size(sh, size.clamp(1.0, 4000.0)),
            None => apply_scale(sh, scale),
        }
    }
    v
}

/// The text of `sh` laid out as the renderer draws it (None: no text or no box): in the box the
/// shape has on the slide, its own size stretched by `scale`, what the groups above it make of its
/// width and height ([`each_shape`]).
pub(super) fn laid_out(ctx: &deckcraft_model::resolve::Ctx<'_>, sh: &Shape, scale: (f64, f64)) -> Option<deckcraft_text::TextLayout> {
    let body = sh.text.as_ref()?;
    let x = sh.xfrm?;
    let rect = deckcraft_render::shape_geometry(sh, x.w * scale.0, x.h * scale.1).text_rect;
    let opts = deckcraft_text::Opts { rect, fields: &deckcraft_text::NoFields, prompt_color: None, no_shrink: false };
    Some(deckcraft_text::layout(ctx, sh, body, &opts))
}

/// The font scale and line reduction shrink-on-overflow gives the text of `sh` (None: it does not shrink).
pub(super) fn fitted(ctx: &deckcraft_model::resolve::Ctx<'_>, sh: &Shape, scale: (f64, f64)) -> Option<(f64, f64)> {
    sh.text.as_ref().filter(|b| matches!(b.body.autofit, Some(AutoFit::Shrink { .. })))?;
    let l = laid_out(ctx, sh, scale)?;
    Some((l.font_scale, l.line_reduction))
}

/// One shrink-on-overflow scale for every shape of an automatically sized graphic, as PowerPoint
/// sizes SmartArt text alike: the smallest scale any shape's text needs to fit its box, across or
/// down (a node of many lines as much as a long word), saved on every shape. A saved scale is
/// drawn as it is, so no shape shrinks on its own. A set size (`AutoFit::None`) is left alone.
///
/// The shapes of nested groups count like the others (an imported drawing may group a node's
/// shapes), each measured in the box it has on the slide.
///
/// `space` is the transform the shapes are drawn under: their group's, with every group above it
/// ([`child_space`]).
pub(super) fn share_shrink(ctx: &deckcraft_model::resolve::Ctx<'_>, shapes: &mut [Shape], space: Affine) {
    // The tightest fit down a box, and the rule layout_items applies at generation, against the
    // displayed widths: a word an edit made too long for its line breaks mid-word without
    // overflowing down, so it shrinks every node. A run with no size of its own is measured at the
    // size it inherits, as the text layout draws it.
    let mut fit: Option<(f64, f64)> = None;
    let mut words = 1.0_f64;
    each_shape(shapes, space, 0, &mut |sh, k| {
        let Some(f) = fitted(ctx, sh, k) else { return };
        if fit.is_none_or(|best| f.0 < best.0) {
            fit = Some(f);
        }
        words = words.min(word_scale(sh, k.0, &|p, r| deckcraft_model::resolve::run(ctx, sh, p, &r.props).size));
    });
    let Some((fit, reduction)) = fit else { return };
    let scale = fit.min(words);
    if scale >= 1.0 {
        return;
    }
    each_shape_mut(shapes, 0, &mut |sh| {
        if let Some(t) = sh.text.as_mut()
            && let Some(AutoFit::Shrink { font_scale, line_reduction }) = &mut t.body.autofit
        {
            (*font_scale, *line_reduction) = (Some(scale), reduction);
        }
    });
}

/// How deep the groups of a graphic's drawing are followed.
const MAX_DEPTH: usize = 64;

/// The transform group `g`, itself drawn under `parent`, draws its children under, as the renderer
/// composes it: its box over its child space, with its rotation and flips.
fn inside(parent: Affine, g: &Shape) -> Affine {
    match (&g.kind, g.xfrm) {
        (super::ShapeKind::Group { child, .. }, Some(x)) => {
            parent * deckcraft_geom::group_child_affine(&x, deckcraft_geom::Rect::new(child.x, child.y, child.x + child.w, child.y + child.h))
        }
        _ => parent,
    }
}

/// Every shape under `shapes`, those of nested groups too, with the stretch its text box has on
/// the slide along its width and height. `parent` is the transform `shapes` are drawn under; the
/// stretch is what the renderer takes from the shape's composed transform
/// (`deckcraft_render::text_scale`), so a rotation between a scaled group and the shape counts.
pub(super) fn each_shape(shapes: &[Shape], parent: Affine, depth: usize, f: &mut impl FnMut(&Shape, (f64, f64))) {
    for sh in shapes {
        f(sh, deckcraft_render::text_scale(sh.xfrm.map_or(parent, |x| parent * x.affine())));
        if matches!(sh.kind, super::ShapeKind::Group { .. }) && depth < MAX_DEPTH {
            each_shape(sh.children(), inside(parent, sh), depth + 1, f);
        }
    }
}

/// The transform shape `id` is drawn under: every group above it composed (the identity for a
/// shape of the slide itself, and where `id` is not under `shapes`). A graphic inside an ordinary
/// group is drawn at that group's scale and turn.
pub(super) fn transform_above(shapes: &[Shape], id: super::ShapeId) -> Affine {
    fn find(shapes: &[Shape], parent: Affine, id: super::ShapeId, depth: usize) -> Option<Affine> {
        shapes.iter().find_map(|sh| {
            if sh.id == id {
                Some(parent)
            } else if depth < MAX_DEPTH {
                find(sh.children(), inside(parent, sh), id, depth + 1)
            } else {
                None
            }
        })
    }
    find(shapes, Affine::IDENTITY, id, 0).unwrap_or(Affine::IDENTITY)
}

/// The transform the children of group `id` are drawn under ([`transform_above`] with the group's own).
pub(super) fn child_space(shapes: &[Shape], id: super::ShapeId) -> Affine {
    let above = transform_above(shapes, id);
    deckcraft_model::find_shape(shapes, id).map_or(above, |g| inside(above, g))
}

/// Every shape under `shapes`, those of nested groups too, to change.
pub(super) fn each_shape_mut(shapes: &mut [Shape], depth: usize, f: &mut impl FnMut(&mut Shape)) {
    for sh in shapes {
        f(sh);
        if let super::ShapeKind::Group { children, .. } = &mut sh.kind
            && depth < MAX_DEPTH
        {
            each_shape_mut(children, depth + 1, f);
        }
    }
}

/// Every run of the shape's text at `size`; a fixed size turns shrink-on-overflow off, so no node
/// is fitted to a size of its own.
pub(super) fn set_size(sh: &mut Shape, size: f64) {
    let Some(body) = &mut sh.text else { return };
    for p in &mut body.paragraphs {
        for r in &mut p.runs {
            r.props.size = Some(size);
        }
        p.end_props.size = Some(size);
    }
    body.body.autofit = Some(AutoFit::None);
}

/// Rough advance of a character as a fraction of the font size (a sans text face).
const CHAR_W: f64 = 0.6;

/// A run's own size: what [`word_scale`] measures a generated shape with, whose runs all carry one.
const OWN_SIZE: fn(&Paragraph, &deckcraft_model::text::Run) -> Option<f64> = |_, r| r.props.size;

/// Smallest font scale shrinking to fit goes to.
pub(super) const MIN_SCALE: f64 = 0.25;

/// The scale (`MIN_SCALE..=1`) at which no word of the shape's text is wider than its line and
/// would break mid-word. Overflow in height is left to the body's shrink-on-overflow autofit.
/// `size_of` gives a run's size in points (None: the 18 pt default).
fn word_scale(sh: &Shape, stretch: f64, size_of: &dyn Fn(&Paragraph, &deckcraft_model::text::Run) -> Option<f64>) -> f64 {
    let Some(w) = sh.xfrm.map(|x| x.w * stretch) else { return 1.0 };
    // Round shapes keep their text in the inscribed rectangle (about 71% of the width).
    let text_w = match sh.geom.preset_name() {
        Some("ellipse" | "gear6" | "gear9") => w * 0.71,
        _ => w,
    };
    let Some(body) = &sh.text else { return 1.0 };
    let avail = text_w - body.body.inset_l.unwrap_or(7.2) - body.body.inset_r.unwrap_or(7.2);
    let mut scale: f64 = 1.0;
    for p in &body.paragraphs {
        let line = avail - p.props.margin_left.unwrap_or(0.0).max(0.0);
        // A word split across runs by formatting is one word: sum its fragments' widths, and end
        // it only at whitespace or a line break.
        let mut word = 0.0;
        let mut fit = |word: &mut f64| {
            if *word > 0.0 {
                scale = scale.min(line.max(0.0) / *word);
            }
            *word = 0.0;
        };
        for r in &p.runs {
            if matches!(r.kind, RunKind::Break) {
                fit(&mut word);
                continue;
            }
            let size = size_of(p, r).filter(|z| z.is_finite() && *z > 0.0).unwrap_or(18.0);
            for c in r.text.chars() {
                if c.is_whitespace() {
                    fit(&mut word);
                } else {
                    word += size * CHAR_W;
                }
            }
        }
        fit(&mut word);
    }
    scale.max(MIN_SCALE)
}

/// Shrink the shape's text (all paragraphs together, as PowerPoint's per-shape font size does).
fn apply_scale(sh: &mut Shape, scale: f64) {
    if scale >= 0.999 {
        return;
    }
    let Some(body) = &mut sh.text else { return };
    let shrink = |v: &mut Option<f64>| {
        if let Some(x) = v {
            *x = (*x * scale * 2.0).floor() / 2.0;
        }
    };
    for p in &mut body.paragraphs {
        for r in &mut p.runs {
            shrink(&mut r.props.size);
        }
        shrink(&mut p.end_props.size);
        shrink(&mut p.props.margin_left);
        if let Some(i) = &mut p.props.indent {
            *i *= scale;
        }
    }
}

/// The one scale generation gives the text of `d` laid out in `area`: below 1 where a word is too
/// long for its line ([`layout_items`]).
pub(super) fn generated_scale(d: &Diagram, area: Xfrm) -> f64 {
    layout_raw(d, area).iter().map(|(sh, _)| word_scale(sh, 1.0, &OWN_SIZE)).fold(1.0_f64, f64::min)
}

/// Whether every size in `kids` (the shapes of `d`, its text already synced, in layout order) is
/// the one generation gives at `scale`, the scale the graphic had before the edit. A size the user
/// set is not, however close to a shrunk one: a smaller size on all of a graphic's only text, or
/// one picked at the caret in an empty paragraph, which the end mark holds for the text typed next.
pub(super) fn sized_at(d: &Diagram, area: Xfrm, kids: &[Shape], scale: f64) -> bool {
    let fresh = layout_raw(d, area);
    if fresh.len() != kids.len() {
        return false;
    }
    let same = |now: Option<f64>, start: Option<f64>| match (now, start) {
        (Some(now), Some(start)) if scale >= 0.999 => now == start,
        (Some(now), Some(start)) => now == (start * scale * 2.0).floor() / 2.0,
        _ => false,
    };
    kids.iter().zip(&fresh).all(|(kid, (raw, _))| {
        let (Some(kt), Some(rt)) = (&kid.text, &raw.text) else { return true };
        kt.paragraphs.len() == rt.paragraphs.len()
            && kt.paragraphs.iter().zip(&rt.paragraphs).all(|(kp, rp)| {
                let start = rp.runs.first().and_then(|r| r.props.size).or(rp.end_props.size);
                if kp.runs.is_empty() { same(kp.end_props.size, start) } else { kp.runs.iter().all(|r| same(r.props.size, start)) }
            })
    })
}

/// After a node's text changed in a generated, automatically sized graphic: the text of `kids`
/// (the graphic's shapes, in layout order) takes the sizes and indents a fresh layout of `d` (its
/// text already synced) gives it. Only when every run still has the size generation gave it, at
/// one shared scale: a size set on some text of a node is the user's and stays, with the rest.
pub(super) fn size_afresh(d: &Diagram, area: Xfrm, kids: &mut [Shape]) {
    let mut fresh = layout_raw(d, area);
    if fresh.len() != kids.len() {
        return;
    }
    let base = |p: &Paragraph| p.runs.first().and_then(|r| r.props.size).or(p.end_props.size);
    // (size generation starts from, size now) of every run.
    let mut sizes: Vec<(f64, f64)> = vec![];
    for (kid, (raw, _)) in kids.iter().zip(&fresh) {
        let (Some(kt), Some(rt)) = (&kid.text, &raw.text) else { continue };
        if kt.paragraphs.len() != rt.paragraphs.len() {
            return;
        }
        for (kp, rp) in kt.paragraphs.iter().zip(&rt.paragraphs) {
            let Some(b) = base(rp).filter(|b| b.is_finite() && *b > 0.0) else { return };
            for r in &kp.runs {
                let Some(now) = r.props.size else { return };
                sizes.push((b, now));
            }
        }
    }
    // Generation leaves every run at its starting size, or at that size times one shared scale,
    // rounded down to half a point ([`apply_scale`]). So each run bounds the scale to
    // `[now / b, (now + 0.5) / b)`, and the sizes are generation's only when one scale fits them all.
    if sizes.is_empty() {
        return;
    }
    let untouched = sizes.iter().all(|(b, now)| b == now);
    let lo = sizes.iter().map(|(b, now)| now / b).fold(0.0_f64, f64::max);
    let hi = sizes.iter().map(|(b, now)| (now + 0.5) / b).fold(f64::INFINITY, f64::min);
    // A scaled size is on the half-point grid: one that is not (13.75 beside 13.5) is the user's,
    // even where its bounds overlap the others'.
    let on_grid = sizes.iter().all(|(_, now)| (now * 2.0).fract() == 0.0);
    if !untouched && !(lo < hi && lo < 0.999 && on_grid) {
        return;
    }
    let scale = fresh.iter().map(|(sh, _)| word_scale(sh, 1.0, &OWN_SIZE)).fold(1.0_f64, f64::min);
    // Whether `now` is what generation makes of `start` at the scale the sizes were found at. An
    // indent the user set on a paragraph is not, and stays.
    let generated = |now: Option<f64>, start: Option<f64>, half_points: bool| match (now, start) {
        (None, None) => true,
        (Some(now), Some(start)) if untouched => now == start,
        (Some(now), Some(start)) => {
            let (a, b) = (start * lo, start * hi);
            let (min, max) = (a.min(b), a.max(b));
            if half_points {
                // The scale's upper bound is not reached: the largest half point below it. A
                // margin between two half points is no generated one, wherever it lies.
                let top = ((max * 2.0 - 1e-9).ceil() - 1.0) / 2.0;
                (now * 2.0).fract() == 0.0 && now >= (min * 2.0).floor() / 2.0 - 1e-9 && now <= top + 1e-9
            } else {
                now >= min - 1e-9 && now <= max + 1e-9
            }
        }
        _ => false,
    };
    for (kid, (raw, _)) in kids.iter_mut().zip(&mut fresh) {
        let unscaled = raw.text.clone();
        apply_scale(raw, scale);
        let (Some(kt), Some(rt), Some(ut)) = (&mut kid.text, &raw.text, &unscaled) else { continue };
        for ((kp, rp), up) in kt.paragraphs.iter_mut().zip(&rt.paragraphs).zip(&ut.paragraphs) {
            if let Some(size) = base(rp) {
                for r in &mut kp.runs {
                    r.props.size = Some(size);
                }
            }
            kp.end_props.size = rp.end_props.size;
            // Each on its own: a margin the user set leaves the indent generation's, to follow the scale.
            if generated(kp.props.margin_left, up.props.margin_left, true) {
                kp.props.margin_left = rp.props.margin_left;
            }
            if generated(kp.props.indent, up.props.indent, false) {
                kp.props.indent = rp.props.indent;
            }
        }
    }
}

/// A picture placeholder for node `node`: its picture when it has one, else a pale box.
pub(super) fn picture_shape(d: &Diagram, preset: &str, x: Xfrm, i: usize, node: usize) -> Shape {
    let mut sh = Shape { name: "Diagram picture".into(), xfrm: Some(x), geom: Geom::preset(preset), ..Default::default() };
    paint(d, &mut sh, i, true);
    if let Some(m) = d.nodes.get(node).and_then(|n| n.picture) {
        sh.fill = Some(Fill::Picture(deckcraft_model::style::PictureFill { media: m, ..Default::default() }));
        sh.line = Some(Line::solid(ColorRef::scheme(SchemeSlot::Lt1), 1.5));
    }
    sh
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcraft_model::text::Run;

    fn shape(runs: Vec<Run>) -> Shape {
        let mut sh = Shape { xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 40.0)), ..Default::default() };
        sh.text = Some(TextBody { paragraphs: vec![Paragraph { runs, ..Default::default() }], ..Default::default() });
        sh
    }

    /// A 20 pt title at 14.5 and a 14 pt bullet at 10 bound the scale to [0.725, 0.75): a 12 pt
    /// margin is 8.5 anywhere in it, and 9 only at the end the bound leaves out, so 9 is the user's.
    #[test]
    fn a_margin_only_the_excluded_scale_gives_is_the_users() {
        let node = |text: &str, level: u8| DiagramNode { text: text.into(), level, ..Default::default() };
        let d = Diagram { kind: "process".into(), nodes: vec![node("A", 0), node("b", 1)], ..Default::default() };
        let area = Xfrm::new(0.0, 0.0, 600.0, 300.0);
        let after = |margin: f64| {
            let mut kids: Vec<Shape> = layout_raw(&d, area).into_iter().map(|(sh, _)| sh).collect();
            for k in &mut kids {
                apply_scale(k, 0.73);
            }
            let bullet = |kids: &mut [Shape]| {
                let paras = kids.iter_mut().filter_map(|k| k.text.as_mut()).flat_map(|t| t.paragraphs.iter_mut());
                paras.filter(|p| p.props.margin_left.is_some()).map(|p| &mut p.props.margin_left).next().map(|m| m.replace(margin))
            };
            assert_eq!(bullet(&mut kids), Some(Some(8.5)), "generation gives the bullet an 8.5 pt margin at this scale");
            size_afresh(&d, area, &mut kids);
            bullet(&mut kids).unwrap()
        };
        assert_eq!(after(8.5), Some(12.0), "the generated margin follows the fresh layout");
        assert_eq!(after(9.0), Some(9.0), "a margin generation cannot give stays");
    }

    /// A 20 pt title at 18 and a 14 pt bullet at 12.5 bound the scale to [0.9, 0.925), where a 12 pt
    /// margin is 10.5 or 11. Generation rounds to half points, so 10.75 between them is the user's.
    #[test]
    fn a_margin_off_the_half_point_grid_is_the_users() {
        let node = |text: &str, level: u8| DiagramNode { text: text.into(), level, ..Default::default() };
        let d = Diagram { kind: "process".into(), nodes: vec![node("A", 0), node("b", 1)], ..Default::default() };
        let area = Xfrm::new(0.0, 0.0, 600.0, 300.0);
        let after = |margin: f64| {
            let mut kids: Vec<Shape> = layout_raw(&d, area).into_iter().map(|(sh, _)| sh).collect();
            for k in &mut kids {
                apply_scale(k, 0.9);
            }
            let bullet = |kids: &mut [Shape]| {
                let paras = kids.iter_mut().filter_map(|k| k.text.as_mut()).flat_map(|t| t.paragraphs.iter_mut());
                paras.filter(|p| p.props.margin_left.is_some()).map(|p| &mut p.props.margin_left).next().map(|m| m.replace(margin))
            };
            let made = bullet(&mut kids).flatten().unwrap();
            size_afresh(&d, area, &mut kids);
            (made, bullet(&mut kids).flatten().unwrap())
        };
        let (made, fresh) = after(11.0);
        assert!(fresh > 11.0, "a margin generation can give follows the fresh layout: {fresh}");
        assert_eq!(after(made).1, fresh, "and so does the one it gave");
        let off = made + 0.25;
        assert_eq!(after(off).1, off, "a margin between two half points stays");
    }

    #[test]
    fn a_word_split_across_runs_is_measured_whole() {
        let run = |t: &str| Run::new(t);
        // 10 characters at 18 pt need 108 pt; the line is 100 - 14.4 = 85.6 pt. Each half (54 pt) fits.
        let whole = word_scale(&shape(vec![run("Internatio")]), 1.0, &OWN_SIZE);
        assert!(whole < 1.0);
        let split = word_scale(&shape(vec![run("Inter"), run("natio")]), 1.0, &OWN_SIZE);
        assert!((split - whole).abs() < 1e-9, "{split} vs {whole}");
        // A space or a line break between the fragments ends the word.
        assert_eq!(word_scale(&shape(vec![run("Inter "), run("natio")]), 1.0, &OWN_SIZE), 1.0);
        let brk = Run { kind: RunKind::Break, ..Run::new("") };
        assert_eq!(word_scale(&shape(vec![run("Inter"), brk, run("natio")]), 1.0, &OWN_SIZE), 1.0);
    }
}
