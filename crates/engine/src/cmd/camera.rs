//! Camera objects (Camera Format tab): inserting a Cameo picture and the nine Camera Styles.
//!
//! A Cameo is an ordinary picture shape with [`deckcraft_model::Cameo`] set: its frame, fill,
//! outline, effects and crop are the picture's, so every picture command works on it unchanged.
//! Live capture and background effects are separate layers; this module owns the model-side object
//! and its drawing styles only.

use std::sync::Arc;

use deckcraft_color::Rgba;
use deckcraft_model::SchemeSlot;
use deckcraft_model::style::{Effects, Shadow};
use deckcraft_model::{ColorBase, ColorRef, Fill, Geom, Line, Shape};
use serde_json::{Value, json};

use super::edit::walk_mut;
use super::{CommandSpec, always, bad, bool_or, cmd, edit_shapes, has_doc, str_param, targets};
use crate::{Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "camera.style",
            "Camera Styles",
            ["Camera Format", "Camera Styles"],
            None,
            "{style: none|simpleFrameRectangle|centerShadowRectangle|softEdgeRectangle|simpleFrameCircle|centerShadowCircle|softEdgeCircle|centerShadowDiamond|centerShadowHexagon (see camera.styles), all?: bool, ids?}",
            has_cameo,
            style
        ),
        cmd!(
            "camera.applyToAll",
            "Apply to All Slides",
            ["Camera Format", "Camera Styles"],
            None,
            "{ids?} — copies the selected Cameo's shape, frame and effects onto every Cameo in the deck",
            has_cameo,
            apply_to_all
        ),
        cmd!(
            query "camera.styles",
            "Camera Style Gallery",
            ["Camera Format", "Camera Styles"],
            None,
            "{} → [{id, label}]",
            always,
            list_styles
        ),
    ]
}

/// One Camera Styles gallery entry: the shape, frame and effects it gives the cameo.
pub struct Style {
    pub id: &'static str,
    pub label: &'static str,
    /// Shape preset.
    pub preset: &'static str,
    /// Frame width in points; `None` for no frame.
    pub frame: Option<f64>,
    /// A centred outer shadow.
    pub shadow: bool,
    /// Soft-edge radius in points.
    pub soft_edge: Option<f64>,
}

/// The gallery, in PowerPoint's order.
pub const STYLES: [Style; 9] = [
    Style { id: "none", label: "No Style", preset: "", frame: None, shadow: false, soft_edge: None },
    Style { id: "simpleFrameRectangle", label: "Simple Frame Rectangle", preset: "rect", frame: Some(6.0), shadow: false, soft_edge: None },
    Style { id: "centerShadowRectangle", label: "Center Shadow Rectangle", preset: "rect", frame: None, shadow: true, soft_edge: None },
    Style { id: "softEdgeRectangle", label: "Soft Edge Rectangle", preset: "rect", frame: None, shadow: false, soft_edge: Some(10.0) },
    Style { id: "simpleFrameCircle", label: "Simple Frame Circle", preset: "ellipse", frame: Some(6.0), shadow: false, soft_edge: None },
    Style { id: "centerShadowCircle", label: "Center Shadow Circle", preset: "ellipse", frame: None, shadow: true, soft_edge: None },
    Style { id: "softEdgeCircle", label: "Soft Edge Circle", preset: "ellipse", frame: None, shadow: false, soft_edge: Some(12.0) },
    Style { id: "centerShadowDiamond", label: "Center Shadow Diamond", preset: "diamond", frame: None, shadow: true, soft_edge: None },
    Style { id: "centerShadowHexagon", label: "Center Shadow Hexagon", preset: "hexagon", frame: None, shadow: true, soft_edge: None },
];

/// The style with this id; `none` included.
pub fn look(id: &str) -> Option<&'static Style> {
    STYLES.iter().find(|s| s.id == id)
}

fn center_shadow() -> Shadow {
    Shadow {
        color: ColorRef::rgb(Rgba::BLACK).with(deckcraft_color::ColorTransform::Alpha(40000)),
        blur: 16.0,
        dist: 0.0,
        dir: 90.0,
        inner: false,
        sx: 1.0,
        sy: 1.0,
        kx: 0.0,
        ky: 0.0,
        align: "tl".into(),
        rotate_with_shape: false,
    }
}

/// Apply camera style `id` to `sh`. `none` clears the frame and effects but keeps the shape (the
/// user's Camera Shape choice), exactly as the gallery's first tile reads. `geometry` false
/// leaves a locked shape's Camera Shape alone while still applying the frame and effects;
/// returns whether a requested geometry change was refused.
pub fn apply(sh: &mut Shape, id: &str, geometry: bool) -> bool {
    // A quickStyle theme line would still supply width/dash over the camera frame; the camera
    // style controls the line explicitly, so detach that reference.
    if let Some(st) = sh.style.as_mut() {
        st.line_ref.0 = 0;
    }
    if id == "none" {
        // Explicit empty overrides: `None` lets the shape's `quickStyle` and its theme fill these
        // back in, while an explicit no-line / empty-effects wins over the style reference.
        sh.line = Some(Line::none());
        sh.effects = Some(Effects::default());
        return false;
    }
    let Some(st) = look(id) else { return false };
    let wanted = Geom::preset(st.preset);
    let refused = !geometry && sh.geom != wanted;
    if geometry {
        sh.geom = wanted;
    }
    sh.line = Some(match st.frame {
        Some(w) => Line::solid(ColorRef::rgb(Rgba::WHITE), w),
        None => Line::none(),
    });
    let fx = Effects { outer_shadow: st.shadow.then(center_shadow), soft_edge: st.soft_edge, ..Default::default() };
    // Store an explicit effect list even when empty, or a `quickStyle` reference could put theme
    // effects back onto a simple-frame preset.
    sh.effects = Some(fx);
    refused
}

/// The camera style `sh` currently matches, or `none` when it has no frame or effects. `None` when
/// a custom frame or effect was applied on top (Camera Border, Camera Effects).
/// The style read from the resolved slide context, so a style reference's theme outline/effects
/// are classified like the renderer paints them.
pub fn style_of_in(pres: &deckcraft_model::Presentation, slide: usize, sh: &Shape) -> Option<&'static str> {
    let Some(sl) = pres.slides.get(slide) else { return style_of(sh) };
    let Some(ctx) = deckcraft_model::resolve::Ctx::for_slide(pres, sl) else { return style_of(sh) };
    let (line, _) = deckcraft_model::resolve::line(&ctx, sh);
    let (effects, _) = deckcraft_model::resolve::effects(&ctx, sh);
    style_from(sh, Some(&line), effects.as_ref())
}

/// The style `sh` currently matches, from already-resolved frame and effects.
fn style_from(sh: &Shape, line: Option<&Line>, effects: Option<&Effects>) -> Option<&'static str> {
    let no_line = line.is_none_or(|l| matches!(l.fill, None | Some(Fill::None)));
    let no_effects = effects.is_none_or(|e| *e == Effects::default());
    if no_line && no_effects {
        return Some("none");
    }
    let preset = sh.geom.preset_name()?;
    STYLES
        .iter()
        .find(|st| {
            if st.id == "none" || st.preset != preset {
                return false;
            }
            let line_ok = match st.frame {
                Some(w) => line.is_some_and(|l| {
                    matches!(&l.fill, Some(Fill::Solid { color }) if color == &ColorRef::rgb(Rgba::WHITE))
                        && l.width.is_some_and(|v| (v - w).abs() < 0.01)
                        && l.dash.as_ref().is_none_or(|d| matches!(d, deckcraft_model::style::Dash::Preset { name } if name == "solid"))
                }),
                None => no_line,
            };
            let want = Effects { outer_shadow: st.shadow.then(center_shadow), soft_edge: st.soft_edge, ..Default::default() };
            line_ok && effects.is_none_or(|e| *e == want) && (effects.is_some() || want == Effects::default())
        })
        .map(|s| s.id)
}

/// The style from the shape's own fields, for callers without a slide context.
pub fn style_of(sh: &Shape) -> Option<&'static str> {
    style_from(sh, sh.line.as_ref(), sh.effects.as_ref())
}

fn list_styles(_s: &mut Session, _p: &Value) -> Result<Value> {
    Ok(STYLES.iter().map(|s| json!({"id": s.id, "label": s.label})).collect())
}

fn style(s: &mut Session, p: &Value) -> Result<Value> {
    let id = str_param(p, "style").ok_or_else(|| bad("camera.style", "missing `style`"))?.to_string();
    if id != "none" && look(&id).is_none() {
        return Err(bad("camera.style", format!("unknown style `{id}`; see camera.styles")));
    }
    if bool_or(p, "all", false) {
        let mut refused = Vec::new();
        s.edit(|doc, _| {
            for slide in &mut doc.slides {
                walk_mut(&mut Arc::make_mut(slide).shapes, &mut |sh| {
                    if sh.is_cameo() && apply(sh, &id, !sh.locked) {
                        refused.push(sh.id.0);
                    }
                });
            }
            Ok(())
        })?;
        return Ok(json!({"style": id, "all": true, "geometryRefused": refused}));
    }
    let mut ids = targets(s, p)?;
    if ids.is_empty() {
        return Err(bad("camera.style", "nothing selected"));
    }
    // The Camera Format tab stays enabled for a mixed selection: without an explicit target, style
    // the Cameos in it and leave the ordinary shapes alone. An explicit `id`/`ids` is the caller's
    // choice and is checked as given.
    let explicit = p.get("ids").is_some() || p.get("id").is_some();
    if !explicit {
        let doc = s.doc()?;
        ids.retain(|id| doc.shape(*id).is_some_and(Shape::is_cameo));
    }
    if ids.is_empty() {
        return Err(bad("camera.style", "select a Cameo"));
    }
    {
        let doc = s.doc()?;
        if !ids.iter().all(|id| doc.shape(*id).is_some_and(Shape::is_cameo)) {
            return Err(bad("camera.style", "select a Cameo"));
        }
    }
    // The edit itself must address those ids, or it would style the whole selection again.
    let mut params = p.clone();
    if params.get("ids").is_none() {
        params["ids"] = json!(ids.iter().map(|id| id.0).collect::<Vec<_>>());
    }
    let mut refused = Vec::new();
    edit_shapes(s, &params, "camera.style", |sh| {
        if apply(sh, &id, !sh.locked) {
            refused.push(sh.id.0);
        }
        Ok(())
    })?;
    Ok(json!({"style": id, "geometryRefused": refused}))
}

/// Replace a style-matrix placeholder colour (`phClr`) with the colour its style reference
/// supplied, keeping the reference's transforms; other theme references stay references.
fn substitute_ph(color: &mut ColorRef, ph: Option<Rgba>) {
    if let Some(ph) = ph
        && matches!(color.base, ColorBase::Scheme { slot: SchemeSlot::PhClr })
    {
        color.base = ColorBase::Rgb { rgb: ph };
    }
}

fn substitute_fill(fill: &mut Fill, ph: Option<Rgba>) {
    match fill {
        Fill::Solid { color } => substitute_ph(color, ph),
        Fill::Gradient(g) => {
            for stop in &mut g.stops {
                substitute_ph(&mut stop.color, ph);
            }
        }
        _ => {}
    }
}

fn substitute_effects(effects: &mut Effects, ph: Option<Rgba>) {
    for shadow in [effects.outer_shadow.as_mut(), effects.inner_shadow.as_mut()].into_iter().flatten() {
        substitute_ph(&mut shadow.color, ph);
    }
    if let Some(glow) = &mut effects.glow {
        substitute_ph(&mut glow.color, ph);
    }
    if let Some(overlay) = &mut effects.fill_overlay {
        substitute_fill(&mut overlay.fill, ph);
    }
}

/// Copy `from`'s frame and effects onto `to`; `geometry` false leaves a locked target's Camera
/// Shape alone. Returns whether a geometry change was refused.
fn copy_format(from: &Shape, line: &Line, effects: Option<&Effects>, to: &mut Shape, geometry: bool) -> bool {
    let wanted = from.geom.clone();
    let refused = !geometry && to.geom != wanted;
    if geometry {
        to.geom = wanted;
    }
    if let Some(st) = to.style.as_mut() {
        st.line_ref.0 = 0;
    }
    // Only a source whose resolved line is genuinely unset suppresses the target's own line; an
    // outline inherited from its placeholder is preserved.
    let unframed = from.line.is_none() && from.style.is_none() && line.width.is_none() && line.fill.is_none();
    to.line = Some(if unframed { Line::none() } else { line.clone() });
    // An explicit empty effect list keeps the target's own style reference from adding a shadow.
    to.effects = Some(effects.cloned().unwrap_or_default());
    refused
}

fn apply_to_all(s: &mut Session, p: &Value) -> Result<Value> {
    let mut ids = targets(s, p)?;
    // A mixed selection keeps the tab: without an explicit target the Cameos in it are the source.
    if p.get("ids").is_none() && p.get("id").is_none() {
        let doc = s.doc()?;
        ids.retain(|id| doc.shape(*id).is_some_and(Shape::is_cameo));
    }
    let source = {
        let doc = s.doc()?;
        let id = *ids.first().ok_or_else(|| bad("camera.applyToAll", "nothing selected"))?;
        // Resolve the id in the current slide (`targets` came from it): ids repeat across slides,
        // as the PPTX import numbers each slide afresh.
        doc.shape(id).filter(|sh| sh.is_cameo()).cloned().ok_or_else(|| bad("camera.applyToAll", "select a Cameo"))?
    };
    // Resolve the source in its own slide context first: a theme-derived outline is not in
    // `source.line`, and a target with its own style reference would otherwise keep a different
    // frame or an inherited shadow.
    let resolved = {
        let doc = s.doc()?;
        // Resolve in the source's own editing context: the source Cameo can live in a layout or
        // master whose theme differs from the current slide's master.
        let ctx = super::text::ctx_for(&doc.doc, &doc.selection).ok_or_else(|| bad("camera.applyToAll", "no master"))?;
        let (mut line, line_ph) = deckcraft_model::resolve::line(&ctx, &source);
        if let Some(fill) = &mut line.fill {
            substitute_fill(fill, line_ph);
        }
        let (mut effects, effects_ph) = deckcraft_model::resolve::effects(&ctx, &source);
        if let Some(effects) = &mut effects {
            substitute_effects(effects, effects_ph);
        }
        (line, effects)
    };
    let mut refused = Vec::new();
    let styled = s.edit(|doc, _| {
        let mut styled = 0usize;
        for slide in &mut doc.slides {
            let slide = Arc::make_mut(slide);
            let mut existing = Vec::new();
            deckcraft_model::walk(&slide.shapes, &mut |sh, _| {
                if sh.is_cameo() {
                    existing.push(sh.id);
                }
            });
            for id in existing {
                if let Some(sh) = slide.shape_mut(id) {
                    if copy_format(&source, &resolved.0, resolved.1.as_ref(), sh, !sh.locked) {
                        refused.push(id.0);
                    }
                    styled += 1;
                }
            }
        }
        Ok(styled)
    })?;
    Ok(json!({"styled": styled, "geometryRefused": refused}))
}

/// Enabled state of the Camera Styles commands: a Cameo must be selected.
pub fn has_cameo(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    let doc = s.active().ok_or_else(|| "no presentation open".to_string())?;
    let shapes = doc.selected_shapes();
    if shapes.is_empty() {
        // The shared sentinel: the engine lets a call with explicit `ids` through even when
        // nothing is selected.
        return Err(super::NOTHING_SELECTED.to_string());
    }
    // The Camera Format tab stays up for a mixed selection; each command names the Cameos it
    // changes, so one Cameo in the selection is enough here.
    // A non-Cameo selection still allows explicit `ids`: report the shared sentinel, not a hard
    // failure, so the engine's explicit-target exemption can pass.
    if shapes.iter().any(|sh| sh.is_cameo()) { Ok(()) } else { Err(super::NOTHING_SELECTED.to_string()) }
}

/// Enabled state of `cameo.preview`: a Cameo is selected, or a preview is running — a preview can
/// always be stopped, even after its Cameo was deselected or deleted.
pub fn has_cameo_or_preview(s: &Session) -> std::result::Result<(), String> {
    // Only an open (or opening) preview counts: Denied, Lost, Busy and Unsupported are errors,
    // and a toggle in those states would just ask the camera to start again.
    if s.camera_status.is_on() {
        return Ok(());
    }
    // The selection exemption (`NOTHING_SELECTED`) means "no explicit `ids`", not "a preview
    // may start with nothing selected": report it distinctly so the toggle stays disabled.
    has_cameo(s).map_err(|e| if e == super::NOTHING_SELECTED { "no Cameo selected".into() } else { e })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Effects, Line};
    use crate::Session;

    fn cameo_shapes(s: &Session) -> Vec<deckcraft_model::Shape> {
        s.doc()
            .expect("doc")
            .doc
            .slides
            .iter()
            .flat_map(|sl| {
                let mut v = vec![];
                deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
                    if sh.is_cameo() {
                        v.push(sh.clone());
                    }
                });
                v
            })
            .collect()
    }

    fn cameo_count(s: &Session) -> usize {
        cameo_shapes(s).len()
    }

    #[test]
    fn insert_cameo_adds_a_round_bottom_right_picture() {
        let mut s = Session::with_new();
        let r = s.execute("insert.cameo", &json!({})).expect("insert");
        let id = deckcraft_model::ShapeId(r["id"].as_u64().expect("id") as u32);
        let doc = s.doc().expect("doc");
        let sh = doc.doc.slides[0].shape(id).expect("shape");
        // The number follows the shapes already on the slide, so only the prefix is fixed here.
        assert!(sh.name.starts_with("Camera "), "a Cameo gets a Camera name, got {:?}", sh.name);
        assert!(sh.is_cameo());
        assert_eq!(sh.geom.preset_name(), Some("ellipse"));
        let x = sh.xfrm.expect("xfrm");
        assert!((x.w - 162.0).abs() < 1e-9 && (x.h - 162.0).abs() < 1e-9);
        let size = doc.doc.slide_size;
        assert!((x.x - (size.width - 162.0 - 6.5)).abs() < 1e-9);
        let media = match &sh.kind {
            deckcraft_model::ShapeKind::Picture { fill } => fill.media,
            _ => panic!("picture"),
        };
        assert_eq!(doc.doc.media(media).map(|m| m.content_type.as_str()), Some("image/svg+xml"));
    }

    #[test]
    fn insert_cameo_is_undoable() {
        let mut s = Session::with_new();
        s.execute("insert.cameo", &json!({})).expect("insert");
        assert_eq!(cameo_count(&s), 1);
        s.execute("edit.undo", &json!({})).expect("undo");
        assert_eq!(cameo_count(&s), 0);
        s.execute("edit.redo", &json!({})).expect("redo");
        assert_eq!(cameo_count(&s), 1);
    }

    #[test]
    fn insert_cameo_all_adds_one_to_every_slide() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({})).expect("slide");
        s.execute("slide.new", &json!({})).expect("slide");
        let r = s.execute("insert.cameo", &json!({"all": true})).expect("insert");
        assert_eq!(r["ids"].as_array().map(Vec::len), Some(3));
        let doc = s.doc().expect("doc");
        for slide in &doc.doc.slides {
            let mut n = 0;
            deckcraft_model::walk(&slide.shapes, &mut |sh, _| {
                if sh.is_cameo() {
                    n += 1;
                }
            });
            assert_eq!(n, 1);
        }
    }

    #[test]
    fn insert_cameo_targets_the_named_slide_and_rect() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({})).expect("slide");
        let r = s.execute("insert.cameo", &json!({"slide": 1, "rect": [10, 20, 60, 60]})).expect("insert");
        assert_eq!(r["slide"], 1);
        let doc = s.doc().expect("doc");
        assert_eq!(doc.selection.slide, 1);
        let sh = doc.doc.slides[1].shape(deckcraft_model::ShapeId(r["id"].as_u64().expect("id") as u32)).expect("shape");
        assert_eq!(sh.xfrm, Some(deckcraft_geom::Xfrm::new(10.0, 20.0, 60.0, 60.0)));
    }

    #[test]
    fn styles_set_shape_frame_and_effects() {
        let mut s = Session::with_new();
        s.execute("insert.cameo", &json!({})).expect("insert");
        for st in &super::STYLES {
            s.execute("camera.style", &json!({"style": st.id})).expect("style");
            let sh = &cameo_shapes(&s)[0];
            if st.id != "none" {
                assert_eq!(sh.geom.preset_name(), Some(st.preset), "{}", st.id);
                assert_eq!(sh.line.as_ref().and_then(|l| l.width), st.frame, "{}", st.id);
                assert_eq!(sh.effects.as_ref().and_then(|e| e.soft_edge), st.soft_edge, "{}", st.id);
                assert_eq!(sh.effects.as_ref().and_then(|e| e.outer_shadow.as_ref()).is_some(), st.shadow, "{}", st.id);
            }
            assert_eq!(super::style_of(sh), Some(st.id), "{}", st.id);
        }
    }

    /// The Camera Format tab stays usable when a Cameo shares the selection with an ordinary
    /// shape; the commands address the Cameo ids, so the other shape is untouched. Calls with no
    /// `ids` narrow the selection the same way.
    #[test]
    fn a_mixed_selection_styles_only_the_cameo() {
        let mut s = Session::with_new();
        let cam = s.execute("insert.cameo", &json!({})).expect("cameo")["id"].as_u64().expect("id") as u32;
        let rect = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 40, 40]})).expect("rect")["id"].as_u64().expect("id") as u32;
        s.execute("selection.select", &json!({"ids": [rect, cam]})).expect("select");
        assert!(super::has_cameo(&s).is_ok(), "the tab's tools stay available");
        // No `ids`: the command narrows the mixed selection to its Cameo itself.
        s.execute("camera.style", &json!({"style": "centerShadowCircle"})).expect("style");
        let doc = s.doc().expect("doc");
        let cameo = doc.shapes().iter().find(|sh| sh.id.0 == cam).expect("cameo");
        assert_eq!(super::style_of(cameo), Some("centerShadowCircle"));
        let plain = doc.shapes().iter().find(|sh| sh.id.0 == rect).expect("rect");
        assert_ne!(super::style_of(plain), Some("centerShadowCircle"), "the ordinary shape keeps its own outline and effects");
    }

    #[test]
    fn apply_to_all_slides_copies_formatting_to_every_cameo_only() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({})).expect("slide");
        s.execute("insert.cameo", &json!({"all": true})).expect("insert");
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 40, 40]})).expect("shape");
        // Style one Cameo, then copy its formatting to all of them.
        let slide = s.doc().expect("doc").selection.slide;
        let cameo = s.doc().expect("doc").doc.slides[slide].shapes.iter().find(|sh| sh.is_cameo()).expect("cameo").id.0;
        s.execute("selection.select", &json!({"ids": [cameo]})).expect("select");
        s.execute("camera.style", &json!({"style": "centerShadowCircle"})).expect("style");
        let r = s.execute("camera.applyToAll", &json!({})).expect("apply");
        assert_eq!(r["styled"], 2);
        for sh in cameo_shapes(&s) {
            assert_eq!(sh.geom.preset_name(), Some("ellipse"));
            assert!(sh.effects.as_ref().and_then(|e| e.outer_shadow.as_ref()).is_some());
        }
        let doc = s.doc().expect("doc");
        let plain = doc.doc.slides[1].shapes.iter().find(|sh| sh.name.starts_with("Rectangle")).expect("rectangle");
        assert_ne!(plain.geom.preset_name(), Some("ellipse"));
    }

    /// A `quickStyle` outline is theme-derived: `applyToAll` must copy it resolved, or the target
    /// (which has no matching style reference) silently keeps no outline.
    #[test]
    fn apply_to_all_copies_a_theme_derived_frame() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({})).expect("slide");
        s.execute("insert.cameo", &json!({"all": true})).expect("cameo");
        let slide = s.doc().expect("doc").selection.slide;
        let id = s.doc().expect("doc").doc.slides[slide].shapes.iter().find(|sh| sh.is_cameo()).expect("cameo on the current slide").id.0;
        s.execute("selection.select", &json!({"ids": [id]})).expect("select");
        s.execute("shape.quickStyle", &json!({"index": 1})).expect("quick style");
        s.execute("camera.applyToAll", &json!({})).expect("apply");
        for sh in cameo_shapes(&s) {
            assert!(sh.line.as_ref().is_some_and(|l| l.fill.is_some()), "the theme outline is explicit on every Cameo: {:?}", sh.line);
            assert!(sh.effects.is_some(), "effects are explicit so a target style cannot add one");
        }
    }

    #[test]
    fn style_rejects_an_unknown_name_and_a_non_cameo() {
        let mut s = Session::with_new();
        s.execute("insert.cameo", &json!({})).expect("insert");
        assert!(s.execute("camera.style", &json!({"style": "nope"})).is_err());
        s.execute("shape.insert", &json!({"preset": "rect"})).expect("shape");
        assert!(s.execute("camera.style", &json!({"style": "none"})).is_err());
    }

    #[test]
    fn a_cameo_keeps_its_picture_media_across_styles() {
        let mut s = Session::with_new();
        s.execute("insert.cameo", &json!({})).expect("insert");
        let before = cameo_shapes(&s)[0].kind.clone();
        s.execute("camera.style", &json!({"style": "softEdgeCircle"})).expect("style");
        assert_eq!(cameo_shapes(&s)[0].kind, before);
    }

    #[test]
    fn apply_to_all_is_one_undo_step_that_restores_every_cameo() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({})).expect("slide");
        s.execute("insert.cameo", &json!({"all": true})).expect("insert");
        s.execute("camera.style", &json!({"style": "centerShadowHexagon"})).expect("style");
        // `before` is the state applyToAll starts from: styling the selection is its own undo step.
        let before: Vec<Option<&'static str>> = cameo_shapes(&s).iter().map(super::style_of).collect();
        s.execute("camera.applyToAll", &json!({})).expect("apply");
        assert!(cameo_shapes(&s).iter().all(|sh| super::style_of(sh) == Some("centerShadowHexagon")));
        s.execute("edit.undo", &json!({})).expect("undo");
        let after: Vec<Option<&'static str>> = cameo_shapes(&s).iter().map(super::style_of).collect();
        assert_eq!(after, before, "one undo restores the formatting of every cameo");
        s.execute("edit.redo", &json!({})).expect("redo");
        assert!(cameo_shapes(&s).iter().all(|sh| super::style_of(sh) == Some("centerShadowHexagon")));
    }

    #[test]
    fn no_style_clears_frame_and_effects_but_keeps_the_camera_shape() {
        let mut s = Session::with_new();
        s.execute("insert.cameo", &json!({})).expect("insert");
        s.execute("camera.style", &json!({"style": "centerShadowDiamond"})).expect("style");
        s.execute("camera.style", &json!({"style": "none"})).expect("none");
        let sh = &cameo_shapes(&s)[0];
        assert_eq!(sh.geom.preset_name(), Some("diamond"), "No Style keeps the user's Camera Shape");
        assert_eq!(sh.line, Some(Line::none()), "an explicit no-line overrides the style reference");
        assert_eq!(sh.effects, Some(Effects::default()), "an explicit empty effect list overrides the style reference");
        assert_eq!(super::style_of(sh), Some("none"));
    }

    #[test]
    fn camera_style_values_survive_a_pptx_round_trip() {
        let mut s = Session::with_new();
        s.execute("insert.cameo", &json!({})).expect("insert");
        s.execute("camera.style", &json!({"style": "centerShadowHexagon"})).expect("style");
        let bytes = deckcraft_pptx::export(&s.doc().expect("doc").doc).expect("export");
        let back = deckcraft_pptx::import(&bytes).expect("import");
        let mut found = None;
        deckcraft_model::walk(&back.slides[0].shapes, &mut |sh, _| {
            if sh.is_cameo() {
                found = Some(sh.clone());
            }
        });
        let sh = found.expect("cameo after import");
        assert!(sh.is_cameo());
        assert_eq!(sh.geom.preset_name(), Some("hexagon"));
        assert!(sh.effects.as_ref().and_then(|e| e.outer_shadow.as_ref()).is_some(), "the centre shadow is written as a:outerShdw");
        assert_eq!(super::style_of(&sh), Some("centerShadowHexagon"), "the gallery still reads the same preset");
        // A second save must not drift: the style is formatting, not an id.
        let again = deckcraft_pptx::import(&deckcraft_pptx::export(&back).expect("export again")).expect("import again");
        let mut second = None;
        deckcraft_model::walk(&again.slides[0].shapes, &mut |sh, _| {
            if sh.is_cameo() {
                second = Some(sh.clone());
            }
        });
        let sh = second.expect("cameo after second import");
        assert_eq!(sh.geom, deckcraft_model::Geom::preset("hexagon"));
        assert_eq!(super::style_of(&sh), Some("centerShadowHexagon"));
    }

    /// `applyToAll` resolves the source Cameo's theme-derived frame in the source's own editing
    /// context: a Cameo in a second master must not take the current slide's master's width.
    #[test]
    fn apply_to_all_resolves_the_source_in_its_own_master() {
        use deckcraft_model::{LayoutId, MasterId};
        use std::sync::Arc;
        let mut s = Session::with_new();
        s.execute("slide.layout", &json!({"layout": "blank"})).expect("blank layout");
        let cameo = s.execute("insert.cameo", &json!({})).expect("cameo")["id"].as_u64().expect("id");
        let master_cameo = s
            .edit(|doc, _| {
                let mut m = (*doc.masters[0]).clone();
                m.id = MasterId(doc.alloc_id().expect("master id"));
                for l in &mut m.layouts {
                    l.id = LayoutId(doc.alloc_id().expect("layout id"));
                }
                for line in &mut m.theme.format.lines {
                    line.width = Some(7.0);
                }
                let m0 = Arc::make_mut(&mut doc.masters[0]);
                for line in &mut m0.theme.format.lines {
                    line.width = Some(3.0);
                }
                let mut sh = deckcraft_model::find_shape(&doc.slides[0].shapes, deckcraft_model::ShapeId(cameo as u32)).expect("slide cameo").clone();
                sh.id = deckcraft_model::ShapeId(doc.alloc_id().expect("shape id"));
                let id = sh.id;
                m.shapes.push(sh);
                doc.masters.push(Arc::new(m));
                Ok(id)
            })
            .expect("second master");
        s.execute("view.slideMaster", &json!({"master": 1})).expect("master view");
        s.execute("edit.select", &json!({"ids": [master_cameo.0]})).expect("select source cameo");
        s.execute("shape.quickStyle", &json!({"index": 1})).expect("theme-derived outline");
        s.execute("camera.applyToAll", &json!({})).expect("apply to all");
        let styled = cameo_shapes(&s).into_iter().find(|sh| sh.id.0 == cameo as u32).expect("slide cameo");
        assert_eq!(
            styled.line.as_ref().and_then(|l| l.width),
            Some(7.0),
            "the source master's frame width is copied, not the current slide's master's"
        );
    }

    /// #1836 review: the preview toggle reports an empty selection distinctly, so the UI
    /// keeps it disabled; the other Cameo commands keep the shared exemption.
    #[test]
    fn preview_toggle_reports_an_empty_selection_distinctly() {
        use super::super::NOTHING_SELECTED;
        // A fresh deck selects nothing: the shared exemption fires for the other commands.
        let s = Session::with_new();
        assert_eq!(super::has_cameo(&s).unwrap_err(), NOTHING_SELECTED, "the shared exemption stays for the other commands");
        assert_eq!(super::has_cameo_or_preview(&s).unwrap_err(), "no Cameo selected", "the preview toggle stays disabled");
    }

    /// A locked Cameo keeps its Camera Shape when a style or Apply to All would reshape it, while
    /// the frame and effects — formatting, which locks permit — still apply. The refused
    /// geometry change is reported.
    #[test]
    fn locked_cameos_keep_their_geometry_when_styled() {
        let mut s = Session::with_new();
        s.execute("insert.cameo", &json!({})).expect("cameo A");
        s.execute("insert.cameo", &json!({})).expect("cameo B");
        let ids: Vec<u32> = cameo_shapes(&s).iter().map(|sh| sh.id.0).collect();
        assert_eq!(ids.len(), 2, "both Cameos are on the current slide");
        // Give both Cameos a rectangular shape, lock the second, then ask for a circle.
        s.execute("selection.select", &json!({"ids": ids})).expect("select");
        s.execute("camera.style", &json!({"style": "simpleFrameRectangle"})).expect("rectangle");
        s.execute("shape.lock", &json!({"id": ids[1], "locked": true})).expect("lock");
        s.execute("selection.select", &json!({"ids": [ids[1]]})).expect("select locked");
        let r = s.execute("camera.style", &json!({"style": "centerShadowCircle"})).expect("style locked");
        assert_eq!(r["geometryRefused"], json!([ids[1]]), "the locked geometry change is reported");
        let locked = &cameo_shapes(&s)[1];
        assert_eq!(locked.geom.preset_name(), Some("rect"), "the locked Cameo keeps its Camera Shape");
        assert!(locked.effects.as_ref().and_then(|e| e.outer_shadow.as_ref()).is_some(), "its permitted effect still applies");
        // Make the unlocked Cameo circular, then Apply to All copies its frame and effects from
        // that source but cannot reshape the locked target either.
        s.execute("selection.select", &json!({"ids": [ids[0]]})).expect("select source");
        s.execute("camera.style", &json!({"style": "simpleFrameCircle"})).expect("circle source");
        let r = s.execute("camera.applyToAll", &json!({})).expect("apply");
        assert_eq!(r["styled"], 2);
        assert_eq!(r["geometryRefused"], json!([ids[1]]), "the locked target's geometry change is reported");
        let shapes = cameo_shapes(&s);
        assert_eq!(shapes[0].geom.preset_name(), Some("ellipse"));
        assert_eq!(shapes[1].geom.preset_name(), Some("rect"), "the locked target keeps its geometry");
        assert_eq!(super::style_of(&shapes[1]), Some("simpleFrameRectangle"), "the copied frame is read against the geometry the lock kept");
        // A locked Cameo's `all` style call reports it too and leaves the unlocked one reshaped.
        let r = s.execute("camera.style", &json!({"style": "centerShadowCircle", "all": true})).expect("all");
        assert_eq!(r["geometryRefused"], json!([ids[1]]));
        let shapes = cameo_shapes(&s);
        assert_eq!(shapes[0].geom.preset_name(), Some("ellipse"));
        assert_eq!(shapes[1].geom.preset_name(), Some("rect"));
        assert!(shapes[0].effects.as_ref().and_then(|e| e.outer_shadow.as_ref()).is_some());
        assert!(shapes[1].effects.as_ref().and_then(|e| e.outer_shadow.as_ref()).is_some(), "the locked Cameo still takes the effect");
    }
}
