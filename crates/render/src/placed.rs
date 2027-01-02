//! Laid-out text and action areas of a slide, in slide coordinates, without drawing — for exports
//! that put real text over a raster (PDF text layer, links), text extraction and slide-show hits.

use deckcraft_model::resolve::{self, Ctx};
use deckcraft_model::text::{Hyperlink, RunKind, TextBody};
use deckcraft_model::{Presentation, Shape, ShapeId, ShapeKind};
use deckcraft_text::{Fields, Opts, TextLayout};
use kurbo::{Affine, Point, Rect, Shape as _};

use crate::{SlideFields, shape_geometry, table};

/// One shape's text as drawn on the slide.
pub struct PlacedText {
    pub layout: TextLayout,
    /// Text-local → slide points (text rotation included, flips not: see [`crate::text_transform`]).
    /// Text-local space is the shape's own space, except inside a group whose child coordinates
    /// scale the shape: there the text is set at the shape's size on the slide, as the renderer
    /// draws it, so font sizes and insets stay in points.
    pub transform: Affine,
    pub body: TextBody,
}

/// A clickable area: a shape action or a text hyperlink.
pub struct PlacedLink {
    /// Slide-space bounding box.
    pub rect: Rect,
    pub link: Hyperlink,
    /// The shape that owns the link (for a text hyperlink, the shape holding the text).
    pub shape: ShapeId,
    /// Owning paragraph for a text link; `None` for the shape's own action.
    pub para: Option<usize>,
}

/// One visual piece of a text Mouse Over action. Pieces of the same logical span share `span`,
/// including across line wraps and formatting runs. These are not click/PDF links.
pub struct PlacedHover {
    /// Text-local line segment, before its shape/group/text rotation.
    pub rect: Rect,
    pub transform: Affine,
    pub link: Hyperlink,
    pub shape: ShapeId,
    pub span: usize,
    /// Owning paragraph, retained independently of formatting and line-wrap pieces.
    pub para: usize,
    inverse: Option<Affine>,
    path: Option<kurbo::BezPath>,
}

impl PlacedHover {
    pub fn contains(&self, at: Point) -> bool {
        self.contains_with(at, crate::ParaState::default())
    }

    /// Match the paragraph's drawn visibility, alpha and text-local translation.
    pub fn contains_with(&self, at: Point, para: crate::ParaState) -> bool {
        para.visible
            && para.opacity > 0.001
            && self.inverse.is_some_and(|inverse| {
                let at = inverse * at - para.offset;
                self.path.as_ref().map_or_else(|| self.rect.contains(at), |path| path.winding(at) != 0)
            })
    }
}

/// Visible character areas, independent of whether the run has an action.
struct TextHit {
    rect: Rect,
    inverse: Option<Affine>,
    path: Option<kurbo::BezPath>,
    para: usize,
}

impl TextHit {
    fn contains(&self, at: Point, para: crate::ParaState) -> bool {
        para.visible
            && para.opacity > 0.001
            && self.inverse.is_some_and(|inverse| {
                let at = inverse * at - para.offset;
                self.path.as_ref().map_or_else(|| self.rect.contains(at), |path| path.winding(at) != 0)
            })
    }
}

/// A shape of the slide itself (not of its layout or master) with its slide-space bounding box:
/// what a click in a slide show lands on.
pub struct PlacedShape {
    pub id: ShapeId,
    /// Index into [`Placed::shapes`] of the group this shape is in.
    pub parent: Option<usize>,
    pub is_group: bool,
    /// Slide-space bounding box.
    pub rect: Rect,
    /// The shape's own action (Insert ▸ Action), not its text hyperlinks.
    pub link: Option<Hyperlink>,
    /// Mouse Over is independent of the shape's click action.
    pub hover: Option<Hyperlink>,
    transform: Affine,
    parent_transform: Affine,
    camera: Affine,
    bounds: Rect,
    hit_bounds: Rect,
    table: bool,
    filled: bool,
    object_frame: bool,
    audio: Option<(kurbo::BezPath, kurbo::BezPath, f64)>,
    text: Vec<TextHit>,
    geometry: deckcraft_geom::preset::Geometry,
    stroke_paths: Vec<kurbo::BezPath>,
    stroke_inverse: Option<Affine>,
    inverse: Option<Affine>,
    stroke_width: f64,
}

impl PlacedShape {
    /// Test the actual transformed outline, not the axis-aligned click bounding box. Click
    /// placement is deliberately unchanged; Mouse Over uses this more precise geometry.
    pub fn contains(&self, at: Point) -> bool {
        self.contains_with(at, |_| crate::ParaState::default())
    }

    /// Include ordinary visible text, with the same paragraph animation as the raster.
    pub fn contains_with(&self, at: Point, para: impl Fn(usize) -> crate::ParaState) -> bool {
        let Some(inverse) = self.inverse else { return false };
        let local = inverse * at;
        if self.is_group {
            return false; // Children supply the painted hit, then the show walks actionable ancestors.
        }
        let inside = self.hit_bounds.contains(local)
            && (self.table
                || self.object_frame
                || (self.filled
                    && self.geometry.paths.iter().any(|p| {
                        let winding = p.path.winding(local);
                        p.fill != deckcraft_geom::preset::FillMode::None && if p.even_odd { winding % 2 != 0 } else { winding != 0 }
                    })));
        inside
            || self
                .audio
                .as_ref()
                .is_some_and(|(speaker, waves, width)| speaker.winding(local) != 0 || deckcraft_geom::dist_to_path(waves, local) <= width / 2.0)
            || self.text.iter().any(|text| text.contains(at, para(text.para)))
            || (self.stroke_width > 0.0
                && self.stroke_inverse.is_some_and(|inverse| {
                    let at = inverse * at;
                    if self.stroke_paths.is_empty() {
                        self.geometry.paths.iter().filter(|p| p.stroke).any(|p| deckcraft_geom::dist_to_path(&p.path, at) <= self.stroke_width / 2.0)
                    } else {
                        self.stroke_paths.iter().any(|path| deckcraft_geom::dist_to_path(path, at) <= self.stroke_width / 2.0)
                    }
                }))
    }

    /// Undo the same local animation transform the renderer applies, retaining the authored
    /// group transforms. Revealed-out portions cannot receive Mouse Over.
    pub fn hover_point(&self, at: Point, state: deckcraft_anim::AnimState) -> Option<Point> {
        if state.is_identity() {
            return self.inverse.map(|_| at);
        }
        let center = self.bounds.center().to_vec2();
        let around = Affine::translate(center)
            * Affine::rotate(state.rotate.to_radians())
            * Affine::scale_non_uniform(state.scale_x, state.scale_y)
            * Affine::translate(-center);
        let offset = self.parent_transform * Point::new(state.offset_x, state.offset_y) - self.parent_transform * Point::ORIGIN;
        let m = Affine::translate(offset) * self.transform * around * self.camera;
        let local = inverse(m)? * at;
        if let Some([l, t, r, b]) = state.clip
            && !Rect::new(l * self.bounds.width(), t * self.bounds.height(), r * self.bounds.width(), b * self.bounds.height()).contains(local)
        {
            return None;
        }
        Some(self.transform * self.camera * local)
    }
}

fn inverse(m: Affine) -> Option<Affine> {
    let det = m.determinant();
    (det.is_finite() && det.abs() > 1e-12).then(|| m.inverse())
}

#[derive(Default)]
pub struct Placed {
    next_span: usize,
    pub texts: Vec<PlacedText>,
    pub links: Vec<PlacedLink>,
    pub hovers: Vec<PlacedHover>,
    /// The slide's own shapes in drawing order (back to front; a group before its children). Hidden
    /// shapes are left out.
    pub shapes: Vec<PlacedShape>,
}

/// Text and links of slide `index` (master and layout graphics first, as rendered).
pub fn place_slide(pres: &Presentation, index: usize) -> Placed {
    place_slide_with(pres, index, &crate::RenderOpts::default())
}

/// [`place_slide`] with the render options the slide was drawn with, so date fields take the same
/// date and time as the raster (`opts.now`).
pub fn place_slide_with(pres: &Presentation, index: usize, opts: &crate::RenderOpts) -> Placed {
    let mut out = Placed::default();
    let Some(slide) = pres.slides.get(index) else { return out };
    let Some(rctx) = Ctx::for_slide(pres, slide) else { return out };
    let fields = SlideFields::new(pres.slide_number(index), pres.header_footer.footer_text.clone(), opts);
    let (show_layout, show_master) = resolve::show_master_shapes(slide, rctx.layout);
    if show_master {
        let mctx = Ctx::for_master(pres, rctx.master);
        for s in rctx.master.shapes.iter().filter(|s| s.ph.is_none()) {
            place(&mut out, &mctx, &fields, s, Affine::IDENTITY, 0, None, false, None);
        }
    }
    if show_layout && let Some(l) = rctx.layout {
        let lctx = Ctx::for_layout(pres, rctx.master, l);
        for s in l.shapes.iter().filter(|s| s.ph.is_none()) {
            place(&mut out, &lctx, &fields, s, Affine::IDENTITY, 0, None, false, None);
        }
    }
    for s in &slide.shapes {
        place(&mut out, &rctx, &fields, s, Affine::IDENTITY, 0, None, true, opts.state);
    }
    out
}

/// The header, date, footer and page-number text of a notes or handout `master`, laid out in its
/// placeholders (master points) with their own formatting and wrapping, for page `n`. The page
/// number placeholder shows `n` in its first run's formatting.
pub fn place_master_texts(pres: &Presentation, master: &deckcraft_model::Master, n: usize) -> Vec<PlacedText> {
    use deckcraft_model::PhType;
    let mut out = Placed::default();
    let ctx = Ctx::for_master(pres, master);
    let fields = SlideFields::new(u32::try_from(n).unwrap_or(u32::MAX), pres.header_footer.footer_text.clone(), &crate::RenderOpts::default());
    for s in master.shapes.iter().filter(|s| matches!(s.ph_type(), Some(PhType::Header | PhType::Date | PhType::Footer | PhType::SlideNum))) {
        let mut s = s.clone();
        if s.ph_type() == Some(PhType::SlideNum) {
            let mut body = s.text.clone().unwrap_or_default();
            let props =
                body.paragraphs.first().and_then(|p| p.runs.first().map(|r| r.props.clone()).or(Some(p.end_props.clone()))).unwrap_or_default();
            let mut para = body.paragraphs.first().cloned().unwrap_or_default();
            para.runs = vec![deckcraft_model::text::Run::with(n.to_string(), props)];
            body.paragraphs = vec![para];
            s.text = Some(body);
        }
        place(&mut out, &ctx, &fields, &s, Affine::IDENTITY, 0, None, false, None);
    }
    out.texts
}

/// `group` is the index in `out.shapes` of the enclosing group; `own` is true for the slide's own
/// shapes (recorded in `out.shapes`), false for the layout's and master's.
#[allow(clippy::too_many_arguments)]
fn place(
    out: &mut Placed,
    rctx: &Ctx,
    fields: &SlideFields,
    s: &Shape,
    parent: Affine,
    depth: usize,
    group: Option<usize>,
    own: bool,
    state: Option<&dyn Fn(ShapeId) -> crate::ShapeState>,
) {
    if depth > 32 || s.hidden {
        return;
    }
    let x = resolve::xfrm(rctx, s);
    if !x.is_finite() {
        return;
    }
    let m = parent * x.affine();
    let camera = crate::camera_turn(rctx, s, x.w, x.h).unwrap_or(Affine::IDENTITY);
    let hovered = m * camera;
    let animated = state
        .map(|state| {
            let st = state(s.id);
            let center = Point::new(x.w / 2.0, x.h / 2.0).to_vec2();
            parent
                * Affine::translate(st.offset)
                * x.affine()
                * Affine::translate(center)
                * Affine::rotate(st.rotate.to_radians())
                * Affine::scale_non_uniform(st.scale.0, st.scale.1)
                * Affine::translate(-center)
                * camera
        })
        .unwrap_or(hovered);
    let rect = m.transform_rect_bbox(Rect::new(0.0, 0.0, x.w, x.h));
    if let Some(link) = &s.click {
        out.links.push(PlacedLink { rect, link: link.clone(), shape: s.id, para: None });
    }
    let me = if own {
        let geometry = crate::geometry::scaled_geometry(s, animated, depth, x.w, x.h);
        let line = resolve::line(rctx, s).0;
        let stroke_width = if line.fill.as_ref().is_some_and(|f| !f.is_none()) { line.width.unwrap_or(0.75).max(0.0) } else { 0.0 };
        let stroke_transform = if depth > 0 { animated } else { Affine::IDENTITY };
        let stroke_paths = if stroke_width > 0.0 && depth > 0 {
            geometry
                .paths
                .iter()
                .filter(|p| p.stroke)
                .map(|p| {
                    let mut path = p.path.clone();
                    path.apply_affine(stroke_transform);
                    path
                })
                .collect()
        } else {
            Vec::new()
        };
        out.shapes.push(PlacedShape {
            id: s.id,
            parent: group,
            is_group: matches!(s.kind, ShapeKind::Group { .. }),
            rect,
            link: s.click.clone(),
            hover: s.hover.clone(),
            transform: m,
            parent_transform: parent,
            camera,
            bounds: Rect::new(0.0, 0.0, x.w, x.h),
            hit_bounds: Rect::new(0.0, 0.0, x.w, x.h),
            table: matches!(s.kind, ShapeKind::Table(_)),
            filled: match &s.kind {
                ShapeKind::Picture { fill } => fill.alpha.unwrap_or(1.0) > 0.0 || crate::paint::picture_draws_fill(rctx, s),
                ShapeKind::Media(clip) => clip.poster.is_some(),
                ShapeKind::Chart(_) | ShapeKind::Opaque { preview: Some(_), .. } => false,
                _ => resolve::fill(rctx, s).0.is_some_and(|f| !f.is_none()),
            },
            object_frame: matches!(&s.kind, ShapeKind::Chart(_) | ShapeKind::Opaque { preview: Some(_), .. })
                || matches!(&s.kind, ShapeKind::Media(clip) if clip.video && clip.poster.is_none()),
            audio: matches!(&s.kind, ShapeKind::Media(clip) if !clip.video).then(|| crate::paint::audio_paths(Rect::new(0.0, 0.0, x.w, x.h))),
            text: Vec::new(),
            geometry,
            inverse: inverse(m * camera),
            stroke_paths,
            stroke_inverse: if depth > 0 { inverse(hovered).map(|back| animated * back) } else { inverse(hovered) },
            stroke_width,
        });
        Some(out.shapes.len() - 1)
    } else {
        None
    };
    match &s.kind {
        ShapeKind::Group { children, child } => {
            let ch = Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
            let gm = parent * deckcraft_geom::group_child_affine(&x, ch);
            for c in children {
                place(out, rctx, fields, c, gm, depth + 1, me, own, state);
            }
        }
        ShapeKind::Table(t) => {
            // Cell text, laid out exactly as the table draws it.
            // The table's style is looked up once, not once per cell.
            let def = table::resolve_style(rctx, t);
            let cells = table::cell_rects(t, &table::row_heights(rctx, t, fields));
            if let Some(i) = me
                && let Some(bounds) = cells.iter().map(|(_, _, rect)| *rect).reduce(|a, b| a.union(b))
            {
                out.shapes[i].hit_bounds = bounds;
            }
            for (r, c, rect) in cells {
                let Some(cell) = t.cell(r, c).filter(|cell| !cell.text.is_empty()) else { continue };
                let body = table::cell_body_with_def(rctx, def, t, r, c, cell);
                let tmp = Shape::table_cell(body.clone());
                place_text(out, rctx, fields, s.id, &tmp, &body, rect, m, None, me);
            }
        }
        ShapeKind::Chart(_) | ShapeKind::Ink { .. } => {}
        _ => {
            let Some(body) = s.text.as_ref().filter(|b| !b.is_empty()) else { return };
            // Placed space is slide points, so `m` is also the shape's transform relative to them.
            let (tw, th, tm) = text_space(m, m, depth, x.w, x.h);
            let tr = shape_geometry(s, tw, th).text_rect;
            let (hw, hh, hm) = text_space(animated, animated, depth, x.w, x.h);
            // Dispatch undoes shape animation before testing. Keep the newly laid-out line
            // boxes in that unanimated space, not a scaled copy of the authored layout.
            let hm = inverse(animated).map(|back| hovered * back * hm).unwrap_or(hm);
            let htr = if (hw, hh) == (tw, th) { tr } else { shape_geometry(s, hw, hh).text_rect };
            place_text(out, rctx, fields, s.id, s, body, tr, tm, Some((htr, hm)), me);
        }
    }
}

/// Lay out `body` in text rect `tr` of shape `s` (text-local → slide `m`) and record it and its hyperlinks.
#[allow(clippy::too_many_arguments)]
fn place_text(
    out: &mut Placed,
    rctx: &Ctx,
    fields: &SlideFields,
    owner: ShapeId,
    s: &Shape,
    body: &TextBody,
    tr: Rect,
    m: Affine,
    hover_space: Option<(Rect, Affine)>,
    owner_index: Option<usize>,
) {
    let layout = deckcraft_text::layout(rctx, s, body, &Opts { rect: tr, fields, prompt_color: None, no_shrink: false });
    let (hover_rect, hover_m) = hover_space.unwrap_or((tr, m));
    let m = crate::text_transform(m, tr, layout.rotation);
    // Field runs carry their saved text (`‹#›`); the layout drew their values, so the body that
    // goes with it (character offsets, text layer) must hold the same values.
    let mut placed = body.clone();
    for (pi, para) in body.paragraphs.iter().enumerate() {
        for (ri, run) in para.runs.iter().enumerate() {
            let RunKind::Field { field } = &run.kind else { continue };
            let lang = resolve::run(rctx, s, para, &run.props).lang;
            if let Some(v) = fields.field_in(field, lang.as_deref())
                && let Some(out_run) = placed.paragraphs.get_mut(pi).and_then(|p| p.runs.get_mut(ri))
            {
                out_run.text = v;
                out_run.kind = RunKind::Text;
            }
        }
    }
    // Text hyperlinks: one box per line segment of a linked run.
    for run in layout.runs.iter().filter(|r| r.link && !r.glyphs.is_empty()) {
        let Some(link) = run_link(&placed, run.para, run.chars.0) else { continue };
        let Some(line) = layout.lines.iter().find(|l| l.para == run.para && l.start <= run.chars.0 && run.chars.0 <= l.end) else { continue };
        // The run's visual extent (right-to-left runs run from right to left).
        let first = run.glyphs.first().map(|g| g.1).unwrap_or(0.0);
        let (x0, x1) = line.span(run.chars.0, run.chars.1).unwrap_or((first, first));
        let r = Rect::new(x0, line.top, x1, line.bottom);
        out.links.push(PlacedLink { rect: m.transform_rect_bbox(r), link, shape: owner, para: Some(run.para) });
    }
    if let Some(index) = owner_index {
        if hover_rect == tr {
            let warp = crate::text_warp(rctx, s, hover_rect).filter(|_| layout.rotation == 0.0);
            let transform = crate::text_transform(hover_m, hover_rect, layout.rotation);
            place_text_hits(&mut out.shapes[index].text, &placed, &layout, transform, warp.as_ref());
            place_hovers(out, owner, &placed, &layout, transform, warp.as_ref());
        } else {
            // A grouped camera can change the rendered text's point-size box. Keep legacy
            // click/export placement intact; only this genuinely different hover box needs
            // another cached layout, never a layout during pointer dispatch.
            let hover_layout = deckcraft_text::layout(rctx, s, body, &Opts { rect: hover_rect, fields, prompt_color: None, no_shrink: false });
            let hover_m = crate::text_transform(hover_m, hover_rect, hover_layout.rotation);
            let warp = crate::text_warp(rctx, s, hover_rect).filter(|_| hover_layout.rotation == 0.0);
            place_text_hits(&mut out.shapes[index].text, &placed, &hover_layout, hover_m, warp.as_ref());
            place_hovers(out, owner, &placed, &hover_layout, hover_m, warp.as_ref());
        }
    }
    out.texts.push(PlacedText { layout, transform: m, body: placed });
}

/// Character boxes exclude whitespace and transparent runs, but retain paragraph identity so
/// hidden/moving text cannot activate its owner or cover another target.
fn place_text_hits(out: &mut Vec<TextHit>, body: &TextBody, layout: &TextLayout, transform: Affine, warp: Option<&deckcraft_geom::warp::Warp>) {
    let inverse = inverse(transform);
    let first = out.len();
    let mut regions = Vec::new();
    // Glyph cells only name cluster heads. Keep their paint visibility beside the logical
    // characters so every ligature portion follows the head's paint, not its own model style.
    let mut chars: Vec<Vec<(char, bool)>> =
        body.paragraphs.iter().map(|p| p.runs.iter().flat_map(|r| r.content().chars()).map(|ch| (ch, false)).collect()).collect();
    let visible =
        |run: &deckcraft_text::GlyphRun| (run.alpha > 0.0 && run.color.a > 0) || run.outline.is_some_and(|(color, width)| color.a > 0 && width > 0.0);
    for run in layout.runs.iter().filter(|run| visible(run)) {
        for &(at, _) in &run.cells {
            if let Some((_, painted)) = chars.get_mut(run.para).and_then(|chars| chars.get_mut(at)) {
                *painted = true;
            }
        }
    }
    for run in &layout.runs {
        if run.chars.0 == run.chars.1 {
            if !visible(run) {
                continue;
            }
            // Generated glyph markers have no logical characters or caret boxes. Their ink
            // bounds, not the paragraph's hanging indent, supply the owner hit.
            for &(gid, x, y) in &run.glyphs {
                let Some(index) = crate::warp::line_of_scan(layout, run.para, y) else { continue };
                let glyph = crate::glyph(&run.face, gid);
                if glyph.elements().is_empty() {
                    continue;
                }
                let glyph_transform = crate::glyph_place(run, gid, x, y) * Affine::scale(run.size / run.face.upem.max(1.0));
                let rect = glyph_transform.transform_rect_bbox(glyph.bounding_box());
                out.push(TextHit { rect, inverse, path: None, para: run.para });
                if warp.is_some() {
                    regions.push((index, rect));
                }
            }
            continue;
        }
        let Some(&(first_line, count)) = layout.para_lines.get(run.para) else { continue };
        let lines = &layout.lines[first_line..first_line + count];
        let local_index = lines.partition_point(|line| line.end <= run.chars.0);
        let Some(line) = lines.get(local_index) else { continue };
        let index = first_line + local_index;
        let Some(chars) = chars.get(run.para) else { continue };
        for at in run.chars.0..run.chars.1.min(line.end) {
            if chars.get(at).is_none_or(|(ch, _)| ch.is_whitespace())
                || line.cluster_heads.get(at - line.start).and_then(|&head| chars.get(head)).is_none_or(|(_, painted)| !painted)
            {
                continue;
            }
            let Some(&(x0, x1)) = line.edges.get(at - line.start).filter(|(x0, x1)| x1 > x0) else { continue };
            if let Some(last) = out[first..]
                .last_mut()
                .filter(|last| last.para == run.para && last.rect.y0 == line.top && last.rect.y1 == line.bottom && last.rect.x1 == x0)
            {
                last.rect.x1 = x1;
                if let Some((_, rect)) = regions.last_mut() {
                    *rect = last.rect;
                }
            } else {
                let rect = Rect::new(x0, line.top, x1, line.bottom);
                out.push(TextHit { rect, inverse, path: None, para: run.para });
                if warp.is_some() {
                    regions.push((index, rect));
                }
            }
        }
    }
    if let Some(warp) = warp {
        for (hit, path) in out[first..].iter_mut().zip(crate::warp::hover_paths(layout, warp, &regions)) {
            hit.path = Some(path);
        }
    }
    // Picture markers are drawn separately, without WordArt mapping.
    for marker in &layout.picture_bullets {
        if crate::images::decode_visible_marker(&marker.data, marker.bounds.width().max(marker.bounds.height())).is_some() {
            out.push(TextHit { rect: marker.bounds, inverse, path: None, para: marker.para });
        }
    }
}

/// Coalesce adjoining model runs only, not matching actions elsewhere in a paragraph. Shaping
/// and wrapping cannot change this identity. Reuse the existing line edges: no second layout.
fn place_hovers(
    out: &mut Placed,
    owner: ShapeId,
    body: &TextBody,
    layout: &TextLayout,
    transform: Affine,
    warp: Option<&deckcraft_geom::warp::Warp>,
) {
    let inverse = inverse(transform);
    let first = out.hovers.len();
    let mut regions = Vec::new();
    for (para, p) in body.paragraphs.iter().enumerate() {
        let mut runs = p.runs.iter().peekable();
        let mut start = 0;
        while let Some(run) = runs.next() {
            let mut end = start + run.char_len();
            if let Some(link) = &run.props.hover {
                while let Some(next) = runs.peek().filter(|next| next.props.hover.as_ref() == Some(link)) {
                    end += next.char_len();
                    runs.next();
                }
                let span = out.next_span;
                out.next_span += 1;
                for (line_index, line) in
                    layout.lines.iter().enumerate().filter(|(_, line)| line.para == para && line.start < end && line.end > start)
                {
                    for (x0, x1) in line.spans(start, end) {
                        if x1 > x0 {
                            out.hovers.push(PlacedHover {
                                rect: Rect::new(x0, line.top, x1, line.bottom),
                                transform,
                                link: link.clone(),
                                shape: owner,
                                span,
                                para,
                                inverse,
                                path: None,
                            });
                            if warp.is_some() {
                                regions.push((line_index, Rect::new(x0, line.top, x1, line.bottom)));
                            }
                        }
                    }
                }
            }
            start = end;
        }
    }
    if let Some(warp) = warp {
        for (hover, path) in out.hovers[first..].iter_mut().zip(crate::warp::hover_paths(layout, warp, &regions)) {
            hover.path = Some(path);
        }
    }
}

/// The size and transform a shape's text is set in. `rel` is the shape's transform relative to
/// slide points and `m` the one its text is drawn under; `depth` is its group nesting. Inside a
/// group whose child coordinates scale the shape, the text is set at the shape's size in slide
/// points under `m` with that scale taken out, so insets and font sizes stay in points; otherwise
/// in `w` × `h` under `m` itself.
pub(crate) fn text_space(rel: Affine, m: Affine, depth: usize, w: f64, h: f64) -> (f64, f64, Affine) {
    let c = rel.as_coeffs();
    let (sx, sy) = (c[0].hypot(c[1]), c[2].hypot(c[3]));
    let ok = |k: f64| k.is_finite() && k > 1e-9;
    if depth == 0 || !ok(sx) || !ok(sy) || ((sx - 1.0).abs() < 1e-9 && (sy - 1.0).abs() < 1e-9) {
        return (w, h, m);
    }
    let (tw, th) = (w * sx, h * sy);
    if !tw.is_finite() || !th.is_finite() {
        return (w, h, m);
    }
    (tw, th, m * Affine::scale_non_uniform(1.0 / sx, 1.0 / sy))
}

/// The hyperlink of the model run containing character `at` of paragraph `para`.
fn run_link(body: &TextBody, para: usize, at: usize) -> Option<Hyperlink> {
    let p = body.paragraphs.get(para)?;
    let mut pos = 0;
    for r in &p.runs {
        let n = r.char_len();
        if at < pos + n.max(1) {
            return r.props.link.clone();
        }
        pos += n;
    }
    None
}

/// The outlines of shape `s`'s text as drawn, in the space `m` maps shape-local points to, and
/// the colour of its first visible run: what Merge Shapes turns letters into. Empty when the
/// shape has no text.
pub fn text_outline(rctx: &Ctx, s: &Shape, m: Affine) -> (kurbo::BezPath, Option<deckcraft_color::Rgba>) {
    let mut out = kurbo::BezPath::new();
    let Some(body) = s.text.as_ref().filter(|b| !b.is_empty()) else { return (out, None) };
    let x = resolve::xfrm(rctx, s);
    let tr = shape_geometry(s, x.w, x.h).text_rect;
    let layout = deckcraft_text::layout(rctx, s, body, &Opts { rect: tr, fields: &deckcraft_text::NoFields, prompt_color: None, no_shrink: false });
    let m = crate::text_transform(m, tr, layout.rotation);
    let mut first = None;
    for run in &layout.runs {
        let k = run.size / run.face.upem.max(1.0);
        let skew = if run.fake_italic { Affine::new([1.0, 0.0, -0.2, 1.0, 0.0, 0.0]) } else { Affine::IDENTITY };
        for (gid, gx, gy) in &run.glyphs {
            let path = crate::glyph(&run.face, *gid);
            if path.elements().is_empty() {
                continue;
            }
            if first.is_none() && run.color.a > 0 {
                first = Some(run.color);
            }
            let at = m * crate::glyph_place(run, *gid, *gx, *gy) * skew * Affine::scale(k);
            out.extend(path.elements().iter().map(|e| at * *e));
        }
    }
    (out, first)
}
