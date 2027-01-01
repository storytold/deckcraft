//! Home ▸ New Slide ▸ Reuse Slides: insert slides from another presentation.
//!
//! The slides take the destination's look by default: each one goes on the destination layout that
//! has the same placeholders (type, idx and orientation; the one of the same name when several do),
//! else a copy of its own layout joins the destination's master, as PowerPoint does (named `1_L2` when `L2` is taken); with `keepFormatting` the source
//! master and its layouts come along. Pictures, media and sounds are copied under fresh ids, and shape ids are
//! renumbered with animations, triggers and connector ends following them. Links to another
//! reused slide follow its copy, and links to a slide that was not reused are removed, on the
//! slides, their notes and any master and layouts that come along. Where removing one would show a
//! link from an imported master or layout style, those styles give up their links and the text
//! that inherited them keeps them in its own list style.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use deckcraft_model::table::TableStyleDef;
use deckcraft_model::text::{Action, Hyperlink, ListStyle, RunProps, Spacing, TextBody};
use deckcraft_model::{Layout, LayoutId, Master, MasterId, MediaId, Presentation, Shape, ShapeId, ShapeKind, Slide, SlideId, resolve};
use serde_json::{Value, json};

use super::{CommandSpec, NO_ID_SPACE, bad, bool_or, cmd, has_doc, usize_param};
use crate::{Result, Session, media_refs};

/// Scale physical measurements in imported content to the destination slide's coordinate space.
/// Text has one size, so it uses the geometric mean of the horizontal and vertical scale.
fn scale_text(t: &mut TextBody, sx: f64, sy: f64) {
    let unit = (sx * sy).sqrt();
    for v in [&mut t.body.inset_l, &mut t.body.inset_r, &mut t.body.col_spacing].into_iter().flatten() {
        *v *= sx;
    }
    for v in [&mut t.body.inset_t, &mut t.body.inset_b].into_iter().flatten() {
        *v *= sy;
    }
    scale_list(&mut t.list_style, sx, unit);
    for p in &mut t.paragraphs {
        for v in [&mut p.props.margin_left, &mut p.props.margin_right, &mut p.props.indent, &mut p.props.default_tab].into_iter().flatten() {
            *v *= sx;
        }
        if let Some(stops) = &mut p.props.tabs {
            for stop in stops {
                stop.pos *= sx;
            }
        }
        for spacing in [&mut p.props.line_spacing, &mut p.props.space_before, &mut p.props.space_after] {
            if let Some(Spacing::Pts(v)) = spacing {
                *v *= unit;
            }
        }
        if let Some(v) = &mut p.props.bullet_size_points {
            *v *= unit;
        }
        scale_run(&mut p.def_props, unit);
        scale_run(&mut p.end_props, unit);
        for r in &mut p.runs {
            scale_run(&mut r.props, unit);
        }
    }
}

fn scale_list(list: &mut ListStyle, sx: f64, unit: f64) {
    for level in list.levels.iter_mut().flatten() {
        for v in
            [&mut level.para.margin_left, &mut level.para.margin_right, &mut level.para.indent, &mut level.para.default_tab].into_iter().flatten()
        {
            *v *= sx;
        }
        for spacing in [&mut level.para.line_spacing, &mut level.para.space_before, &mut level.para.space_after] {
            if let Some(Spacing::Pts(v)) = spacing {
                *v *= unit;
            }
        }
        if let Some(v) = &mut level.para.bullet_size_points {
            *v *= unit;
        }
        scale_run(&mut level.run, unit);
    }
}

fn scale_run(run: &mut RunProps, factor: f64) {
    for v in [&mut run.size, &mut run.spacing, &mut run.kern, &mut run.soft_edge].into_iter().flatten() {
        *v *= factor;
    }
}

fn scale_shapes(shapes: &mut [deckcraft_model::Shape], sx: f64, sy: f64, depth: usize) {
    if depth > 64 {
        return;
    }
    let unit = (sx * sy).sqrt();
    for shape in shapes {
        if let Some(x) = &mut shape.xfrm {
            x.x *= sx;
            x.w *= sx;
            x.y *= sy;
            x.h *= sy;
        }
        if let Some(text) = &mut shape.text {
            scale_text(text, sx, sy);
        }
        match &mut shape.kind {
            ShapeKind::Table(table) => {
                for col in &mut table.cols {
                    *col *= sx;
                }
                for row in &mut table.rows {
                    row.height *= sy;
                    for cell in &mut row.cells {
                        if let Some(margins) = &mut cell.margins {
                            if let Some(v) = margins.get_mut(0) {
                                *v *= sx;
                            }
                            if let Some(v) = margins.get_mut(1) {
                                *v *= sx;
                            }
                            if let Some(v) = margins.get_mut(2) {
                                *v *= sy;
                            }
                            if let Some(v) = margins.get_mut(3) {
                                *v *= sy;
                            }
                        }
                        scale_text(&mut cell.text, sx, sy);
                    }
                }
            }
            ShapeKind::Group { children, child } => {
                child.x *= sx;
                child.w *= sx;
                child.y *= sy;
                child.h *= sy;
                scale_shapes(children, sx, sy, depth + 1);
            }
            _ => {}
        }
        if let Some(effects) = &mut shape.effects {
            for shadow in [&mut effects.outer_shadow, &mut effects.inner_shadow].into_iter().flatten() {
                shadow.blur *= unit;
                shadow.dist *= unit;
            }
            if let Some(glow) = &mut effects.glow {
                glow.radius *= unit;
            }
            if let Some(reflection) = &mut effects.reflection {
                reflection.blur *= unit;
                reflection.dist *= unit;
            }
        }
    }
}

fn scale_master(master: &mut Master, sx: f64, sy: f64) {
    scale_shapes(&mut master.shapes, sx, sy, 0);
    let unit = (sx * sy).sqrt();
    scale_list(&mut master.title_style, sx, unit);
    scale_list(&mut master.body_style, sx, unit);
    scale_list(&mut master.other_style, sx, unit);
    for layout in &mut master.layouts {
        scale_shapes(&mut layout.shapes, sx, sy, 0);
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "slide.reuseList",
            "List Slides to Reuse",
            [],
            None,
            "{path | data: base64, name?} → {name, slides: [{index, title, hidden}]}: the slides of another presentation, for choosing which ones `slide.reuse` brings in",
            has_doc,
            reuse_list
        ),
        cmd!(
            "slide.reuse",
            "Reuse Slides…",
            ["Home", "Slides", "New Slide"],
            None,
            "{path? | data: base64, name?, slides?: [index] (0-based, default all), keepFormatting?: bool (default false: use the destination theme), at?: index (default after the current slide)}",
            has_doc,
            reuse
        ),
    ]
}

fn reuse_list(_s: &mut Session, p: &Value) -> Result<Value> {
    let (name, bytes) = super::insert::media_bytes(p, "slide.reuseList")?;
    let src = super::file::open_presentation(&name, &bytes)?;
    let slides: Vec<Value> =
        src.slides.iter().enumerate().map(|(index, sl)| json!({"index": index, "title": sl.title(), "hidden": sl.hidden})).collect();
    Ok(json!({"name": name, "slides": slides}))
}

/// Point every media id under `x` at its copy in the destination (`map`: source → destination).
fn remap(map: &HashMap<MediaId, MediaId>) -> impl FnMut(&mut MediaId) + '_ {
    move |id: &mut MediaId| {
        if let Some(to) = map.get(id) {
            *id = *to;
        }
    }
}

fn shape_ids(shapes: &[deckcraft_model::Shape]) -> Vec<ShapeId> {
    let mut v = vec![];
    deckcraft_model::walk(shapes, &mut |sh, _| v.push(sh.id));
    v
}

/// Point connector ends at the renumbered shapes.
fn remap_connectors(shapes: &mut [deckcraft_model::Shape], map: &HashMap<ShapeId, ShapeId>, depth: usize) {
    if depth > 64 {
        return;
    }
    for sh in shapes {
        if let ShapeKind::Connector { start, end } = &mut sh.kind {
            for c in [start, end] {
                if let Some((id, _)) = c.as_mut() {
                    *id = map.get(id).copied().unwrap_or(*id);
                }
            }
        }
        if let Some(ch) = sh.children_mut() {
            remap_connectors(ch, map, depth + 1);
        }
    }
}

/// Point a link to a reused slide at its copy (`map`: source → destination). A link to a slide
/// left behind is removed, and a zoom's return to one is cleared, since the source id may name an
/// unrelated slide of the destination deck. Returns the link as it was when it lost its target or
/// return, for counting. Web and relative links stay.
fn relink(h: &mut Option<Hyperlink>, map: &HashMap<SlideId, SlideId>) -> Option<Hyperlink> {
    let link = h.as_mut()?;
    let before = link.clone();
    if let Action::Slide { slide } = &mut link.action {
        let Some(to) = map.get(slide) else {
            *h = None;
            return Some(before);
        };
        *slide = *to;
    }
    if let Some(z) = link.zoom_return {
        link.zoom_return = map.get(&z).copied();
        if link.zoom_return.is_none() {
            return Some(before);
        }
    }
    None
}

/// `relink`, adding one to `lost` for each link that lost its target or return.
fn relink_counted(h: &mut Option<Hyperlink>, map: &HashMap<SlideId, SlideId>, lost: &mut usize) {
    if relink(h, map).is_some() {
        *lost += 1;
    }
}

/// Relink a text body's click and hover links. `shared` holds the imported styles it inherits
/// from, nearest first, as they were before relinking. With `prompt`, a link the text has only
/// from its own list style is relinked but not counted.
fn relink_text(t: &mut TextBody, shared: &[&ListStyle], prompt: bool, map: &HashMap<SlideId, SlideId>, lost: &mut usize) {
    let inherited = |of: fn(&RunProps) -> &Option<Hyperlink>| -> Vec<Option<Hyperlink>> {
        (0..9).map(|level| shared.iter().filter_map(|l| l.level(level)).find_map(|l| of(&l.run).clone())).collect()
    };
    relink_text_links(t, &inherited(|r| &r.link), prompt, map, lost, |r| &mut r.link);
    relink_text_links(t, &inherited(|r| &r.hover), prompt, map, lost, |r| &mut r.hover);
}

/// Relink one kind of link (`of`) in a text body. A run or end mark has its own link, else its
/// paragraph's default, else its list level's, else the one `inherited` at that level, so `lost`
/// counts a removed link once per range of adjacent runs and end marks that had it, wherever it was
/// stored. A link that is only inherited needs text to show it: an empty placeholder counts none.
/// If removing one would bring
/// out a default link underneath, the body's links move onto the runs and its defaults are
/// cleared, so the range is left without a link and the others keep theirs.
fn relink_text_links(
    t: &mut TextBody,
    inherited: &[Option<Hyperlink>],
    prompt: bool,
    map: &HashMap<SlideId, SlideId>,
    lost: &mut usize,
    of: fn(&mut RunProps) -> &mut Option<Hyperlink>,
) {
    let level_links = |list: &mut ListStyle| -> Vec<Option<Hyperlink>> {
        list.levels.iter_mut().map(|lv| lv.as_mut().and_then(|lv| of(&mut lv.run).clone())).collect()
    };
    let was_levels = level_links(&mut t.list_style);
    for lv in t.list_style.levels.iter_mut().flatten() {
        relink(of(&mut lv.run), map);
    }
    let levels = level_links(&mut t.list_style);
    // What each run and end mark links to afterwards, in order.
    let mut kept = vec![];
    let mut prev = None;
    let mut uncovered = false;
    for p in &mut t.paragraphs {
        let level = usize::from(p.level);
        let was_own_default = of(&mut p.def_props).clone();
        let was_default = was_own_default.clone().or_else(|| was_levels.get(level).cloned().flatten());
        relink(of(&mut p.def_props), map);
        let default = of(&mut p.def_props).clone().or_else(|| levels.get(level).cloned().flatten());
        let shared = inherited.get(level).cloned().flatten();
        let runs = p.runs.iter_mut().map(|r| (!r.text.is_empty(), &mut r.props));
        for (has_text, props) in runs.chain(std::iter::once((false, &mut p.end_props))) {
            let own = of(props);
            let from_list = own.is_none() && was_own_default.is_none();
            let mut link = own.clone().or_else(|| was_default.clone());
            relink(own, map);
            if link.is_none() && shared.is_some() && !has_text {
                kept.push(None);
                continue;
            }
            link = link.or_else(|| shared.clone());
            let mut removed = relink(&mut link, map);
            uncovered |= removed.is_some() && link.is_none() && default.is_some();
            if prompt && from_list {
                removed = None;
            }
            if removed.is_some() && removed != prev {
                *lost += 1;
            }
            prev = removed;
            kept.push(link);
        }
    }
    if !uncovered {
        return;
    }
    let mut kept = kept.into_iter();
    for p in &mut t.paragraphs {
        for props in p.runs.iter_mut().map(|r| &mut r.props).chain(std::iter::once(&mut p.end_props)) {
            // A `defRPr` colour or underline beats the hyperlink look only while the run has no
            // link of its own, so it moves to the run along with the link.
            if props.link.is_none() {
                if props.fill.is_none() {
                    props.fill.clone_from(&p.def_props.fill);
                }
                if props.underline.is_none() {
                    props.underline.clone_from(&p.def_props.underline);
                }
            }
            *of(props) = kept.next().flatten();
        }
        *of(&mut p.def_props) = None;
    }
    for lv in t.list_style.levels.iter_mut().flatten() {
        *of(&mut lv.run) = None;
    }
}

/// Relink the links of a shared list style. They are not counted here but where text shows them.
fn relink_styles(list: &mut ListStyle, map: &HashMap<SlideId, SlideId>) {
    for lv in list.levels.iter_mut().flatten() {
        relink(&mut lv.run.link, map);
        relink(&mut lv.run.hover, map);
    }
}

/// Relink an imported master (`doc.masters[index]`): its shapes, text styles and layouts. Call after
/// relinking its slides, whose text inherits from it.
fn relink_master(doc: &mut Presentation, index: usize, map: &HashMap<SlideId, SlideId>, lost: &mut usize) {
    let Some(original) = doc.masters.get(index).cloned() else { return };
    let mut m = original.as_ref().clone();
    relink_shapes(Some(&resolve::Ctx::for_master(doc, &original)), &mut m.shapes, map, lost, 0);
    for list in [&mut m.title_style, &mut m.body_style, &mut m.other_style] {
        relink_styles(list, map);
    }
    for (l, from) in m.layouts.iter_mut().zip(&original.layouts) {
        relink_shapes(Some(&resolve::Ctx::for_layout(doc, &original, from)), &mut l.shapes, map, lost, 0);
    }
    if let Some(to) = doc.masters.get_mut(index) {
        *to = Arc::new(m);
    }
}

/// Relink the layouts `ids`, brought from another deck on their own: their links still have that
/// deck's slide ids. The master they joined is the destination's, whose links stay as they are.
pub(crate) fn relink_layouts(doc: &mut Presentation, ids: &[LayoutId], map: &HashMap<SlideId, SlideId>, lost: &mut usize) {
    for m in &mut doc.masters {
        if !m.layouts.iter().any(|l| ids.contains(&l.id)) {
            continue;
        }
        for l in Arc::make_mut(m).layouts.iter_mut().filter(|l| ids.contains(&l.id)) {
            relink_shapes(None, &mut l.shapes, map, lost, 0);
        }
    }
}

/// Point the slide links under `shapes` (click and hover actions, text links) at the copies. `ctx`
/// is where they take inherited links from, `None` when that did not come along.
fn relink_shapes(ctx: Option<&resolve::Ctx>, shapes: &mut [Shape], map: &HashMap<SlideId, SlideId>, lost: &mut usize, depth: usize) {
    if depth > 64 {
        return;
    }
    for sh in shapes {
        relink_counted(&mut sh.click, map, lost);
        relink_counted(&mut sh.hover, map, lost);
        // The prompt of a layout or master placeholder is not shown on a slide, so a link it has
        // only from a list style, its own included, is counted on the slides' text alone.
        let prompt = sh.ph.is_some() && ctx.is_some_and(|c| !matches!(c.owner, resolve::Owner::Slide)) && !matches!(sh.kind, ShapeKind::Table(_));
        let shared = ctx.filter(|_| !prompt).map(|c| shared_styles(c, sh)).unwrap_or_default();
        if let Some(t) = &mut sh.text {
            relink_text(t, &shared, prompt, map, lost);
        }
        if let ShapeKind::Table(t) = &mut sh.kind {
            for c in t.rows.iter_mut().flat_map(|r| r.cells.iter_mut()) {
                relink_text(&mut c.text, &shared, false, map, lost);
            }
        }
        if let Some(ch) = sh.children_mut() {
            relink_shapes(ctx, ch, map, lost, depth + 1);
        }
    }
}

/// The master's and layout's list styles that the text of `sh` inherits from, nearest first. As
/// `resolve::level_style`: a table takes nothing from a placeholder it sits in, and a shape that is
/// neither takes the presentation's default text style, which does not come along.
fn shared_styles<'a>(ctx: &resolve::Ctx<'a>, sh: &Shape) -> Vec<&'a ListStyle> {
    let table = matches!(sh.kind, ShapeKind::Table(_));
    let (lp, mp) = if table { (None, None) } else { resolve::parents(ctx, sh) };
    let style = (table || sh.ph.is_some()).then(|| resolve::master_list_style(ctx, sh));
    [lp, mp].into_iter().flatten().filter_map(|s| s.text.as_ref()).map(|t| &t.list_style).chain(style).collect()
}

/// Is `h` a link to a slide left behind, which relinking removes?
fn leads_left_behind(h: &Hyperlink, map: &HashMap<SlideId, SlideId>) -> bool {
    matches!(h.action, Action::Slide { slide } if !map.contains_key(&slide))
}

/// Does relinking take a click or hover link away from `r`?
fn loses_link(r: &RunProps, map: &HashMap<SlideId, SlideId>) -> bool {
    [&r.link, &r.hover].into_iter().flatten().any(|h| leads_left_behind(h, map))
}

/// Does `r` have a click or hover link that stays after relinking?
fn keeps_link(r: &RunProps, map: &HashMap<SlideId, SlideId>) -> bool {
    [&r.link, &r.hover].into_iter().flatten().any(|h| !leads_left_behind(h, map))
}

/// Does relinking take a link away from any list level, paragraph, run or end mark under `shapes`?
fn shapes_lose_text_links(shapes: &[Shape], map: &HashMap<SlideId, SlideId>) -> bool {
    let body_loses = |t: &TextBody| {
        t.list_style.levels.iter().flatten().any(|l| loses_link(&l.run, map))
            || t.paragraphs.iter().any(|p| p.runs.iter().map(|r| &r.props).chain([&p.def_props, &p.end_props]).any(|r| loses_link(r, map)))
    };
    let mut loses = false;
    deckcraft_model::walk(shapes, &mut |sh, _| {
        loses |= sh.text.as_ref().is_some_and(body_loses);
        if let ShapeKind::Table(t) = &sh.kind {
            loses |= t.rows.iter().flat_map(|r| r.cells.iter()).any(|c| body_loses(&c.text));
        }
    });
    loses
}

/// Write the links that the text under `shapes` inherits from its placeholders and the master's
/// text style, and that stay after relinking, into each body's own list style. Ids are left as
/// they are, for relinking to follow.
fn keep_inherited_links(ctx: &resolve::Ctx, shapes: &mut [Shape], map: &HashMap<SlideId, SlideId>, depth: usize) {
    keep_links(&|sh| shared_styles(ctx, sh), shapes, map, depth);
}

/// [`keep_inherited_links`] for the list styles `from` gives for a shape, nearest first.
fn keep_links<'a>(from: &dyn Fn(&Shape) -> Vec<&'a ListStyle>, shapes: &mut [Shape], map: &HashMap<SlideId, SlideId>, depth: usize) {
    if depth > 64 {
        return;
    }
    for sh in shapes {
        let inherited = from(sh);
        let cells = match &mut sh.kind {
            ShapeKind::Table(t) => Some(t.rows.iter_mut().flat_map(|r| r.cells.iter_mut()).map(|c| &mut c.text)),
            _ => None,
        };
        for t in sh.text.iter_mut().chain(cells.into_iter().flatten()) {
            for level in 0..9 {
                let runs = || inherited.iter().filter_map(|l| l.level(level)).map(|l| &l.run);
                let link = runs().find_map(|r| r.link.as_ref()).filter(|h| !leads_left_behind(h, map));
                let hover = runs().find_map(|r| r.hover.as_ref()).filter(|h| !leads_left_behind(h, map));
                if link.is_none() && hover.is_none() {
                    continue;
                }
                let mut own = t.list_style.level(level).cloned().unwrap_or_default();
                own.run.link = own.run.link.or_else(|| link.cloned());
                own.run.hover = own.run.hover.or_else(|| hover.cloned());
                t.list_style.set(level, own);
            }
        }
        if let Some(ch) = sh.children_mut() {
            keep_links(from, ch, map, depth + 1);
        }
    }
}

/// Write the links that `t`'s own text has from its list style, and that stay after relinking, on
/// its runs and end marks: the list style of a placeholder is shared, and gives them up.
fn keep_own_links(t: &mut TextBody, map: &HashMap<SlideId, SlideId>) {
    for p in &mut t.paragraphs {
        let Some(level) = t.list_style.level(p.level).map(|l| &l.run) else { continue };
        let stays = |h: &Option<Hyperlink>, default: &Option<Hyperlink>| h.clone().filter(|h| default.is_none() && !leads_left_behind(h, map));
        let (link, hover) = (stays(&level.link, &p.def_props.link), stays(&level.hover, &p.def_props.hover));
        for props in p.runs.iter_mut().map(|r| &mut r.props).chain(std::iter::once(&mut p.end_props)) {
            if props.link.is_none() && link.is_some() {
                props.link.clone_from(&link);
                // As in `relink_text_links`: a `defRPr` look beats the hyperlink's only from there.
                if props.fill.is_none() {
                    props.fill.clone_from(&p.def_props.fill);
                }
                if props.underline.is_none() {
                    props.underline.clone_from(&p.def_props.underline);
                }
            }
            if props.hover.is_none() {
                props.hover.clone_from(&hover);
            }
        }
    }
}

/// Take the links that stay after relinking off a shared list style. The others are left for
/// relinking to remove and count.
fn drop_kept_links(list: &mut ListStyle, map: &HashMap<SlideId, SlideId>) {
    for level in list.levels.iter_mut().flatten() {
        for link in [&mut level.run.link, &mut level.run.hover] {
            if link.as_ref().is_some_and(|h| !leads_left_behind(h, map)) {
                *link = None;
            }
        }
    }
}

/// A run can't be marked as having no link, so removing one would show a link from an imported
/// layout or master placeholder, or from the master's text style, underneath. When the master
/// (`doc.masters[index]`) has such a link and it or its slides lose a text link, the text that
/// inherits from it takes the links into its own list style (the text of a layout or master
/// placeholder, whose list style is shared too, onto its runs) and the shared styles give them up.
/// Relinking each body then leaves only the removed ranges without a link. Call before relinking.
fn localize_master_links(doc: &mut Presentation, index: usize, slides: &mut [Slide], map: &HashMap<SlideId, SlideId>) {
    let Some(original) = doc.masters.get(index).cloned() else { return };
    let uses_master = |sl: &Slide| original.layouts.iter().any(|l| l.id == sl.layout);
    let shared = || {
        let placeholders = original.shapes.iter().chain(original.layouts.iter().flat_map(|l| l.shapes.iter()));
        let placeholders = placeholders.filter(|s| s.ph.is_some()).filter_map(|s| s.text.as_ref()).map(|t| &t.list_style);
        [&original.title_style, &original.body_style, &original.other_style].into_iter().chain(placeholders)
    };
    let shows = shared().flat_map(|l| l.levels.iter().flatten()).any(|l| keeps_link(&l.run, map));
    let loses = || {
        shared().flat_map(|l| l.levels.iter().flatten()).any(|l| loses_link(&l.run, map))
            || shapes_lose_text_links(&original.shapes, map)
            || original.layouts.iter().any(|l| shapes_lose_text_links(&l.shapes, map))
            || slides.iter().filter(|sl| uses_master(sl)).any(|sl| shapes_lose_text_links(&sl.shapes, map))
    };
    if !shows || !loses() {
        return;
    }
    let mut master = original.as_ref().clone();
    keep_inherited_links(&resolve::Ctx::for_master(doc, &original), &mut master.shapes, map, 0);
    for (layout, from) in master.layouts.iter_mut().zip(&original.layouts) {
        keep_inherited_links(&resolve::Ctx::for_layout(doc, &original, from), &mut layout.shapes, map, 0);
    }
    for sl in slides.iter_mut().filter(|sl| uses_master(sl)) {
        if let Some(ctx) = resolve::Ctx::for_slide(doc, sl) {
            keep_inherited_links(&ctx, &mut sl.shapes, map, 0);
        }
    }
    for list in [&mut master.title_style, &mut master.body_style, &mut master.other_style] {
        drop_kept_links(list, map);
    }
    for sh in master.shapes.iter_mut().chain(master.layouts.iter_mut().flat_map(|l| l.shapes.iter_mut())) {
        if sh.ph.is_some()
            && let Some(t) = &mut sh.text
        {
            keep_own_links(t, map);
            drop_kept_links(&mut t.list_style, map);
        }
    }
    if let Some(m) = doc.masters.get_mut(index) {
        *m = Arc::new(master);
    }
}

/// [`localize_master_links`] for the layouts `ids`, brought on their own: only their placeholders'
/// list styles are the source's, the master they joined keeps its links. Call before relinking.
fn localize_layout_links(doc: &mut Presentation, ids: &[LayoutId], slides: &mut [Slide], map: &HashMap<SlideId, SlideId>) {
    for &id in ids {
        let Some((master, layout)) = doc.layout(id) else { continue };
        let lists = || layout.shapes.iter().filter(|s| s.ph.is_some()).filter_map(|s| s.text.as_ref()).map(|t| &t.list_style);
        let shows = lists().flat_map(|l| l.levels.iter().flatten()).any(|l| keeps_link(&l.run, map));
        let loses = || {
            shapes_lose_text_links(&layout.shapes, map)
                || slides.iter().filter(|sl| sl.layout == id).any(|sl| shapes_lose_text_links(&sl.shapes, map))
        };
        if !shows || !loses() {
            continue;
        }
        let master_id = master.id;
        for sl in slides.iter_mut().filter(|sl| sl.layout == id) {
            // A slide's context, not the layout's: only there does a placeholder find the layout's.
            let Some(ctx) = resolve::Ctx::for_slide(doc, sl) else { continue };
            let from = |sh: &Shape| resolve::parents(&ctx, sh).0.and_then(|s| s.text.as_ref()).map(|t| &t.list_style).into_iter().collect();
            keep_links(&from, &mut sl.shapes, map, 0);
        }
        let mut shapes = layout.shapes.clone();
        for sh in shapes.iter_mut().filter(|sh| sh.ph.is_some()) {
            if let Some(t) = &mut sh.text {
                keep_own_links(t, map);
                drop_kept_links(&mut t.list_style, map);
            }
        }
        if let Some(m) = doc.masters.iter_mut().find(|m| m.id == master_id)
            && let Some(l) = Arc::make_mut(m).layouts.iter_mut().find(|l| l.id == id)
        {
            l.shapes = shapes;
        }
    }
}

/// Fresh shape ids for `shapes`, and the old → new map.
fn renumber(cmd: &str, doc: &mut Presentation, shapes: &mut [deckcraft_model::Shape]) -> Result<HashMap<ShapeId, ShapeId>> {
    let old = shape_ids(shapes);
    super::edit::reid(cmd, doc, shapes)?;
    let map: HashMap<ShapeId, ShapeId> = old.into_iter().zip(shape_ids(shapes)).collect();
    remap_connectors(shapes, &map, 0);
    Ok(map)
}

/// What PowerPoint compares when a slide comes into another presentation: the type, idx and
/// orientation of each placeholder of its layout, not where its placeholders sit. (The built-in
/// vertical text layouts have the type and idx of "Section Header" and are kept apart by the
/// orientation: all eleven built-in layouts went to the layout of their own name.)
fn placeholder_signature(l: &Layout) -> Vec<String> {
    let mut v: Vec<String> = l.shapes.iter().filter_map(|s| s.ph.as_ref()).map(|p| format!("{:?}/{}/{}", p.kind, p.idx, p.vertical)).collect();
    v.sort();
    v
}

/// The layout of `m` with the same placeholders as `like`, if it has one: the one of the same name
/// when there are several, else the first (observed in PowerPoint with two such layouts in either
/// order).
pub(crate) fn find_layout(m: &Master, like: &Layout) -> Option<LayoutId> {
    let want = placeholder_signature(like);
    let same = || m.layouts.iter().filter(|l| placeholder_signature(l) == want);
    same().find(|l| l.name.eq_ignore_ascii_case(&like.name)).or_else(|| same().next()).map(|l| l.id)
}

/// `name` if `m` has no layout of that name, else `1_name`, `2_name`…
fn free_layout_name(m: &Master, name: &str) -> String {
    let taken = |n: &str| m.layouts.iter().any(|l| l.name.eq_ignore_ascii_case(n));
    if !taken(name) {
        return name.to_string();
    }
    (1u32..).map(|k| format!("{k}_{name}")).find(|n| !taken(n)).unwrap_or_else(|| name.to_string())
}

/// The index of the master the slide before `at` is on (the first when there is none).
pub(crate) fn master_before(doc: &Presentation, at: usize) -> usize {
    at.checked_sub(1).and_then(|i| doc.slides.get(i)).and_then(|s| doc.masters.iter().position(|m| m.layout(s.layout).is_some())).unwrap_or(0)
}

/// A copy of `l` joins master `mi` of `doc` under a free name, with fresh ids, its shapes scaled by
/// `scale` and its media ids through `remap_media`. The caller has brought the media in.
pub(crate) fn import_layout(
    cmd: &str,
    doc: &mut Presentation,
    mi: usize,
    l: &Layout,
    scale: (f64, f64),
    mut remap_media: impl FnMut(&mut MediaId),
) -> Result<LayoutId> {
    let mut copy = l.clone();
    copy.id = LayoutId(doc.alloc_id().ok_or_else(|| bad(cmd, NO_ID_SPACE))?);
    media_refs::visit_mut::layout(&mut copy, &mut remap_media);
    renumber(cmd, doc, &mut copy.shapes)?;
    scale_shapes(&mut copy.shapes, scale.0, scale.1, 0);
    let master = doc.masters.get_mut(mi).ok_or_else(|| bad(cmd, "there is no master to bring the layout into"))?;
    let master = Arc::make_mut(master);
    copy.name = free_layout_name(master, &l.name);
    let id = copy.id;
    master.layouts.push(copy);
    Ok(id)
}

/// The destination layout a reused slide moves to: same name, else same kind, else the first.
fn matching_layout(doc: &Presentation, name: &str, kind: deckcraft_model::LayoutType) -> LayoutId {
    let all = || doc.masters.iter().flat_map(|m| m.layouts.iter());
    all()
        .find(|l| !name.is_empty() && l.name.eq_ignore_ascii_case(name))
        .or_else(|| all().find(|l| l.kind == kind))
        .or_else(|| all().next())
        .map(|l| l.id)
        .unwrap_or_default()
}

fn collect_table_styles(shapes: &[deckcraft_model::Shape], styles: &mut Vec<String>, seen: &mut HashSet<String>, depth: usize) {
    if depth > 64 {
        return;
    }
    for shape in shapes {
        if let ShapeKind::Table(table) = &shape.kind
            && seen.insert(table.style.to_ascii_lowercase())
        {
            styles.push(table.style.clone());
        }
        collect_table_styles(shape.children(), styles, seen, depth + 1);
    }
}

fn remap_table_styles(shapes: &mut [deckcraft_model::Shape], styles: &HashMap<String, String>, depth: usize) {
    if depth > 64 {
        return;
    }
    for shape in shapes {
        if let ShapeKind::Table(table) = &mut shape.kind
            && let Some(style) = styles.get(&table.style.to_ascii_lowercase())
        {
            table.style = style.clone();
        }
        if let Some(children) = shape.children_mut() {
            remap_table_styles(children, styles, depth + 1);
        }
    }
}

fn same_table_style(a: &TableStyleDef, b: &TableStyleDef) -> bool {
    a.name == b.name && a.parts == b.parts && a.background == b.background && a.raw == b.raw
}

/// Copy only definitions used on selected slides. Conflicting GUIDs receive a fresh GUID so
/// existing destination tables continue to resolve to their original definitions.
fn import_table_styles(
    cmd: &str,
    doc: &mut Presentation,
    src: &Presentation,
    used: &[String],
    media: &mut HashMap<MediaId, MediaId>,
) -> Result<HashMap<String, String>> {
    let mut map = HashMap::new();
    let mut source_defs = HashMap::new();
    let mut source_ids = HashSet::new();
    for (index, style) in src.table_styles.iter().enumerate() {
        let key = style.id.to_ascii_lowercase();
        source_defs.entry(key.clone()).or_insert(index);
        source_ids.insert(key);
    }
    let mut destination_defs = HashMap::new();
    for (index, style) in doc.table_styles.iter().enumerate() {
        destination_defs.entry(style.id.to_ascii_lowercase()).or_insert(index);
    }
    for id in used {
        let key = id.to_ascii_lowercase();
        if map.contains_key(&key) {
            continue;
        }
        let Some(source_index) = source_defs.get(&key).copied() else { continue };
        let Some(source) = src.table_styles.get(source_index) else { continue };
        // The pictures the definition uses come along, before it is compared with one already here.
        let mut imported = source.clone();
        let mut pictures = Vec::new();
        media_refs::visit::table_style(source, &mut |id: &MediaId| pictures.push(*id));
        copy_media(cmd, doc, src, &pictures, media)?;
        media_refs::visit_mut::table_style(&mut imported, &mut remap(media));
        let destination = destination_defs.get(&key).and_then(|index| doc.table_styles.get(*index));
        if let Some(existing) = destination {
            if same_table_style(existing, &imported) {
                map.insert(key, existing.id.clone());
                continue;
            }
            let candidate = loop {
                let n = doc.alloc_id().ok_or_else(|| bad(cmd, NO_ID_SPACE))?;
                let candidate = format!("{{00000000-0000-4000-8000-{n:012X}}}");
                let key = candidate.to_ascii_lowercase();
                if !destination_defs.contains_key(&key) && !source_ids.contains(&key) {
                    break candidate;
                }
            };
            // The definition's own XML names it too, and PPTX export writes that XML as is.
            imported.raw = imported.raw.replacen(&format!("styleId=\"{}\"", source.id), &format!("styleId=\"{candidate}\""), 1);
            imported.id.clone_from(&candidate);
            map.insert(key, candidate);
        } else {
            map.insert(key, imported.id.clone());
        }
        destination_defs.insert(imported.id.to_ascii_lowercase(), doc.table_styles.len());
        doc.table_styles.push(imported);
    }
    Ok(map)
}

fn reuse(s: &mut Session, p: &Value) -> Result<Value> {
    let (name, bytes) = super::insert::media_bytes(p, "slide.reuse")?;
    let src = super::file::open_presentation(&name, &bytes)?;
    let n = src.slides.len();
    let picked: Vec<usize> = match p.get("slides") {
        Some(Value::Array(a)) => {
            let mut v = vec![];
            for x in a {
                let i = x.as_u64().map(|i| i as usize).filter(|i| *i < n);
                let i = i.ok_or_else(|| bad("slide.reuse", format!("{name} has {n} slides; {x} isn't one of them (indices count from 0)")))?;
                if !v.contains(&i) {
                    v.push(i);
                }
            }
            v
        }
        Some(Value::String(t)) if !t.trim().is_empty() => super::file::parse_slide_range(t, n)?,
        _ => (0..n).collect(),
    };
    if picked.is_empty() {
        return Err(bad("slide.reuse", format!("{name} has no slides to reuse")));
    }
    let keep = bool_or(p, "keepFormatting", false);
    let at = usize_param(p, "at");
    let source_size = src.slide_size;
    s.edit(|doc, sel| {
        let at = at.unwrap_or(sel.slide + 1).min(doc.slides.len());
        let mut used_table_styles = Vec::new();
        let mut seen_table_styles = HashSet::new();
        for &i in &picked {
            if let Some(slide) = src.slides.get(i) {
                collect_table_styles(&slide.shapes, &mut used_table_styles, &mut seen_table_styles, 0);
            }
        }
        // Media: what the slides, their layouts and their table styles use is copied under fresh ids.
        let mut media_map: HashMap<MediaId, MediaId> = HashMap::new();
        let mut table_style_map = import_table_styles("slide.reuse", doc, &src, &used_table_styles, &mut media_map)?;
        let scale = |source: f64, destination: f64| {
            let ratio = destination / source;
            if source > 0.0 && destination > 0.0 && ratio.is_finite() && ratio > 0.0 { ratio } else { 1.0 }
        };
        let sx = scale(source_size.width, doc.slide_size.width);
        let sy = scale(source_size.height, doc.slide_size.height);
        // Keep Source Formatting: bring each source master used, once, with fresh ids.
        let first_imported_master = doc.masters.len();
        let mut layout_map: HashMap<LayoutId, LayoutId> = HashMap::new();
        if keep {
            let mut masters_done: Vec<MasterId> = vec![];
            for &i in &picked {
                let Some((m, _)) = src.slides.get(i).and_then(|sl| src.master_for(sl)) else { continue };
                if masters_done.contains(&m.id) {
                    continue;
                }
                masters_done.push(m.id);
                let mut m = import_master("slide.reuse", doc, &src, m, &mut media_map, &mut layout_map)?;
                scale_master(&mut m, sx, sy);
                doc.masters.push(Arc::new(m));
            }
        }
        // Source layout → the destination layout its slides take (found or brought along).
        let mut brought: HashMap<LayoutId, LayoutId> = HashMap::new();
        // The ones of those that were added.
        let mut added: Vec<LayoutId> = vec![];
        let mut copies: Vec<Slide> = vec![];
        // Source slide → its copy, so links between reused slides follow (forward ones too).
        let mut slide_map: HashMap<SlideId, SlideId> = HashMap::new();
        for &i in &picked {
            let Some(from) = src.slides.get(i) else { continue };
            copy_media("slide.reuse", doc, &src, &media_refs::slide_media(from), &mut media_map)?;
            let mut sl: Slide = from.as_ref().clone();
            remap_table_styles(&mut sl.shapes, &table_style_map, 0);
            scale_shapes(&mut sl.shapes, sx, sy, 0);
            media_refs::visit_mut::slide(&mut sl, &mut remap(&media_map));
            sl.id = SlideId(doc.alloc_id().ok_or_else(|| bad("slide.reuse", NO_ID_SPACE))?);
            let map = renumber("slide.reuse", doc, &mut sl.shapes)?;
            for a in &mut sl.animations {
                a.shape = map.get(&a.shape).copied().unwrap_or(a.shape);
                a.trigger = a.trigger.map(|t| map.get(&t).copied().unwrap_or(t));
            }
            super::edit::remap_comments(&mut sl.comments, &map);
            sl.layout = match layout_map.get(&sl.layout) {
                Some(l) => *l,
                None => match (brought.get(&from.layout), src.layout(from.layout)) {
                    (Some(l), _) => *l,
                    (None, Some((_, src_layout))) => {
                        let mi = master_before(doc, at);
                        let id = match doc.masters.get(mi).and_then(|m| find_layout(m, src_layout)) {
                            Some(id) => id,
                            None => {
                                let mut used = vec![];
                                media_refs::visit::layout(src_layout, &mut |id: &MediaId| used.push(*id));
                                copy_media("slide.reuse", doc, &src, &used, &mut media_map)?;
                                let mut layout = src_layout.clone();
                                // The styles of the layout's own tables; those the slides brought keep their ids.
                                let mut used_styles = Vec::new();
                                collect_table_styles(&layout.shapes, &mut used_styles, &mut HashSet::new(), 0);
                                used_styles.retain(|id| !table_style_map.contains_key(&id.to_ascii_lowercase()));
                                table_style_map.extend(import_table_styles("slide.reuse", doc, &src, &used_styles, &mut media_map)?);
                                remap_table_styles(&mut layout.shapes, &table_style_map, 0);
                                let id = import_layout("slide.reuse", doc, mi, &layout, (sx, sy), remap(&media_map))?;
                                added.push(id);
                                id
                            }
                        };
                        brought.insert(from.layout, id);
                        id
                    }
                    (None, None) => matching_layout(doc, "", Default::default()),
                },
            };
            slide_map.insert(from.id, sl.id);
            copies.push(sl);
        }
        let mut new_ids = vec![];
        let mut lost_links = 0;
        for index in first_imported_master..doc.masters.len() {
            localize_master_links(doc, index, &mut copies, &slide_map);
        }
        localize_layout_links(doc, &added, &mut copies, &slide_map);
        for sl in &mut copies {
            // Only an imported master's links have the source's slide ids.
            let imported = doc.masters.iter().skip(first_imported_master).any(|m| m.layouts.iter().any(|l| l.id == sl.layout));
            let ctx = if imported { resolve::Ctx::for_slide(doc, sl) } else { None };
            relink_shapes(ctx.as_ref(), &mut sl.shapes, &slide_map, &mut lost_links, 0);
            relink_text(&mut sl.notes, &[], false, &slide_map, &mut lost_links);
        }
        for index in first_imported_master..doc.masters.len() {
            relink_master(doc, index, &slide_map, &mut lost_links);
        }
        relink_layouts(doc, &added, &slide_map, &mut lost_links);
        for (k, sl) in copies.into_iter().enumerate() {
            new_ids.push(sl.id);
            doc.slides.insert((at + k).min(doc.slides.len()), Arc::new(sl));
        }
        // After a slide in no section the copies stay in none, so the sections keep the slide order.
        if at.checked_sub(1).and_then(|i| doc.slides.get(i)).is_none_or(|prev| doc.section_of(prev.id).is_some()) {
            super::slide::reassign_sections(doc, &new_ids, at);
        }
        sel.slide = (at + new_ids.len()).saturating_sub(1).min(doc.slides.len().saturating_sub(1));
        sel.slides = new_ids.clone();
        sel.shapes.clear();
        sel.text = None;
        Ok(json!({"slides": new_ids.len(), "ids": new_ids, "from": name, "keepFormatting": keep, "lostLinks": lost_links}))
    })
}

/// A copy of `src`'s master `m` ready to join `doc`: its media copied in, fresh master, layout and
/// shape ids. `layouts` gains each source layout id → its copy's.
pub(crate) fn import_master(
    cmd: &str,
    doc: &mut Presentation,
    src: &Presentation,
    m: &Master,
    media_map: &mut HashMap<MediaId, MediaId>,
    layouts: &mut HashMap<LayoutId, LayoutId>,
) -> Result<Master> {
    let mut used = vec![];
    media_refs::visit::master(m, &mut |id: &MediaId| used.push(*id));
    copy_media(cmd, doc, src, &used, media_map)?;
    let mut m = m.clone();
    media_refs::visit_mut::master(&mut m, &mut remap(media_map));
    m.id = MasterId(doc.alloc_id().ok_or_else(|| bad(cmd, NO_ID_SPACE))?);
    renumber(cmd, doc, &mut m.shapes)?;
    for l in &mut m.layouts {
        let new = LayoutId(doc.alloc_id().ok_or_else(|| bad(cmd, NO_ID_SPACE))?);
        layouts.insert(l.id, new);
        l.id = new;
        renumber(cmd, doc, &mut l.shapes)?;
    }
    Ok(m)
}

/// The content type of a tags part (`p:custDataLst`/`p:tags`), which belongs to exactly one owner.
const TAGS_CONTENT_TYPE: &str = "application/vnd.openxmlformats-officedocument.presentationml.tags+xml";

/// Copy the source media `used` into `doc` under fresh ids, once each (identical bytes already in
/// `doc` are shared; a linked item keeps its link). A tags part is never shared: identical tag lists
/// on a master and its layouts must stay one part per owner, or PowerPoint repairs the file.
fn copy_media(cmd: &str, doc: &mut Presentation, src: &Presentation, used: &[MediaId], map: &mut HashMap<MediaId, MediaId>) -> Result<()> {
    for &id in used {
        if map.contains_key(&id) {
            continue;
        }
        let Some(m) = src.media(id) else { continue };
        let new = if m.link.is_some() || m.content_type.eq_ignore_ascii_case(TAGS_CONTENT_TYPE) {
            let mut item = m.clone();
            item.id = MediaId(doc.alloc_id().ok_or_else(|| bad(cmd, NO_ID_SPACE))?);
            let new = item.id;
            doc.media.push(item);
            new
        } else {
            doc.add_media(&m.name, &m.content_type, m.data.as_ref().clone()).ok_or_else(|| bad(cmd, NO_ID_SPACE))?
        };
        map.insert(id, new);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use deckcraft_geom::{Size, Xfrm};
    use deckcraft_model::style::{Artistic, Fill, PictureFill};
    use deckcraft_model::table::TableStyleDef;
    use deckcraft_model::text::{Action, Bullet, Hyperlink, TextBody};
    use deckcraft_model::{Background, MediaClip, Shape, ShapeKind, Table, defaults};
    use serde_json::json;

    use super::*;

    const CUSTOM_STYLE: &str = "{11111111-2222-4333-8444-555555555555}";

    fn styled_table_presentation(id: &str, color: &str) -> Presentation {
        let mut p = deckcraft_model::defaults::new_presentation(None);
        let raw = format!(
            r#"<a:tblStyle xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" styleId="{id}" styleName="Owned"><a:wholeTbl><a:tcStyle><a:fill><a:solidFill><a:srgbClr val="{color}"/></a:solidFill></a:fill></a:tcStyle></a:wholeTbl></a:tblStyle>"#
        );
        p.table_styles.push(TableStyleDef { id: id.into(), name: "Owned".into(), raw, ..Default::default() });
        let table = deckcraft_model::Table { style: id.into(), ..deckcraft_model::Table::new(1, 1, 100.0, 24.0) };
        let child = deckcraft_model::Shape { id: ShapeId(p.alloc_id().expect("shape id")), kind: ShapeKind::Table(table), ..Default::default() };
        let group = deckcraft_model::Shape {
            id: ShapeId(p.alloc_id().expect("group id")),
            kind: ShapeKind::Group { children: vec![child], child: Default::default() },
            ..Default::default()
        };
        let slide = p.slides.first_mut().expect("default slide");
        Arc::make_mut(slide).shapes.push(group);
        p
    }

    fn first_table_style(shapes: &[deckcraft_model::Shape]) -> Option<String> {
        for shape in shapes {
            if let ShapeKind::Table(table) = &shape.kind {
                return Some(table.style.clone());
            }
            if let Some(style) = first_table_style(shape.children()) {
                return Some(style);
            }
        }
        None
    }

    #[test]
    fn reused_grouped_table_styles_survive_native_and_pptx_round_trips_and_undo() {
        for (name, bytes) in [
            ("source.deckcraft", deckcraft_format::save(&styled_table_presentation(CUSTOM_STYLE, "FF0000")).expect("native source")),
            ("source.pptx", deckcraft_pptx::export(&styled_table_presentation(CUSTOM_STYLE, "FF0000")).expect("pptx source")),
        ] {
            let data = super::super::base64_encode(&bytes);
            let mut session = Session::with_new();
            session.execute("slide.reuse", &json!({"data": data, "name": name, "slides": [0], "keepFormatting": true})).expect("reuse");
            let doc = &session.doc().expect("doc").doc;
            assert_eq!(doc.table_styles.iter().filter(|style| style.id == CUSTOM_STYLE).count(), 1);
            assert!(doc.table_styles.iter().any(|style| style.id == CUSTOM_STYLE && style.raw.contains("FF0000")));
            assert_eq!(first_table_style(&doc.slides.get(1).expect("reused slide").shapes).as_deref(), Some(CUSTOM_STYLE));

            session.execute("edit.undo", &json!({})).expect("undo reuse");
            let doc = &session.doc().expect("doc").doc;
            assert!(doc.table_styles.iter().all(|style| style.id != CUSTOM_STYLE));
            session.execute("edit.redo", &json!({})).expect("redo reuse");
            let bytes = crate::cmd::file::save_bytes(&session.doc().expect("doc").doc, "deckcraft").expect("save destination");
            let reopened = crate::cmd::file::open_presentation("destination.deckcraft", &bytes).expect("reopen destination");
            assert!(reopened.table_styles.iter().any(|style| style.id == CUSTOM_STYLE));
            assert_eq!(first_table_style(&reopened.slides.get(1).expect("reused slide").shapes).as_deref(), Some(CUSTOM_STYLE));
        }
    }

    #[test]
    fn reused_table_style_definitions_are_deduplicated_or_remapped_on_collision() {
        let source = styled_table_presentation(CUSTOM_STYLE, "FF0000");
        let source_bytes = deckcraft_format::save(&source).expect("save source");

        let mut identical = Session::with_new();
        identical
            .edit(|doc, _| {
                doc.table_styles.push(source.table_styles.first().cloned().unwrap_or_default());
                Ok(())
            })
            .expect("seed identical definition");
        identical
            .execute("slide.reuse", &json!({"data": super::super::base64_encode(&source_bytes), "name": "source.deckcraft", "slides": [0]}))
            .expect("reuse identical definition");
        let doc = &identical.doc().expect("doc").doc;
        assert_eq!(doc.table_styles.iter().filter(|style| style.id == CUSTOM_STYLE).count(), 1);
        assert_eq!(first_table_style(&doc.slides.get(1).expect("reused slide").shapes).as_deref(), Some(CUSTOM_STYLE));

        let mut conflicting = Session::with_new();
        conflicting
            .edit(|doc, _| {
                let mut own = source.table_styles.first().cloned().unwrap_or_default();
                own.raw = own.raw.replace("FF0000", "0000FF");
                doc.table_styles.push(own);
                let table = deckcraft_model::Table { style: CUSTOM_STYLE.into(), ..deckcraft_model::Table::new(1, 1, 100.0, 24.0) };
                let id = ShapeId(doc.alloc_id().expect("destination table id"));
                if let Some(slide) = doc.slides.first_mut() {
                    Arc::make_mut(slide).shapes.push(Shape { id, kind: ShapeKind::Table(table), ..Default::default() });
                }
                Ok(())
            })
            .expect("seed conflicting definition");
        conflicting
            .execute("slide.reuse", &json!({"data": super::super::base64_encode(&source_bytes), "name": "source.deckcraft", "slides": [0]}))
            .expect("reuse conflicting definition");
        let doc = &conflicting.doc().expect("doc").doc;
        assert_eq!(first_table_style(&doc.slides.first().expect("destination slide").shapes).as_deref(), Some(CUSTOM_STYLE));
        let imported_style = first_table_style(&doc.slides.get(1).expect("reused slide").shapes).expect("grouped table style");
        assert_ne!(imported_style, CUSTOM_STYLE);
        assert!(
            doc.table_styles.iter().any(|style| style.id == imported_style
                && style.raw.contains("FF0000")
                && style.raw.contains(&format!("styleId=\"{imported_style}\"")))
        );
        assert!(doc.table_styles.iter().any(|style| style.id == CUSTOM_STYLE && style.raw.contains("0000FF")));
    }

    #[test]
    fn reused_slide_content_fits_destination_size() {
        let mut src = defaults::new_presentation(None);
        src.slide_size = Size::new(960.0, 540.0);
        let slide_id = src.slides.first().map(|s| s.id).unwrap_or_default();
        if let Some(slide) = src.slides.first_mut().map(Arc::make_mut) {
            let mut text = TextBody::from_text("scaled");
            if let Some(run) = text.paragraphs.first_mut().and_then(|p| p.runs.first_mut()) {
                run.props.size = Some(24.0);
            }
            slide.shapes = vec![
                Shape { xfrm: Some(Xfrm::new(800.0, 400.0, 200.0, 100.0)), ..Default::default() },
                Shape {
                    xfrm: Some(Xfrm::new(40.0, 50.0, 400.0, 200.0)),
                    text: Some(text),
                    kind: ShapeKind::Table({
                        let mut table = Table::new(2, 2, 400.0, 40.0);
                        table.rows[0].cells[0].text = TextBody::from_text("cell");
                        if let Some(run) = table.rows[0].cells[0].text.paragraphs.first_mut().and_then(|p| p.runs.first_mut()) {
                            run.props.size = Some(18.0);
                        }
                        table
                    }),
                    ..Default::default()
                },
                Shape {
                    xfrm: Some(Xfrm::new(100.0, 80.0, 300.0, 150.0)),
                    kind: ShapeKind::Group {
                        child: Xfrm::new(0.0, 0.0, 300.0, 150.0),
                        children: vec![Shape { xfrm: Some(Xfrm::new(200.0, 100.0, 80.0, 40.0)), ..Default::default() }],
                    },
                    ..Default::default()
                },
            ];
        }
        if let Some(master) = src.masters.first_mut().map(Arc::make_mut) {
            master.shapes = vec![Shape { xfrm: Some(Xfrm::new(800.0, 400.0, 100.0, 50.0)), ..Default::default() }];
            if let Some(layout) = master.layouts.first_mut() {
                layout.shapes = vec![Shape { xfrm: Some(Xfrm::new(700.0, 300.0, 100.0, 50.0)), ..Default::default() }];
            }
        }
        let bytes = deckcraft_format::save(&src).expect("source save");
        let data = super::super::base64_encode(&bytes);
        let mut session = Session::with_new();
        session
            .edit(|doc, _| {
                doc.slide_size = Size::new(480.0, 270.0);
                Ok(())
            })
            .expect("destination size");
        session.execute("slide.reuse", &json!({"data": data, "name": "source.deckcraft", "slides": [0], "keepFormatting": true})).expect("reuse");

        let doc = &session.doc().expect("doc").doc;
        let reused = doc.slides.get(1).expect("reused slide");
        let first = reused.shapes.first().and_then(|s| s.xfrm).expect("shape transform");
        assert_eq!(first, Xfrm::new(400.0, 200.0, 100.0, 50.0));
        let table_shape = reused.shapes.get(1).expect("table");
        let table_box = table_shape.xfrm.expect("table transform");
        assert_eq!(table_box, Xfrm::new(20.0, 25.0, 200.0, 100.0));
        assert!(matches!(&table_shape.kind, ShapeKind::Table(_)));
        let ShapeKind::Table(table) = &table_shape.kind else { return };
        assert_eq!(table.cols, vec![100.0, 100.0]);
        assert_eq!(table.rows.first().map(|r| r.height), Some(20.0));
        let font_size = table_shape.text.as_ref().and_then(|t| t.paragraphs.first()).and_then(|p| p.runs.first()).and_then(|r| r.props.size);
        assert_eq!(font_size, Some(12.0));
        let cell_size = table.rows[0].cells[0].text.paragraphs.first().and_then(|p| p.runs.first()).and_then(|r| r.props.size);
        assert_eq!(cell_size, Some(9.0));
        let group = reused.shapes.get(2).expect("group");
        assert!(matches!(&group.kind, ShapeKind::Group { .. }));
        let ShapeKind::Group { children, child } = &group.kind else { return };
        assert_eq!(group.xfrm, Some(Xfrm::new(50.0, 40.0, 150.0, 75.0)));
        assert_eq!(*child, Xfrm::new(0.0, 0.0, 150.0, 75.0));
        assert_eq!(children.first().and_then(|s| s.xfrm), Some(Xfrm::new(100.0, 50.0, 40.0, 20.0)));

        let imported_master = doc.masters.last().expect("imported master");
        assert_eq!(imported_master.shapes.first().and_then(|s| s.xfrm), Some(Xfrm::new(400.0, 200.0, 50.0, 25.0)));
        assert_eq!(imported_master.layouts.first().and_then(|l| l.shapes.first()).and_then(|s| s.xfrm), Some(Xfrm::new(350.0, 150.0, 50.0, 25.0)));
        assert_ne!(reused.id, slide_id);

        let saved = deckcraft_format::save(&doc.clone()).expect("destination save");
        let reopened = crate::cmd::file::open_presentation("destination.deckcraft", &saved).expect("destination reopen");
        let reopened_shape = reopened.slides.get(1).and_then(|s| s.shapes.first()).and_then(|s| s.xfrm);
        assert_eq!(reopened_shape, Some(Xfrm::new(400.0, 200.0, 100.0, 50.0)));
    }

    /// Every kind of media a slide can hold comes along, each pointing at its own bytes: the
    /// artistic-effect original, a background picture, poster, sounds and picture bullets too.
    #[test]
    fn reused_slides_bring_every_media_reference() {
        let mut src = defaults::new_presentation(None);
        let blobs: Vec<Vec<u8>> = (0..8u8).map(|i| vec![0xD0, i, i, i]).collect();
        let ids: Vec<MediaId> = blobs
            .iter()
            .enumerate()
            .map(|(i, b)| src.add_media(&format!("m{i}.bin"), "application/octet-stream", b.clone()).expect("media"))
            .collect();
        let id = |i: usize| ids.get(i).copied().unwrap_or_default();
        let mut text = TextBody::from_text("bullet");
        if let Some(p) = text.paragraphs.first_mut() {
            p.props.bullet = Some(Bullet::Picture { media: id(6) });
        }
        let slide = Arc::make_mut(src.slides.first_mut().expect("slide"));
        slide.shapes = vec![
            Shape {
                id: ShapeId(9001),
                kind: ShapeKind::Picture {
                    fill: PictureFill {
                        media: id(0),
                        artistic: Some(Artistic { effect: "artisticBlur".into(), original: id(1) }),
                        ..Default::default()
                    },
                },
                ..Default::default()
            },
            Shape {
                id: ShapeId(9002),
                kind: ShapeKind::Media(MediaClip { media: id(2), poster: Some(id(3)), ..Default::default() }),
                ..Default::default()
            },
            Shape {
                id: ShapeId(9003),
                click: Some(Hyperlink {
                    action: Action::NextSlide,
                    tooltip: String::new(),
                    highlight_click: false,
                    sound: Some(id(5)),
                    stop_sound: false,
                    zoom_return: None,
                }),
                text: Some(text),
                ..Default::default()
            },
        ];
        slide.background = Some(Background::Fill { fill: Fill::Picture(PictureFill { media: id(4), ..Default::default() }) });
        slide.transition = Some(deckcraft_model::anim::Transition { sound: Some(id(7)), ..Default::default() });
        let bytes = deckcraft_format::save(&src).expect("save");

        let mut s = Session::with_new();
        let own = vec![1u8, 2, 3];
        let own_id = s.edit(|doc, _| Ok(doc.add_media("own.bin", "application/octet-stream", own.clone()).expect("media"))).expect("own media");
        s.execute("slide.reuse", &json!({"data": super::super::base64_encode(&bytes), "name": "src.deckcraft", "slides": [0]})).expect("reuse");
        let doc = &s.doc().expect("doc").doc;
        assert_eq!(doc.media(own_id).map(|m| m.data.as_slice() == own.as_slice()), Some(true), "own media untouched");
        let reused = doc.slides.get(1).expect("reused slide");
        let got: Vec<Vec<u8>> =
            media_refs::slide_media(reused).iter().map(|m| doc.media(*m).map(|m| m.data.as_ref().clone()).unwrap_or_default()).collect();
        let mut got = got;
        got.sort();
        let mut want = blobs.clone();
        want.sort();
        assert_eq!(got, want, "every reference resolves to its own copied bytes");
    }

    /// A tags part belongs to one owner. Identical tag lists on a master and its layouts (a
    /// think-cell or OLE object on each) come over as one item per owner, never one shared item,
    /// so the saved file has a part for each and PowerPoint opens it without a repair.
    #[test]
    fn reused_master_keeps_a_tags_part_per_owner() {
        const TAGS: &str = "application/vnd.openxmlformats-officedocument.presentationml.tags+xml";
        const TAGS_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/tags";
        let tags = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><p:tagLst xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:tag name="THINKCELLSHAPEDONOTDELETE" val="t1"/></p:tagLst>"#.to_vec();
        let mut src = defaults::new_presentation(None);
        let ids: Vec<MediaId> = (0..3)
            .map(|_| {
                let id = MediaId(src.alloc_id().expect("id"));
                src.media.push(deckcraft_model::MediaItem {
                    id,
                    name: "tag1.xml".into(),
                    content_type: TAGS.into(),
                    data: Arc::new(tags.clone()),
                    link: None,
                });
                id
            })
            .collect();
        let object = |id: MediaId| {
            Shape {
            id: ShapeId(9100),
            kind: ShapeKind::Opaque {
                xml: r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="9100" name="think-cell data"/><p:cNvGraphicFramePr/><p:nvPr><p:custDataLst><p:tags r:id="rId2"/></p:custDataLst></p:nvPr></p:nvGraphicFramePr></p:graphicFrame>"#.into(),
                preview: None,
                label: "think-cell".into(),
                parts: vec![("rId2".into(), TAGS_REL.into(), id)],
            },
            ..Default::default()
        }
        };
        let master = src.masters.first_mut().map(Arc::make_mut).expect("master");
        assert!(master.layouts.len() >= 2, "the default master has layouts to share the tags");
        master.shapes = vec![object(ids[0])];
        for (layout, id) in master.layouts.iter_mut().zip(&ids[1..]) {
            layout.shapes = vec![object(*id)];
        }
        let bytes = deckcraft_format::save(&src).expect("save");

        let mut s = Session::with_new();
        let own = s.edit(|doc, _| Ok(doc.add_media("tag1.xml", TAGS, tags.clone()).expect("media"))).expect("own tags");
        s.execute(
            "slide.reuse",
            &json!({"data": super::super::base64_encode(&bytes), "name": "src.deckcraft", "slides": [0], "keepFormatting": true}),
        )
        .expect("reuse");
        let doc = &s.doc().expect("doc").doc;
        let imported = doc.masters.last().expect("imported master");
        let parts = |shapes: &[Shape]| -> Vec<MediaId> {
            shapes
                .iter()
                .filter_map(|sh| match &sh.kind {
                    ShapeKind::Opaque { parts, .. } => Some(parts.iter().map(|(_, _, m)| *m)),
                    _ => None,
                })
                .flatten()
                .collect()
        };
        let mut got = parts(&imported.shapes);
        for layout in imported.layouts.iter().take(2) {
            got.extend(parts(&layout.shapes));
        }
        assert_eq!(got.len(), 3, "the master and two layouts each hold their object");
        for m in &got {
            let item = doc.media(*m).expect("copied tags item");
            assert_eq!((item.content_type.as_str(), item.data.as_slice()), (TAGS, tags.as_slice()), "each copy keeps the tag list");
            assert_ne!(*m, own, "a copied tags part is not shared with the destination's own");
        }
        let mut distinct = got.clone();
        distinct.sort_by_key(|m| m.0);
        distinct.dedup();
        assert_eq!(distinct.len(), got.len(), "each owner has its own tags item: {got:?}");

        let pptx = deckcraft_pptx::export(doc).expect("export");
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(&pptx)).expect("zip");
        let mut written = 0;
        for i in 0..z.len() {
            let mut f = z.by_index(i).expect("entry");
            let mut body = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut body).expect("read");
            written += usize::from(body == tags);
        }
        assert!(written >= 3, "the saved file has a tags part per owner, found {written}");
    }

    fn link_to(slide: SlideId) -> Hyperlink {
        Hyperlink {
            action: Action::Slide { slide },
            tooltip: String::new(),
            highlight_click: false,
            sound: None,
            stop_sound: false,
            zoom_return: None,
        }
    }

    fn linked_text(slide: SlideId) -> TextBody {
        let mut text = TextBody::from_text("go");
        if let Some(r) = text.paragraphs.first_mut().and_then(|p| p.runs.first_mut()) {
            r.props.link = Some(link_to(slide));
        }
        text
    }

    /// Comments and replies on a reused slide follow the copies of their shapes, grouped ones
    /// too; a comment on the slide stays on the slide and an anchor naming no shape is cleared.
    #[test]
    fn reused_slide_comments_stay_attached_to_the_copied_shapes() {
        use deckcraft_model::Comment;
        let mut src = defaults::new_presentation(None);
        if let Some(sl) = src.slides.first_mut().map(Arc::make_mut) {
            sl.shapes = vec![Shape {
                id: ShapeId(9002),
                kind: ShapeKind::Group { children: vec![Shape { id: ShapeId(9003), ..Default::default() }], child: Default::default() },
                ..Default::default()
            }];
            let reply = Comment { shape: Some(ShapeId(9003)), ..Default::default() };
            sl.comments = vec![
                Comment { shape: Some(ShapeId(9003)), replies: vec![reply], ..Default::default() },
                Comment::default(),
                Comment { shape: Some(ShapeId(9999)), ..Default::default() },
            ];
        }
        let bytes = deckcraft_format::save(&src).expect("save");
        let mut s = Session::with_new();
        let out =
            s.execute("slide.reuse", &json!({"data": super::super::base64_encode(&bytes), "name": "src.deckcraft", "slides": [0]})).expect("reuse");
        let new: Vec<SlideId> = serde_json::from_value(out.get("ids").cloned().unwrap_or_default()).expect("ids");
        let doc = &s.doc().expect("doc").doc;
        let copy = new.first().and_then(|id| doc.slide(*id)).expect("copied slide");
        let child = match copy.shapes.first().map(|sh| &sh.kind) {
            Some(ShapeKind::Group { children, .. }) => children.first().map(|c| c.id).expect("child"),
            _ => panic!("the group is copied"),
        };
        assert_ne!(child, ShapeId(9003), "the copy's shapes have fresh ids");
        let shape = |i: usize| copy.comments.get(i).and_then(|c| c.shape);
        assert_eq!(shape(0), Some(child), "a comment on a grouped shape follows its copy");
        assert_eq!(copy.comments.first().and_then(|c| c.replies.first()).and_then(|r| r.shape), Some(child), "a reply's anchor follows the copy");
        assert_eq!(shape(1), None, "a comment on the slide stays on the slide");
        assert_eq!(shape(2), None, "an anchor naming no copied shape is cleared");
    }

    /// Links to a slide that is reused too follow the copy; links to a slide left behind, and a
    /// zoom's return to one, are removed and counted; web and relative links stay.
    #[test]
    fn reused_slides_link_to_each_others_copies() {
        let mut src = defaults::new_presentation(None);
        let template = src.slides.first().map(|s| s.as_ref().clone()).expect("slide");
        for _ in 0..2 {
            let mut sl = template.clone();
            sl.id = SlideId(src.alloc_id().expect("id"));
            src.slides.push(Arc::new(sl));
        }
        let ids: Vec<SlideId> = src.slides.iter().map(|s| s.id).collect();
        let id = |i: usize| ids.get(i).copied().unwrap_or_default();
        if let Some(sl) = src.slides.first_mut().map(Arc::make_mut) {
            sl.shapes = vec![
                Shape { id: ShapeId(9001), click: Some(link_to(id(1))), ..Default::default() },
                Shape { id: ShapeId(9002), text: Some(linked_text(id(1))), ..Default::default() },
                Shape { id: ShapeId(9003), click: Some(link_to(id(2))), ..Default::default() },
                Shape { id: ShapeId(9005), click: Some(Hyperlink { zoom_return: Some(id(2)), ..link_to(id(1)) }), ..Default::default() },
                Shape { id: ShapeId(9006), click: Some(Hyperlink { action: Action::NextSlide, ..link_to(id(2)) }), ..Default::default() },
                Shape {
                    id: ShapeId(9007),
                    click: Some(Hyperlink { action: Action::Url { url: "https://example.com/".into() }, ..link_to(id(2)) }),
                    ..Default::default()
                },
            ];
        }
        if let Some(sl) = src.slides.get_mut(1).map(Arc::make_mut) {
            sl.shapes = vec![Shape { id: ShapeId(9004), click: Some(link_to(id(0))), ..Default::default() }];
        }
        let bytes = deckcraft_format::save(&src).expect("save");
        let mut s = Session::with_new();
        for _ in 0..3 {
            s.execute("slide.new", &json!({})).expect("new");
        }
        let out = s
            .execute("slide.reuse", &json!({"data": super::super::base64_encode(&bytes), "name": "src.deckcraft", "slides": [0, 1]}))
            .expect("reuse");
        let new: Vec<SlideId> = serde_json::from_value(out.get("ids").cloned().unwrap_or_default()).expect("ids");
        let doc = &s.doc().expect("doc").doc;
        let copy = |i: usize| new.get(i).and_then(|id| doc.slide(*id)).expect("copied slide");
        let click = |sh: Option<&Shape>| sh.and_then(|sh| sh.click.as_ref()).map(|h| h.action.clone());
        let first = copy(0);
        let to = |i: usize| Some(Action::Slide { slide: new.get(i).copied().unwrap_or_default() });
        assert_eq!(click(first.shapes.first()), to(1), "shape click follows the copy");
        let run_link = first
            .shapes
            .get(1)
            .and_then(|sh| sh.text.as_ref())
            .and_then(|t| t.paragraphs.first())
            .and_then(|p| p.runs.first())
            .and_then(|r| r.props.link.as_ref())
            .map(|h| h.action.clone());
        assert_eq!(run_link, to(1), "text link follows the copy");
        assert_eq!(click(first.shapes.get(2)), None, "a link to a slide not reused is removed");
        let zoom = first.shapes.get(3).and_then(|sh| sh.click.as_ref());
        assert_eq!(zoom.map(|h| h.action.clone()), to(1), "a zoom link to a reused slide stays");
        assert_eq!(zoom.and_then(|h| h.zoom_return), None, "its return to a slide not reused is cleared");
        assert_eq!(click(first.shapes.get(4)), Some(Action::NextSlide), "a relative link stays");
        assert!(matches!(click(first.shapes.get(5)), Some(Action::Url { .. })), "a web link stays");
        assert_eq!(click(copy(1).shapes.first()), to(0), "a link back to an earlier copy follows too");
        assert_eq!(out.get("lostLinks"), Some(&json!(2)), "the removed link and cleared return are reported: {out}");
    }

    /// Reusing one slide whose link points at a slide that was not reused must not turn the link into
    /// a jump to an unrelated slide of the destination deck (slide ids repeat across decks).
    #[test]
    fn link_to_a_slide_not_reused_does_not_jump_to_a_destination_slide() {
        let mut src = Session::with_new();
        src.execute("slide.new", &json!({"title": "Source two"})).expect("new");
        src.execute("slide.new", &json!({"title": "Source three"})).expect("new");
        src.execute("slide.go", &json!({"index": 0})).expect("go");
        let shape =
            src.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 300.0, 160.0], "text": "Go to three"})).expect("insert")["id"]
                .clone();
        src.execute("insert.hyperlink", &json!({"id": shape, "slide": 2})).expect("link");
        let data = src.execute("file.saveBytes", &json!({})).expect("save")["data"].clone();

        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"title": "Mine two"})).expect("new");
        s.execute("slide.new", &json!({"title": "Mine three"})).expect("new");
        let mine: Vec<SlideId> = s.doc().expect("doc").doc.slides.iter().map(|x| x.id).collect();
        let out = s.execute("slide.reuse", &json!({"data": data, "name": "source.deckcraft", "slides": [0], "at": 3})).expect("reuse");
        let new: Vec<SlideId> = serde_json::from_value(out.get("ids").cloned().unwrap_or_default()).expect("ids");
        let doc = &s.doc().expect("doc").doc;
        let copy = new.first().and_then(|id| doc.slide(*id)).expect("copied slide");
        let target = copy.shapes.iter().find_map(|sh| match sh.click.as_ref().map(|h| &h.action) {
            Some(Action::Slide { slide }) => Some(*slide),
            _ => None,
        });
        if let Some(t) = target {
            let hit = doc.slide_index(t).and_then(|i| doc.slides.get(i)).map(|x| x.title());
            assert!(!mine.contains(&t), "the reused link now jumps to this deck's own slide {hit:?}, which the author never linked");
        }
        assert_eq!(target, None, "the link to the slide left behind is removed");
        assert_eq!(out.get("lostLinks"), Some(&json!(1)), "and reported: {out}");
    }

    /// A linked paragraph stores its link on each run and on the paragraph's end mark; reusing it
    /// without the target removes one link, however its formatting splits it, while a second linked
    /// range counts on its own.
    #[test]
    fn a_linked_paragraph_counts_as_one_lost_link() {
        let mut src = Session::with_new();
        src.execute("slide.new", &json!({"title": "Source two"})).expect("new");
        src.execute("slide.go", &json!({"index": 0})).expect("go");
        let shape = src.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 300.0, 160.0], "text": "Go to two"})).expect("insert")
            ["id"]
            .clone();
        src.execute("text.edit", &json!({"id": shape})).expect("edit");
        src.execute("text.select", &json!({"anchor": [0, 3], "caret": [0, 5]})).expect("select");
        src.execute("format.bold", &json!({"on": true})).expect("bold");
        src.execute("text.selectAll", &json!({})).expect("select all");
        src.execute("insert.hyperlink", &json!({"slide": 1})).expect("link");
        let one = |src: &mut Session| {
            let data = src.execute("file.saveBytes", &json!({})).expect("save")["data"].clone();
            let mut s = Session::with_new();
            let out = s.execute("slide.reuse", &json!({"data": data, "name": "source.deckcraft", "slides": [0], "at": 1})).expect("reuse");
            out.get("lostLinks").cloned()
        };
        assert_eq!(one(&mut src), Some(json!(1)), "one linked paragraph is one removed link");
        src.execute("text.select", &json!({"anchor": [0, 5], "caret": [0, 6]})).expect("select");
        src.execute("insert.hyperlink", &json!({"url": "https://example.org"})).expect("web link");
        assert_eq!(one(&mut src), Some(json!(2)), "a web link between them leaves two separate slide links");
    }

    /// Keep Source Formatting brings the source master and layouts, whose links are shared by every
    /// slide on them: they are relinked and counted like the slides' own.
    #[test]
    fn reused_master_and_layout_links_are_relinked_and_counted() {
        let mut src = defaults::new_presentation(None);
        let mut second = src.slides.first().map(|s| s.as_ref().clone()).expect("slide");
        second.id = SlideId(src.alloc_id().expect("id"));
        src.slides.push(Arc::new(second));
        let ids: Vec<SlideId> = src.slides.iter().map(|s| s.id).collect();
        let (reused, left) = (ids.first().copied().unwrap_or_default(), ids.get(1).copied().unwrap_or_default());
        let button = |to: SlideId| Shape { id: ShapeId(9100), click: Some(link_to(to)), ..Default::default() };
        let master = src.masters.first_mut().map(Arc::make_mut).expect("master");
        master.shapes = vec![button(left)];
        let mut level = deckcraft_model::text::LevelStyle::default();
        level.run.link = Some(link_to(left));
        master.other_style.set(0, level);
        master.layouts.first_mut().expect("layout").shapes = vec![button(reused)];
        let data = super::super::base64_encode(&deckcraft_format::save(&src).expect("save"));

        let mut s = Session::with_new();
        let out = s.execute("slide.reuse", &json!({"data": data, "name": "src.deckcraft", "slides": [0], "keepFormatting": true})).expect("reuse");
        let new: Vec<SlideId> = serde_json::from_value(out.get("ids").cloned().unwrap_or_default()).expect("ids");
        let master = s.doc().expect("doc").doc.masters.last().expect("imported master");
        assert_eq!(master.shapes.first().and_then(|sh| sh.click.as_ref()), None, "the master's link is removed");
        assert_eq!(master.other_style.level(0).and_then(|l| l.run.link.as_ref()), None, "so is its text style's");
        let layout = master.layouts.first().and_then(|l| l.shapes.first()).and_then(|sh| sh.click.as_ref());
        assert_eq!(layout.map(|h| h.action.clone()), new.first().map(|id| Action::Slide { slide: *id }), "a layout link follows the copy");
        assert_eq!(out.get("lostLinks"), Some(&json!(1)), "the master shape's link; no text shows the style's: {out}");
    }

    /// A link in one shared style is lost by every placeholder text that shows it, so each such
    /// range counts, and not the style, an empty placeholder or the layout's own prompt.
    #[test]
    fn a_lost_link_from_a_shared_style_counts_once_per_text_that_shows_it() {
        for from in ["layout placeholder", "master placeholder", "master text style", "table"] {
            let mut src = defaults::new_presentation(None);
            let mut second = src.slides.first().map(|s| s.as_ref().clone()).expect("slide");
            second.id = SlideId(src.alloc_id().expect("id"));
            let left = second.id;
            src.slides.push(Arc::new(second));
            let mut level = deckcraft_model::text::LevelStyle::default();
            level.run.link = Some(link_to(left));
            let slide = src.slides.first().map(|s| s.as_ref().clone()).expect("slide");
            let title = slide.shapes.iter().find(|s| s.ph_type().is_some_and(|k| k.is_title())).cloned().expect("title placeholder");
            let sized = |id: u32, text: TextBody| {
                if from == "table" {
                    let mut table = Table::new(1, 1, 100.0, 24.0);
                    table.rows[0].cells[0].text = text;
                    Shape { id: ShapeId(id), kind: ShapeKind::Table(table), ..Default::default() }
                } else {
                    Shape { id: ShapeId(id), text: Some(text), ..title.clone() }
                }
            };
            // The first run links to the slide itself, so the rest is one range that inherits; the
            // last body has the lost link on its first run too, which joins the inherited range.
            let mut split = TextBody::from_text("own");
            let p = split.paragraphs.first_mut().expect("paragraph");
            let plain = p.runs.first().cloned().expect("run");
            p.runs.first_mut().expect("run").props.link = Some(link_to(slide.id));
            p.runs.extend([plain.clone(), plain.clone()]);
            let mut joined = linked_text(left);
            joined.paragraphs.first_mut().expect("paragraph").runs.push(plain);
            let shapes = vec![
                sized(9001, TextBody::from_text("one")),
                sized(9002, TextBody::from_text("two")),
                sized(9003, split),
                sized(9004, joined),
                sized(9005, TextBody::from_text("")),
            ];
            Arc::make_mut(src.slides.first_mut().expect("slide")).shapes = shapes;
            let master = src.masters.first_mut().map(Arc::make_mut).expect("master");
            let at = master.layouts.iter().position(|l| l.id == slide.layout).expect("layout");
            let prompt = |shapes: &mut Vec<Shape>, linked: bool| {
                let sh = shapes.iter_mut().find(|s| s.ph_type().is_some_and(|k| k.is_title())).expect("title");
                let mut text = TextBody::from_text("hint");
                if linked {
                    text.list_style.set(0, level.clone());
                }
                sh.text = Some(text);
            };
            prompt(&mut master.layouts[at].shapes, from == "layout placeholder");
            prompt(&mut master.shapes, from == "master placeholder");
            match from {
                "master text style" => master.title_style.set(0, level.clone()),
                "table" => master.other_style.set(0, level.clone()),
                _ => {}
            }
            let data = super::super::base64_encode(&deckcraft_format::save(&src).expect("save"));

            let mut s = Session::with_new();
            let out =
                s.execute("slide.reuse", &json!({"data": data, "name": "src.deckcraft", "slides": [0], "keepFormatting": true})).expect("reuse");
            assert_eq!(out.get("lostLinks"), Some(&json!(4)), "{from}: {out}");
            let doc = &s.doc().expect("doc").doc;
            let master = doc.masters.last().expect("imported master");
            let lists = master.shapes.iter().chain(&master.layouts[at].shapes).filter_map(|s| s.text.as_ref()).map(|t| &t.list_style);
            let left = lists.chain([&master.title_style, &master.other_style]).flat_map(|l| l.levels.iter().flatten()).any(|l| l.run.link.is_some());
            assert!(!left, "{from}: the shared style's link is removed");
        }
    }

    /// A prompt's list-style link to a reused slide follows the copy once: relinked a second time,
    /// the copy's id would read as a source id and the link would be removed or sent elsewhere.
    #[test]
    fn a_surviving_prompt_list_style_link_is_relinked_once() {
        let mut src = defaults::new_presentation(None);
        let slide = src.slides.first().map(|s| s.as_ref().clone()).expect("slide");
        let mut level = deckcraft_model::text::LevelStyle::default();
        level.run.link = Some(link_to(slide.id));
        let master = src.masters.first_mut().map(Arc::make_mut).expect("master");
        let at = master.layouts.iter().position(|l| l.id == slide.layout).expect("layout");
        let prompt = master.layouts[at].shapes.iter_mut().find(|s| s.ph_type().is_some_and(|k| k.is_title())).expect("title");
        let mut text = TextBody::from_text("hint");
        text.list_style.set(0, level);
        prompt.text = Some(text);
        let data = super::super::base64_encode(&deckcraft_format::save(&src).expect("save"));

        let mut s = Session::with_new();
        for _ in 0..3 {
            s.execute("slide.new", &json!({})).expect("new");
        }
        let out = s.execute("slide.reuse", &json!({"data": data, "name": "src.deckcraft", "slides": [0], "keepFormatting": true})).expect("reuse");
        let new: Vec<SlideId> = serde_json::from_value(out.get("ids").cloned().unwrap_or_default()).expect("ids");
        let copy = new.first().copied().expect("copy");
        assert_ne!(copy, slide.id, "the copy's id differs from its source's");
        let master = s.doc().expect("doc").doc.masters.last().expect("imported master");
        let prompt = master.layouts[at].shapes.iter().find(|s| s.ph_type().is_some_and(|k| k.is_title())).and_then(|s| s.text.as_ref());
        let link = prompt.and_then(|t| t.list_style.level(0)).and_then(|l| l.run.link.as_ref()).map(|h| h.action.clone());
        assert_eq!(link, Some(Action::Slide { slide: copy }), "the prompt's style link follows the copy");
        assert_eq!(out.get("lostLinks"), Some(&json!(0)), "{out}");
    }

    /// Without the source formatting the copies take this deck's styles, whose links are its own.
    #[test]
    fn links_of_the_destination_styles_are_not_counted_as_lost() {
        let mut s = Session::with_new();
        s.edit(|doc, _| {
            let own = doc.slides[0].id;
            let mut level = deckcraft_model::text::LevelStyle::default();
            level.run.link = Some(link_to(own));
            Arc::make_mut(&mut doc.masters[0]).title_style.set(0, level);
            Ok(())
        })
        .expect("edit");
        let mut src = Session::with_new();
        src.execute("slide.new", &json!({"title": "Source"})).expect("new");
        let data = src.execute("file.saveBytes", &json!({})).expect("save")["data"].clone();
        let out = s.execute("slide.reuse", &json!({"data": data, "name": "src.deckcraft", "slides": [1]})).expect("reuse");
        assert_eq!(out.get("lostLinks"), Some(&json!(0)), "{out}");
        assert!(s.doc().expect("doc").doc.masters[0].title_style.level(0).is_some_and(|l| l.run.link.is_some()), "the deck keeps its link");
    }

    /// A removed link must not leave its text with a default link underneath (the paragraph's or
    /// the list level's); text that had the default keeps it.
    #[test]
    fn a_removed_text_link_does_not_bring_out_a_default_link() {
        let web = |url: &str| Hyperlink { action: Action::Url { url: url.into() }, ..link_to(SlideId(0)) };
        for in_list_style in [false, true] {
            let mut src = defaults::new_presentation(None);
            let mut second = src.slides.first().map(|s| s.as_ref().clone()).expect("slide");
            second.id = SlideId(src.alloc_id().expect("id"));
            let left = second.id;
            src.slides.push(Arc::new(second));
            let mut text = TextBody::from_text("go");
            let p = text.paragraphs.first_mut().expect("paragraph");
            let mut linked = p.runs.first().cloned().expect("run");
            linked.props.link = Some(link_to(left));
            linked.props.hover = Some(link_to(left));
            p.runs.push(linked);
            let default = if in_list_style {
                let mut level = deckcraft_model::text::LevelStyle::default();
                level.run.link = Some(web("https://example.com/"));
                level.run.hover = Some(web("https://example.com/"));
                text.list_style.set(0, level);
                None
            } else {
                Some(web("https://example.com/"))
            };
            let p = text.paragraphs.first_mut().expect("paragraph");
            p.def_props.link.clone_from(&default);
            p.def_props.hover = default;
            let slide = Arc::make_mut(src.slides.first_mut().expect("slide"));
            slide.shapes = vec![Shape { id: ShapeId(9001), text: Some(text), ..Default::default() }];
            let data = super::super::base64_encode(&deckcraft_format::save(&src).expect("save"));

            let mut s = Session::with_new();
            let out = s.execute("slide.reuse", &json!({"data": data, "name": "src.deckcraft", "slides": [0], "at": 1})).expect("reuse");
            let doc = &s.doc().expect("doc").doc;
            let body = doc.slides.get(1).and_then(|sl| sl.shapes.first()).and_then(|sh| sh.text.as_ref()).expect("text");
            let p = body.paragraphs.first().expect("paragraph");
            let level = body.list_style.level(p.level).map(|l| &l.run);
            let got: Vec<[bool; 2]> = p
                .runs
                .iter()
                .map(|r| {
                    let mut props = r.props.clone();
                    props.inherit(&p.def_props);
                    if let Some(level) = level {
                        props.inherit(level);
                    }
                    [props.link.is_some(), props.hover.is_some()]
                })
                .collect();
            assert_eq!(got, [[true, true], [false, false]], "list style: {in_list_style}");
            assert_eq!(out.get("lostLinks"), Some(&json!(2)), "one click and one hover link: {out}");
        }
    }

    /// With Keep Source Formatting, a removed link must not show the link of an imported
    /// placeholder or text style; the other text that inherited one keeps it.
    #[test]
    fn a_removed_text_link_does_not_bring_out_a_link_from_an_imported_style() {
        let web = Hyperlink { action: Action::Url { url: "https://example.com/".into() }, ..link_to(SlideId(0)) };
        let mut level = deckcraft_model::text::LevelStyle::default();
        level.run.link = Some(web.clone());
        level.run.hover = Some(web);
        for from in ["layout placeholder", "master placeholder", "master text style", "table"] {
            let mut src = defaults::new_presentation(None);
            let mut second = src.slides.first().map(|s| s.as_ref().clone()).expect("slide");
            second.id = SlideId(src.alloc_id().expect("id"));
            let left = second.id;
            src.slides.push(Arc::new(second));
            let slide = src.slides.first().map(|s| s.as_ref().clone()).expect("slide");
            let title = slide.shapes.iter().find(|s| s.ph.is_some()).cloned().expect("title placeholder");
            let mut text = TextBody::from_text("go");
            let p = text.paragraphs.first_mut().expect("paragraph");
            let mut linked = p.runs.first().cloned().expect("run");
            linked.props.link = Some(link_to(left));
            linked.props.hover = Some(link_to(left));
            p.runs.push(linked);
            let shape = if from == "table" {
                let mut table = Table::new(1, 1, 100.0, 24.0);
                table.rows[0].cells[0].text = text;
                Shape { id: ShapeId(9001), kind: ShapeKind::Table(table), ..Default::default() }
            } else {
                Shape { text: Some(text), ..title.clone() }
            };
            // A second placeholder of the same kind, with no link of its own, keeps the style's.
            let plain = Shape { id: ShapeId(9002), text: Some(TextBody::from_text("stay")), ..title.clone() };
            Arc::make_mut(src.slides.first_mut().expect("slide")).shapes = vec![shape, plain];
            let master = src.masters.first_mut().map(Arc::make_mut).expect("master");
            let layout = master.layouts.iter_mut().find(|l| l.id == slide.layout).expect("layout");
            let ph = title.ph.as_ref().map(|p| p.kind);
            let in_list = |shapes: &mut Vec<Shape>| {
                let target = shapes.iter_mut().find(|s| s.ph.as_ref().is_some_and(|p| Some(p.kind) == ph || p.kind.is_title()));
                target.expect("title").text.get_or_insert_with(|| TextBody::from_text("")).list_style.set(0, level.clone());
            };
            match from {
                "layout placeholder" => in_list(&mut layout.shapes),
                "master placeholder" => in_list(&mut master.shapes),
                "master text style" => master.title_style.set(0, level.clone()),
                _ => {
                    master.other_style.set(0, level.clone());
                    master.title_style.set(0, level.clone());
                }
            }
            // The title placeholders of the master and the layout have text of their own.
            let at = master.layouts.iter().position(|l| l.id == slide.layout).expect("layout");
            for sh in master.shapes.iter_mut().chain(master.layouts[at].shapes.iter_mut()) {
                if sh.ph.as_ref().is_some_and(|p| p.kind.is_title()) {
                    let list_style = sh.text.take().map(|t| t.list_style).unwrap_or_default();
                    sh.text = Some(TextBody { list_style, ..TextBody::from_text("hint") });
                }
            }
            let hints = |doc: &Presentation| -> Vec<[bool; 2]> {
                let master = doc.masters.last().expect("master");
                let layout = &master.layouts[at];
                let on = [(resolve::Ctx::for_master(doc, master), &master.shapes), (resolve::Ctx::for_layout(doc, master, layout), &layout.shapes)];
                on.iter()
                    .map(|(ctx, shapes)| {
                        let sh = shapes.iter().find(|s| s.ph.as_ref().is_some_and(|p| p.kind.is_title())).expect("title");
                        let p = sh.text.as_ref().and_then(|t| t.paragraphs.first()).expect("paragraph");
                        let r = resolve::run(ctx, sh, p, &p.runs.first().expect("run").props);
                        [r.link.is_some(), r.hover.is_some()]
                    })
                    .collect()
            };
            let had = hints(&src);
            assert_eq!(had, [[from != "layout placeholder"; 2], [true; 2]], "{from}");
            let data = super::super::base64_encode(&deckcraft_format::save(&src).expect("save"));

            let mut s = Session::with_new();
            let out =
                s.execute("slide.reuse", &json!({"data": data, "name": "src.deckcraft", "slides": [0], "keepFormatting": true})).expect("reuse");
            let doc = &s.doc().expect("doc").doc;
            assert_eq!(hints(doc), had, "{from}: the placeholders' own text keeps its links");
            let copy = doc.slides.get(1).expect("reused slide");
            let ctx = resolve::Ctx::for_slide(doc, copy).expect("context");
            let linked = |sh: &Shape| -> Vec<[bool; 2]> {
                let cell;
                let (sh, body) = match &sh.kind {
                    ShapeKind::Table(t) => {
                        cell = Shape::table_cell(t.rows[0].cells[0].text.clone());
                        (&cell, cell.text.as_ref())
                    }
                    _ => (sh, sh.text.as_ref()),
                };
                let p = body.and_then(|t| t.paragraphs.first()).expect("paragraph");
                let got = p.runs.iter().map(|r| resolve::run(&ctx, sh, p, &r.props));
                got.map(|r| [r.link.is_some(), r.hover.is_some()]).collect()
            };
            assert_eq!(linked(&copy.shapes[0]), [[true, true], [false, false]], "{from}");
            assert_eq!(linked(&copy.shapes[1]), [[true, true]], "{from}");
            assert_eq!(out.get("lostLinks"), Some(&json!(2)), "{from}: {out}");
        }
    }

    /// A link stored as a default is one link over the text that has it, not one more per place.
    #[test]
    fn a_link_stored_as_a_default_too_counts_once() {
        let mut src = defaults::new_presentation(None);
        let mut second = src.slides.first().map(|s| s.as_ref().clone()).expect("slide");
        second.id = SlideId(src.alloc_id().expect("id"));
        let left = second.id;
        src.slides.push(Arc::new(second));
        let mut text = linked_text(left);
        let mut level = deckcraft_model::text::LevelStyle::default();
        level.run.link = Some(link_to(left));
        text.list_style.set(0, level);
        text.paragraphs.first_mut().expect("paragraph").def_props.link = Some(link_to(left));
        let slide = Arc::make_mut(src.slides.first_mut().expect("slide"));
        slide.shapes = vec![Shape { id: ShapeId(9001), text: Some(text), ..Default::default() }];
        let data = super::super::base64_encode(&deckcraft_format::save(&src).expect("save"));

        let mut s = Session::with_new();
        let out = s.execute("slide.reuse", &json!({"data": data, "name": "src.deckcraft", "slides": [0]})).expect("reuse");
        assert_eq!(out.get("lostLinks"), Some(&json!(1)), "{out}");
    }

    /// The list that lets a dialog offer the slides of the other file; picking from it brings in
    /// exactly those.
    #[test]
    fn reuse_list_names_the_slides_and_the_picked_ones_come_in() {
        let mut src = Session::with_new();
        for t in ["Alpha", "Beta", "Gamma"] {
            src.execute("slide.new", &json!({"layout": "titleAndContent", "title": t})).expect("new");
        }
        let last_slide = src.doc().expect("doc").doc.slides.len() - 1;
        src.execute("slide.hide", &json!({"index": last_slide})).expect("hide");
        let bytes = crate::cmd::file::save_bytes(&src.doc().expect("doc").doc, "deckcraft").expect("save");
        let data = super::super::base64_encode(&bytes);

        let mut s = Session::with_new();
        let listed = s.execute("slide.reuseList", &json!({"data": data, "name": "src.deckcraft"})).expect("list");
        let slides = listed["slides"].as_array().expect("slides");
        let title = |i: usize| slides.iter().find(|x| x["index"] == i).and_then(|x| x["title"].as_str()).unwrap_or_default().to_string();
        assert!(slides.len() >= 3);
        let (a, b, g) = (title(slides.len() - 3), title(slides.len() - 2), title(slides.len() - 1));
        assert_eq!((a.as_str(), b.as_str(), g.as_str()), ("Alpha", "Beta", "Gamma"));
        assert_eq!(slides.last().map(|x| x["hidden"].clone()), Some(json!(true)));
        assert_eq!(s.doc().expect("doc").doc.slides.len(), 1, "listing changes nothing");

        let last = slides.len() - 1;
        s.execute("slide.reuse", &json!({"data": data, "name": "src.deckcraft", "slides": [last - 2, last]})).expect("reuse");
        let titles: Vec<String> = s.doc().expect("doc").doc.slides.iter().map(|x| x.title()).collect();
        assert!(titles.iter().any(|t| t == "Alpha") && titles.iter().any(|t| t == "Gamma"));
        assert!(!titles.iter().any(|t| t == "Beta"), "a slide that was not picked stays out");
    }

    // ---- which layout a slide brought into another deck is on (observed in PowerPoint) ----

    fn frame(x: f64) -> Xfrm {
        Xfrm::new(x, 150.0, 405.0, 320.0)
    }

    /// A layout with a title and one content placeholder per `(idx, frame)`, added to the first master.
    fn add_layout(p: &mut Presentation, name: &str, contents: &[(u32, Xfrm)]) -> LayoutId {
        use deckcraft_model::{PhType, Placeholder};
        let id = LayoutId(p.alloc_id().expect("layout id"));
        let mut shapes = vec![Shape {
            id: ShapeId(p.alloc_id().expect("title id")),
            ph: Some(Placeholder { kind: PhType::Title, idx: 0, ..Default::default() }),
            ..Default::default()
        }];
        for (idx, xfrm) in contents {
            let ph = Some(Placeholder { kind: PhType::Obj, idx: *idx, ..Default::default() });
            shapes.push(Shape { id: ShapeId(p.alloc_id().expect("content id")), ph, xfrm: Some(*xfrm), ..Default::default() });
        }
        let layout = deckcraft_model::Layout { id, name: name.into(), shapes, show_master_shapes: true, ..Default::default() };
        if let Some(m) = p.masters.first_mut() {
            Arc::make_mut(m).layouts.push(layout);
        }
        id
    }

    /// A one-slide deck whose slide ("A", "B", "C") is on a layout "L2" with two contents, idx 10 and 11.
    fn source_with_l2() -> Presentation {
        use deckcraft_model::{PhType, Placeholder};
        let mut p = defaults::new_presentation(None);
        let l2 = add_layout(&mut p, "L2", &[(10, frame(60.0)), (11, frame(495.0))]);
        let ph = |idx, kind| Some(Placeholder { kind, idx, ..Default::default() });
        let mut shapes = vec![];
        for (text, idx, kind) in [("A", 0, PhType::Title), ("B", 10, PhType::Obj), ("C", 11, PhType::Obj)] {
            let id = ShapeId(p.alloc_id().expect("shape id"));
            shapes.push(Shape { id, ph: ph(idx, kind), text: Some(TextBody::from_text(text)), ..Default::default() });
        }
        if let Some(slide) = p.slides.first_mut().map(Arc::make_mut) {
            slide.layout = l2;
            slide.shapes = shapes;
        }
        p
    }

    fn reuse_into(dest: &mut Session, src: &Presentation) {
        let bytes = deckcraft_format::save(src).expect("save source");
        dest.execute("slide.reuse", &json!({"data": super::super::base64_encode(&bytes), "name": "source.deckcraft", "slides": [0]})).expect("reuse");
    }

    fn layout_names(p: &Presentation) -> Vec<String> {
        p.masters.iter().flat_map(|m| m.layouts.iter().map(|l| l.name.clone())).collect()
    }

    fn layout_name_of(p: &Presentation, slide: usize) -> String {
        p.slides.get(slide).and_then(|s| p.layout(s.layout)).map(|(_, l)| l.name.clone()).expect("the slide's layout")
    }

    /// Where the slide's placeholder with this text is drawn, if a layout placeholder gives it its frame.
    fn frame_of(p: &Presentation, slide: usize, text: &str) -> Option<Xfrm> {
        use deckcraft_model::resolve::{Ctx, parents, xfrm};
        let slide = p.slides.get(slide)?;
        let ctx = Ctx::for_slide(p, slide)?;
        let shape = slide.shapes.iter().find(|s| s.text.as_ref().is_some_and(|t| t.text() == text))?;
        parents(&ctx, shape).0.map(|_| xfrm(&ctx, shape))
    }

    #[test]
    fn a_reused_slide_takes_the_destination_layout_with_the_same_placeholders_whatever_its_name_or_frames() {
        let src = source_with_l2();
        // Same name and placeholders, other frames: the destination's layout, with its frames.
        let mut same_name = Session::with_new();
        same_name
            .edit(|doc, _| {
                add_layout(doc, "L2", &[(10, frame(70.0)), (11, frame(505.0))]);
                Ok(())
            })
            .expect("seed");
        let before = layout_names(&same_name.doc().expect("doc").doc);
        reuse_into(&mut same_name, &src);
        let doc = &same_name.doc().expect("doc").doc;
        assert_eq!(layout_names(doc), before, "no layout was brought along");
        assert_eq!(layout_name_of(doc, 1), "L2");
        assert_eq!(frame_of(doc, 1, "C").map(|x| x.x), Some(505.0));
        // Another name with the same placeholders: that layout.
        let mut other_name = Session::with_new();
        other_name
            .edit(|doc, _| {
                add_layout(doc, "L7", &[(10, frame(60.0)), (11, frame(495.0))]);
                Ok(())
            })
            .expect("seed");
        reuse_into(&mut other_name, &src);
        let doc = &other_name.doc().expect("doc").doc;
        assert_eq!(layout_name_of(doc, 1), "L7");
    }

    #[test]
    fn a_reused_slide_brings_its_layout_along_when_no_destination_layout_has_its_placeholders() {
        let src = source_with_l2();
        // The destination's L2 has one content: the source's L2 joins as 1_L2 and C stays paired.
        let mut one_content = Session::with_new();
        one_content
            .edit(|doc, _| {
                add_layout(doc, "L2", &[(10, frame(60.0))]);
                Ok(())
            })
            .expect("seed");
        let before = layout_names(&one_content.doc().expect("doc").doc).len();
        reuse_into(&mut one_content, &src);
        let doc = &one_content.doc().expect("doc").doc;
        assert_eq!(layout_names(doc).len(), before + 1);
        assert_eq!(layout_name_of(doc, 1), "1_L2");
        assert_eq!(frame_of(doc, 1, "C").map(|x| x.x), Some(495.0), "C takes its frame from the layout that came along");
        assert_eq!(frame_of(doc, 1, "B").map(|x| x.x), Some(60.0));
        // No L2 at all (and no built-in layout has idx 10 and 11): it joins under its own name.
        let mut none = Session::with_new();
        reuse_into(&mut none, &src);
        let doc = &none.doc().expect("doc").doc;
        assert_eq!(layout_name_of(doc, 1), "L2");
        assert_eq!(frame_of(doc, 1, "C").map(|x| x.x), Some(495.0));
        // A second reuse finds the layout that came along instead of adding another.
        let count = layout_names(doc).len();
        reuse_into(&mut none, &src);
        assert_eq!(layout_names(&none.doc().expect("doc").doc).len(), count);
    }

    #[test]
    fn a_pasted_slide_takes_or_brings_its_layout_like_a_reused_one() {
        let src = source_with_l2();
        let mut a = Session::with_new();
        a.edit(|doc, _| {
            *doc = src.clone();
            Ok(())
        })
        .expect("source deck");
        a.execute("edit.copy", &json!({"scope": "slides"})).expect("copy");
        // A destination whose L2 has one content: the layout joins as 1_L2 and C keeps its frame.
        let mut b = Session::with_new();
        b.edit(|doc, _| {
            add_layout(doc, "L2", &[(10, frame(60.0))]);
            Ok(())
        })
        .expect("seed");
        b.clipboard = a.clipboard.clone();
        b.execute("edit.paste", &json!({"scope": "slides"})).expect("paste");
        let doc = &b.doc().expect("doc").doc;
        assert_eq!(layout_name_of(doc, 1), "1_L2");
        assert_eq!(frame_of(doc, 1, "C").map(|x| x.x), Some(495.0));
        // A destination with the same placeholders under another name: that layout, nothing added.
        let mut c = Session::with_new();
        c.edit(|doc, _| {
            add_layout(doc, "L7", &[(10, frame(60.0)), (11, frame(495.0))]);
            Ok(())
        })
        .expect("seed");
        let before = layout_names(&c.doc().expect("doc").doc).len();
        c.clipboard = a.clipboard.clone();
        c.execute("edit.paste", &json!({"scope": "slides"})).expect("paste");
        let doc = &c.doc().expect("doc").doc;
        assert_eq!((layout_name_of(doc, 1), layout_names(doc).len()), ("L7".to_string(), before));
        // Pasting in the deck it was copied from keeps the slide on its own layout.
        a.execute("edit.paste", &json!({"scope": "slides"})).expect("paste in the source");
        let doc = &a.doc().expect("doc").doc;
        assert_eq!(doc.slides.len(), 2);
        assert_eq!(doc.slides[0].layout, doc.slides[1].layout);
    }

    #[test]
    fn links_on_a_layout_that_comes_along_follow_the_copies() {
        // "A" is on L2, whose title links to the second slide.
        let mut src = source_with_l2();
        let mut second = src.slides.first().map(|s| s.as_ref().clone()).expect("slide");
        second.id = SlideId(src.alloc_id().expect("slide id"));
        second.shapes.clear();
        let target = second.id;
        src.slides.push(Arc::new(second));
        if let Some(m) = src.masters.first_mut().map(Arc::make_mut)
            && let Some(l) = m.layouts.iter_mut().find(|l| l.name == "L2")
            && let Some(sh) = l.shapes.first_mut()
        {
            sh.click = Some(link_to(target));
        }
        let link = |p: &Presentation, slide: usize| {
            let (_, layout) = p.slides.get(slide).and_then(|s| p.layout(s.layout)).expect("layout");
            layout.shapes.first().and_then(|s| s.click.as_ref()).map(|h| h.action.clone())
        };
        let data = super::super::base64_encode(&deckcraft_format::save(&src).expect("save source"));
        let reuse = |picked: &[usize]| {
            let mut s = Session::with_new();
            let out = s.execute("slide.reuse", &json!({"data": data, "name": "source.deckcraft", "slides": picked})).expect("reuse");
            (s.doc().expect("doc").doc.clone(), out["lostLinks"].as_u64())
        };
        let (doc, lost) = reuse(&[0, 1]);
        assert_eq!((link(&doc, 1), lost), (Some(Action::Slide { slide: doc.slides[2].id }), Some(0)));
        let (doc, lost) = reuse(&[0]);
        assert_eq!((link(&doc, 1), lost), (None, Some(1)), "the linked slide stayed behind");

        let mut a = Session::with_new();
        a.edit(|doc, _| {
            *doc = src.clone();
            Ok(())
        })
        .expect("source deck");
        a.execute("slide.go", &json!({"index": 0})).expect("go");
        a.execute("edit.copy", &json!({"scope": "slides"})).expect("copy");
        let mut b = Session::with_new();
        b.clipboard = a.clipboard.clone();
        b.execute("edit.paste", &json!({"scope": "slides"})).expect("paste");
        assert_eq!(link(&b.doc().expect("doc").doc, 1), None, "the linked slide was not copied");
    }

    #[test]
    fn a_removed_link_stays_removed_under_a_layout_that_comes_along() {
        // The title of L2 links to the second slide by default; "A" on it links to the third instead.
        let mut src = source_with_l2();
        let mut more = || {
            let mut sl = src.slides.first().map(|s| s.as_ref().clone()).expect("slide");
            sl.id = SlideId(src.alloc_id().expect("slide id"));
            sl.shapes.clear();
            let id = sl.id;
            src.slides.push(Arc::new(sl));
            id
        };
        let (second, third) = (more(), more());
        if let Some(m) = src.masters.first_mut().map(Arc::make_mut)
            && let Some(l) = m.layouts.iter_mut().find(|l| l.name == "L2")
            && let Some(sh) = l.shapes.first_mut()
        {
            let mut text = TextBody::from_text("prompt");
            let mut level = sh.text.as_ref().and_then(|t| t.list_style.level(0)).cloned().unwrap_or_default();
            level.run.link = Some(link_to(second));
            text.list_style.set(0, level);
            sh.text = Some(text);
        }
        if let Some(r) = src
            .slides
            .first_mut()
            .map(Arc::make_mut)
            .and_then(|s| s.shapes.first_mut())
            .and_then(|sh| sh.text.as_mut())
            .and_then(|t| t.paragraphs.first_mut())
            .and_then(|p| p.runs.first_mut())
        {
            r.props.link = Some(link_to(third));
        }
        // A second paragraph has only the layout's link.
        if let Some(t) = src.slides.first_mut().map(Arc::make_mut).and_then(|s| s.shapes.first_mut()).and_then(|sh| sh.text.as_mut())
            && let Some(mut plain) = t.paragraphs.first().cloned()
        {
            for r in &mut plain.runs {
                r.props.link = None;
            }
            t.paragraphs.push(plain);
        }
        let data = super::super::base64_encode(&deckcraft_format::save(&src).expect("save source"));
        let mut s = Session::with_new();
        s.execute("slide.reuse", &json!({"data": data, "name": "source.deckcraft", "slides": [0, 1]})).expect("reuse");
        let doc = &s.doc().expect("doc").doc;
        let slide = doc.slides.get(1).expect("reused slide");
        let sh = slide.shapes.first().expect("title");
        let ctx = deckcraft_model::resolve::Ctx::for_slide(doc, slide).expect("ctx");
        let shown: Vec<_> = sh
            .text
            .iter()
            .flat_map(|t| &t.paragraphs)
            .map(|p| deckcraft_model::resolve::run(&ctx, sh, p, &p.runs.first().expect("run").props).link.map(|h| h.action))
            .collect();
        assert_eq!(shown, vec![None, Some(Action::Slide { slide: doc.slides[2].id })]);
    }

    #[test]
    fn a_table_on_a_layout_that_comes_along_keeps_its_style() {
        let mut src = source_with_l2();
        src.table_styles.push(TableStyleDef { id: CUSTOM_STYLE.into(), name: "Owned".into(), ..Default::default() });
        let table = deckcraft_model::Table { style: CUSTOM_STYLE.into(), ..Default::default() };
        let id = ShapeId(src.alloc_id().expect("table id"));
        if let Some(m) = src.masters.first_mut().map(Arc::make_mut)
            && let Some(l) = m.layouts.iter_mut().find(|l| l.name == "L2")
        {
            l.shapes.push(Shape { id, kind: ShapeKind::Table(table), ..Default::default() });
        }
        let mut s = Session::with_new();
        reuse_into(&mut s, &src);
        let doc = &s.doc().expect("doc").doc;
        assert!(doc.table_styles.iter().any(|style| style.id == CUSTOM_STYLE));
    }

    #[test]
    fn a_picture_in_an_imported_table_style_comes_along_once() {
        let mut src = source_with_l2();
        let media = src.add_media("pic.png", "image/png", vec![9, 9, 9]).expect("media id");
        let fill = Some(Fill::Picture(PictureFill { media, ..Default::default() }));
        let background = Some(deckcraft_model::table::TablePartStyle { fill, ..Default::default() });
        src.table_styles.push(TableStyleDef { id: CUSTOM_STYLE.into(), name: "Owned".into(), background, ..Default::default() });
        let id = ShapeId(src.alloc_id().expect("table id"));
        let table = Table { style: CUSTOM_STYLE.into(), ..Default::default() };
        if let Some(sl) = src.slides.first_mut().map(Arc::make_mut) {
            sl.shapes.push(Shape { id, kind: ShapeKind::Table(table), ..Default::default() });
        }
        let mut s = Session::with_new();
        // Ids of the destination's own media must not be taken for the source's.
        s.edit(|doc, _| {
            doc.add_media("mine.png", "image/png", vec![1]).expect("media id");
            Ok(())
        })
        .expect("own media");
        reuse_into(&mut s, &src);
        reuse_into(&mut s, &src);
        let doc = &s.doc().expect("doc").doc;
        assert_eq!(doc.table_styles.iter().filter(|t| t.name == "Owned").count(), 1);
        let style = doc.table_styles.iter().find(|t| t.name == "Owned").expect("style");
        let Some(Fill::Picture(p)) = style.background.as_ref().and_then(|b| b.fill.as_ref()) else { panic!("picture fill") };
        assert_eq!(doc.media(p.media).map(|m| m.data.as_slice().to_vec()), Some(vec![9, 9, 9]));
    }

    #[test]
    fn every_built_in_layout_goes_to_the_layout_of_its_own_name_vertical_text_ones_included() {
        // Observed in PowerPoint: a slide on each of the eleven built-in layouts, inserted or pasted into
        // a new presentation, went to the layout of the same name and nothing was added.
        let mut src = defaults::new_presentation(None);
        let layouts: Vec<(LayoutId, String)> = src.masters.iter().flat_map(|m| m.layouts.iter().map(|l| (l.id, l.name.clone()))).collect();
        assert!(layouts.iter().any(|(_, n)| n.contains("Vertical")), "the built-in vertical layouts exist: {layouts:?}");
        for (k, (id, _)) in layouts.iter().enumerate() {
            let slide = if k == 0 {
                src.slides.first().cloned()
            } else {
                src.slides
                    .first()
                    .cloned()
                    .map(|s| Arc::new(deckcraft_model::Slide { id: SlideId(src.alloc_id().expect("slide id")), ..(*s).clone() }))
            };
            if let Some(mut slide) = slide {
                Arc::make_mut(&mut slide).layout = *id;
                if k == 0 {
                    src.slides[0] = slide;
                } else {
                    src.slides.push(slide);
                }
            }
        }
        let mut dest = Session::with_new();
        let before = layout_names(&dest.doc().expect("doc").doc);
        let bytes = deckcraft_format::save(&src).expect("save source");
        let all: Vec<usize> = (0..layouts.len()).collect();
        dest.execute("slide.reuse", &json!({"data": super::super::base64_encode(&bytes), "name": "source.deckcraft", "slides": all})).expect("reuse");
        let doc = &dest.doc().expect("doc").doc;
        assert_eq!(layout_names(doc), before, "no layout was brought along");
        for (k, (_, name)) in layouts.iter().enumerate() {
            assert_eq!(&layout_name_of(doc, k + 1), name, "the slide on {name}");
        }
    }

    #[test]
    fn with_several_destination_layouts_of_the_same_placeholders_the_one_of_the_same_name_then_the_first() {
        // Observed in PowerPoint: destination layouts TB_A and TB_B alike; a slide on TB_B went to TB_B,
        // a slide on TB_C to the first of them, whichever order they were in.
        let place = |name: &str, order: [&str; 2]| {
            let mut dest = Session::with_new();
            dest.edit(|doc, _| {
                for n in order {
                    add_layout(doc, n, &[(10, frame(60.0)), (11, frame(495.0))]);
                }
                Ok(())
            })
            .expect("seed");
            let mut src = defaults::new_presentation(None);
            let l = add_layout(&mut src, name, &[(10, frame(60.0)), (11, frame(495.0))]);
            if let Some(slide) = src.slides.first_mut().map(Arc::make_mut) {
                slide.layout = l;
            }
            reuse_into(&mut dest, &src);
            layout_name_of(&dest.doc().expect("doc").doc, 1)
        };
        assert_eq!(place("TB_B", ["TB_A", "TB_B"]), "TB_B");
        assert_eq!(place("TB_C", ["TB_A", "TB_B"]), "TB_A");
        assert_eq!(place("TB_C", ["TB_B", "TB_A"]), "TB_B");
    }

    #[test]
    fn a_pasted_slide_brings_the_media_of_its_layout_only_when_the_layout_comes_along() {
        use deckcraft_model::style::{Fill, PictureFill};
        let mut src = source_with_l2();
        let media = src.add_media("pic.png", "image/png", vec![1, 2, 3, 4]).expect("media id");
        if let Some(m) = src.masters.first_mut().map(Arc::make_mut)
            && let Some(l) = m.layouts.iter_mut().find(|l| l.name == "L2")
            && let Some(sh) = l.shapes.first_mut()
        {
            sh.fill = Some(Fill::Picture(PictureFill { media, ..Default::default() }));
        }
        let mut a = Session::with_new();
        a.edit(|doc, _| {
            *doc = src.clone();
            Ok(())
        })
        .expect("source deck");
        a.execute("edit.copy", &json!({"scope": "slides"})).expect("copy");
        // A destination that has the layout: the picture of the layout is not brought.
        let mut has = Session::with_new();
        has.edit(|doc, _| {
            add_layout(doc, "L2", &[(10, frame(60.0)), (11, frame(495.0))]);
            Ok(())
        })
        .expect("seed");
        let before = has.doc().expect("doc").doc.media.len();
        has.clipboard = a.clipboard.clone();
        has.execute("edit.paste", &json!({"scope": "slides"})).expect("paste");
        assert_eq!(has.doc().expect("doc").doc.media.len(), before, "no picture was added");
        // A destination without it: the layout and its picture come along.
        let mut lacks = Session::with_new();
        let before = lacks.doc().expect("doc").doc.media.len();
        lacks.clipboard = a.clipboard.clone();
        lacks.execute("edit.paste", &json!({"scope": "slides"})).expect("paste");
        assert_eq!(lacks.doc().expect("doc").doc.media.len(), before + 1);
        // One layout matched and one brought along: only the latter's picture comes.
        let other = src.add_media("other.png", "image/png", vec![5, 6, 7, 8]).expect("media id");
        let l3 = add_layout(&mut src, "L3", &[(20, frame(60.0))]);
        if let Some(m) = src.masters.first_mut().map(Arc::make_mut)
            && let Some(sh) = m.layouts.iter_mut().find(|l| l.id == l3).and_then(|l| l.shapes.first_mut())
        {
            sh.fill = Some(Fill::Picture(PictureFill { media: other, ..Default::default() }));
        }
        let mut second = src.slides.first().map(|s| s.as_ref().clone()).expect("slide");
        second.id = SlideId(src.alloc_id().expect("slide id"));
        second.layout = l3;
        second.shapes.clear();
        src.slides.push(Arc::new(second));
        let mut a = Session::with_new();
        a.edit(|doc, _| {
            *doc = src.clone();
            Ok(())
        })
        .expect("source deck");
        a.execute("slide.selectSlides", &json!({"indices": [0, 1]})).expect("select");
        a.execute("edit.copy", &json!({"scope": "slides"})).expect("copy");
        has.clipboard = a.clipboard.clone();
        let before = has.doc().expect("doc").doc.media.len();
        has.execute("edit.paste", &json!({"scope": "slides"})).expect("paste");
        let doc = &has.doc().expect("doc").doc;
        assert_eq!(doc.media.len(), before + 1);
        assert!(doc.media.iter().any(|m| m.data.as_slice() == [5, 6, 7, 8]), "the picture of L3");
    }

    /// Reused slides join the section of the slide they follow (the first section at the start),
    /// sections stay in slide order, and undo puts the sections back.
    #[test]
    fn reused_slides_join_the_section_of_the_slide_they_follow() {
        let mut src = Session::with_new();
        src.execute("slide.new", &json!({"title": "Reused"})).expect("new");
        let data = super::super::base64_encode(&crate::cmd::file::save_bytes(&src.doc().expect("doc").doc, "deckcraft").expect("save"));
        let deck = || {
            let mut s = Session::with_new();
            for t in ["B", "C"] {
                s.execute("slide.new", &json!({"title": t})).expect("new");
            }
            s.execute("section.add", &json!({"name": "Second", "at": 1})).expect("section");
            s.execute("section.add", &json!({"name": "Third", "at": 2})).expect("section");
            s
        };
        for (at, joins) in [(0, "Default Section"), (2, "Second"), (3, "Third")] {
            let mut s = deck();
            let before = s.doc().expect("doc").doc.sections.clone();
            let out = s.execute("slide.reuse", &json!({"data": data, "name": "src.deckcraft", "at": at})).expect("reuse");
            let new: Vec<SlideId> = serde_json::from_value(out["ids"].clone()).expect("ids");
            let doc = s.doc().expect("doc").doc.clone();
            for id in &new {
                let sec = doc.section_of(*id).and_then(|i| doc.sections.get(i)).map(|x| x.name.as_str());
                assert_eq!(sec, Some(joins), "at {at}: sections {:?}", doc.sections);
            }
            let order: Vec<_> = doc.sections.iter().flat_map(|x| x.slides.iter().copied()).collect();
            let slides: Vec<_> = doc.slides.iter().map(|x| x.id).collect();
            assert_eq!(order, slides, "at {at}: sections follow the slide order");
            s.execute("edit.undo", &json!({})).expect("undo");
            assert_eq!(s.doc().expect("doc").doc.sections, before, "at {at}: undo restores the sections");
        }
    }

    /// Slides reused after a slide that is in no section join none, so no section gains a slide
    /// from further down the deck.
    #[test]
    fn slides_reused_after_a_slide_in_no_section_join_none() {
        let src = Session::with_new();
        let data = super::super::base64_encode(&crate::cmd::file::save_bytes(&src.doc().expect("doc").doc, "deckcraft").expect("save"));
        let mut s = Session::with_new();
        for t in ["B", "C"] {
            s.execute("slide.new", &json!({"title": t})).expect("new");
        }
        s.execute("section.add", &json!({"name": "Second", "at": 1})).expect("section");
        s.edit(|doc, _| {
            let last = doc.slides.last().expect("slide").id;
            for sec in &mut doc.sections {
                sec.slides.retain(|x| *x != last);
            }
            Ok(json!({}))
        })
        .expect("edit");
        let before = s.doc().expect("doc").doc.sections.clone();
        let out = s.execute("slide.reuse", &json!({"data": data, "name": "src.deckcraft", "at": 3})).expect("reuse");
        assert!(out["slides"].as_u64().expect("count") > 0);
        assert_eq!(s.doc().expect("doc").doc.sections, before, "no section gains the copies");
    }

    /// A deck without sections gets none from reusing slides.
    #[test]
    fn reusing_into_a_deck_without_sections_adds_none() {
        let src = Session::with_new();
        let data = super::super::base64_encode(&crate::cmd::file::save_bytes(&src.doc().expect("doc").doc, "deckcraft").expect("save"));
        let mut s = Session::with_new();
        s.execute("slide.reuse", &json!({"data": data, "name": "src.deckcraft", "at": 1})).expect("reuse");
        let doc = &s.doc().expect("doc").doc;
        assert!(doc.slides.len() > 1);
        assert!(doc.sections.is_empty(), "sections {:?}", doc.sections);
    }
}
