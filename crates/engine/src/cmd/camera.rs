//! Camera objects (Camera Format tab): inserting a Cameo picture and the nine Camera Styles.
//!
//! A Cameo is an ordinary picture shape with [`deckcraft_model::Cameo`] set: its frame, fill,
//! outline, effects and crop are the picture's, so every picture command works on it unchanged.
//! Live capture and background effects are separate layers; this module owns the model-side object
//! and its drawing styles only.

use std::collections::HashMap;
use std::sync::Arc;

use deckcraft_color::Rgba;
use deckcraft_geom::Xfrm;
use deckcraft_model::style::{Effects, PictureFill, Shadow};
use deckcraft_model::{Cameo, ColorBase, ColorRef, Fill, Geom, Line, SchemeSlot, Shape, ShapeId, ShapeKind};
use serde_json::{Value, json};

use super::edit::walk_mut;
use super::insert::first_free_name;
use super::{CommandSpec, NO_ID_SPACE, always, bad, bool_or, cmd, edit_shapes, has_doc, has_slide, opt_usize_param, rect_param, str_param, targets};
use crate::{Result, Session};

/// Default side of an inserted cameo: 2.25 in.
pub const DEFAULT_SIZE: f64 = 162.0;
/// Gap between the cameo and the slide's right and bottom edges.
pub const DEFAULT_MARGIN: f64 = 6.5;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("insert.cameo", "Cameo", ["Insert", "Images"], None, "{slide?: index, all?: bool, rect?: [x,y,w,h] pt}", has_slide, insert_cameo),
        cmd!(
            "camera.style",
            "Camera Styles",
            ["Camera Format", "Camera Styles"],
            None,
            "{style: none|simpleFrameRectangle|centerShadowRectangle|softEdgeRectangle|simpleFrameCircle|centerShadowCircle|softEdgeCircle|centerShadowDiamond|centerShadowHexagon (see camera.styles), all?: bool, ids?}",
            has_cameo,
            style
        ),
        // Not journaled: the clip arrives as base64 and would sit in the session journal for the
        // whole run. Nothing replays journal entries to rebuild a document; undo keeps the edit,
        // and the engine's own recorder commits through `commit_recorded` without base64.
        CommandSpec {
            id: "show.cameo",
            label: "Record Cameo",
            menu: &["Slide Show", "Record"],
            shortcut: None,
            params: "{slide?: index, data: base64 MP4, name?: string, durationMs?: number, rect?: [x,y,w,h] pt, staged?: bool (engine recorder: the clip handed over with Session::stage_cameo)} → {slide, id, media, poster, durationMs, width, height}. \
                     `data` is a base64 MP4 (or QuickTime) with a video track, at most 64 MB; `path` is not accepted. \
                     `durationMs` may shorten the playback timing but is clamped to the clip's probed length and to 10 minutes. \
                     The poster is the first frame, or a PNG camera placeholder when no frame decodes. \
                     The slide's existing Cameo is replaced (keeping its placement, crop and camera background), otherwise a Cameo is created. \
                     Adds media up to the 512 MB total the deck may hold. One undo step. Not journaled: media is kept in the document, not the journal.",
            enabled: has_slide,
            run: record_cameo,
            journal: false,
            undoable: true,
        },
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
/// user's Camera Shape choice), exactly as the gallery's first tile reads.
pub fn apply(sh: &mut Shape, id: &str) -> bool {
    if id == "none" {
        sh.line = Some(Line::none());
        sh.effects = Some(Effects::default());
        return true;
    }
    let Some(st) = look(id) else { return false };
    sh.geom = Geom::preset(st.preset);
    sh.line = Some(match st.frame {
        Some(w) => Line::solid(ColorRef::rgb(Rgba::WHITE), w),
        None => Line::none(),
    });
    if st.frame.is_some()
        && let Some(style) = sh.style.as_mut()
    {
        // The preset's frame is solid: a theme line reference would inherit its dash (and other
        // outline attributes) over the explicit white solid line.
        style.line_ref.0 = 0;
    }
    let fx = Effects { outer_shadow: st.shadow.then(center_shadow), soft_edge: st.soft_edge, ..Default::default() };
    sh.effects = Some(fx);
    true
}

/// The camera style `sh` currently matches, or `none` when it has no frame or effects. `None` when
/// a custom frame or effect was applied on top (Camera Border, Camera Effects).
pub fn style_of(sh: &Shape) -> Option<&'static str> {
    let no_line = match &sh.line {
        Some(l) => matches!(l.fill, None | Some(Fill::None)),
        None => sh.style.as_ref().is_none_or(|st| st.line_ref.0 == 0),
    };
    let no_effects = match &sh.effects {
        Some(e) => *e == Effects::default(),
        None => sh.style.as_ref().is_none_or(|st| st.effect_ref.0 == 0),
    };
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
                Some(w) => sh.line.as_ref().is_some_and(|l| {
                    matches!(&l.fill, Some(Fill::Solid { color }) if color == &ColorRef::rgb(Rgba::WHITE))
                        && l.width.is_some_and(|v| (v - w).abs() < 0.01)
                        && l.dash.is_none()
                }),
                None => no_line,
            };
            let want = Effects { outer_shadow: st.shadow.then(center_shadow), soft_edge: st.soft_edge, ..Default::default() };
            line_ok && sh.effects.as_ref().is_none_or(|e| *e == want) && (sh.effects.is_some() || want == Effects::default())
        })
        .map(|s| s.id)
}

fn list_styles(_s: &mut Session, _p: &Value) -> Result<Value> {
    Ok(STYLES.iter().map(|s| json!({"id": s.id, "label": s.label})).collect())
}

/// Our own cameo placeholder: a camera body and lens drawn as an SVG, no vendor artwork. It is
/// embedded as the picture's image, so PowerPoint shows it and the capture layer can swap it for
/// the live feed.
pub const PLACEHOLDER_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="320" viewBox="0 0 320 320">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#33404f"/>
      <stop offset="1" stop-color="#141a22"/>
    </linearGradient>
  </defs>
  <rect width="320" height="320" rx="36" fill="url(#bg)"/>
  <path d="M104 112h36l14-22h44l14 22h32a18 18 0 0 1 18 18v92a18 18 0 0 1-18 18H104a18 18 0 0 1-18-18v-92a18 18 0 0 1 18-18Z"
        fill="none" stroke="#e8eef7" stroke-width="11" stroke-linejoin="round"/>
  <circle cx="160" cy="176" r="40" fill="#0d1218" stroke="#e8eef7" stroke-width="11"/>
  <circle cx="160" cy="176" r="17" fill="#8fd3ff"/>
  <circle cx="244" cy="128" r="6" fill="#8fd3ff"/>
</svg>"##;

/// Bottom-right default box for a slide.
pub(super) fn default_rect(size: deckcraft_geom::Size) -> Xfrm {
    let w = DEFAULT_SIZE.min(size.width.max(0.0));
    let h = DEFAULT_SIZE.min(size.height.max(0.0));
    Xfrm::new((size.width - w - DEFAULT_MARGIN).max(0.0), (size.height - h - DEFAULT_MARGIN).max(0.0), w, h)
}

fn cameo(id: ShapeId, name: String, xfrm: Xfrm, media: deckcraft_model::MediaId) -> Shape {
    Shape {
        id,
        name,
        xfrm: Some(xfrm),
        kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
        geom: Geom::preset("ellipse"),
        cameo: Some(Cameo::live()),
        descr: "Camera preview".into(),
        ..Default::default()
    }
}

/// Names and shape count of one slide, for `Camera N`.
fn slide_names(shapes: &[Shape]) -> (std::collections::HashSet<String>, usize) {
    let mut names = std::collections::HashSet::new();
    let mut count = 0;
    deckcraft_model::walk(shapes, &mut |sh, _| {
        names.insert(sh.name.clone());
        count += 1;
    });
    (names, count)
}

fn insert_cameo(s: &mut Session, p: &Value) -> Result<Value> {
    let all = bool_or(p, "all", false);
    let wanted = opt_usize_param(p, "slide", "insert.cameo")?;
    let rect = rect_param(p, "rect");
    if rect.is_some_and(|r| r.w < 1.0 || r.h < 1.0) {
        return Err(bad("insert.cameo", "rect needs a positive width and height"));
    }
    let (target, ids, id) = s.edit(|doc, sel| {
        if wanted.is_none() && !all && sel.target != crate::Target::Slides {
            return Err(bad("insert.cameo", "select a slide before inserting a Cameo"));
        }
        let n = doc.slides.len();
        if n == 0 {
            return Err(bad("insert.cameo", "no slides"));
        }
        let target = match wanted {
            Some(i) if i < n => i,
            Some(i) => return Err(bad("insert.cameo", format!("no slide {}", i.saturating_add(1)))),
            None => sel.slide.min(n - 1),
        };
        let size = doc.slide_size;
        // Our own cameo placeholder: a camera body and lens, no vendor artwork. It is the PNG the
        // PPTX reader also uses for a Cameo whose poster cannot be read, so every renderer draws it
        // (the SVG art of the same camera is not renderable); PowerPoint shows it and the capture
        // layer swaps it for the live feed.
        let media =
            doc.add_media("cameo-placeholder.png", "image/png", deckcraft_pptx::cameo_poster()).ok_or_else(|| bad("insert.cameo", NO_ID_SPACE))?;
        let box_ = rect.unwrap_or_else(|| default_rect(size));
        let mut ids = Vec::new();
        let mut on_target = None;
        for i in 0..n {
            if !all && i != target {
                continue;
            }
            let id = ShapeId(doc.alloc_id().ok_or_else(|| bad("insert.cameo", NO_ID_SPACE))?);
            let shapes = &mut Arc::make_mut(&mut doc.slides[i]).shapes;
            let (taken, count) = slide_names(shapes);
            let name = first_free_name("Camera", &taken, count);
            shapes.push(cameo(id, name, box_, media));
            if i == target {
                on_target = Some(id);
            }
            ids.push(id);
        }
        sel.target = crate::Target::Slides;
        sel.slide = target;
        sel.slides = vec![doc.slides[target].id];
        sel.text = None;
        let Some(first) = on_target.or_else(|| ids.first().copied()) else {
            return Err(bad("insert.cameo", "no slide"));
        };
        sel.shapes = vec![first];
        Ok((target, ids, first))
    })?;
    Ok(json!({"id": id, "ids": ids, "slide": target}))
}

/// Largest recorded clip one slide's Cameo may hold.
const MAX_CAMEO_BYTES: usize = deckcraft_media::MAX_CLIP_BYTES;

/// A finished recording ready to commit: the recorder hands over its bytes, so the in-process
/// path never base64-encodes a 64 MB clip into JSON and decodes it again.
pub(crate) struct Recorded {
    pub name: String,
    /// The clip bytes, already shared with the caller so a failed commit does not copy them.
    pub bytes: deckcraft_media::Bytes,
    /// The slide; `None` commits to the selected one.
    pub slide: Option<usize>,
    /// The exact slide instance captured, as an `Arc` pointer, for recorder commits.
    pub slide_token: Option<u64>,
    /// The clip length to time the playback node with; clamped to the probed length.
    pub duration_ms: Option<u32>,
    pub rect: Option<Xfrm>,
}

/// Commit recorded clip bytes as the slide's Cameo: the picture keeps its frame and format, its
/// fill becomes the poster (first frame), and the MP4 plays from the slide's start.
///
/// The command and [`crate::cameo::CameoRun::commit`] share this; the command is the base64 entry
/// point, the recorder calls it with the bytes it already holds.
pub(crate) fn commit_recorded(s: &mut Session, clip: Recorded) -> Result<Value> {
    let Recorded { name, bytes, slide, slide_token, duration_ms: wanted_ms, rect } = clip;
    if bytes.len() > MAX_CAMEO_BYTES {
        return Err(bad("show.cameo", format!("{name} is larger than the {} MB a Cameo may hold", MAX_CAMEO_BYTES >> 20)));
    }
    let info = deckcraft_media::probe(&bytes).map_err(|e| bad("show.cameo", format!("{name}: {e}")))?;
    let ct = super::insert::content_type(&name, &bytes);
    if !matches!(ct, "video/mp4" | "video/quicktime") {
        return Err(bad("show.cameo", format!("{name} is not an MP4 video ({ct})")));
    }
    let Some(video) = info.video.as_ref() else {
        return Err(bad("show.cameo", format!("{name} has no video")));
    };
    let (width, height) = (video.width, video.height);
    // The caller may time the node itself, but never longer than the clip really is or than a
    // Cameo clip may last: a wrong `durationMs` would leave the video playing over black.
    let probed = u32::try_from(info.duration_ms).unwrap_or(u32::MAX).min(deckcraft_media::MAX_CLIP_MS);
    let duration_ms = match (wanted_ms, probed) {
        (Some(ms), 0) => ms.clamp(1, deckcraft_media::MAX_CLIP_MS),
        (Some(ms), probed) => ms.min(probed),
        (None, probed) => probed,
    };
    if duration_ms == 0 {
        return Err(bad("show.cameo", format!("{name} has no duration")));
    }
    let (poster, poster_ct) = match crate::cmd::media::poster_png(&bytes, 0) {
        Some(png) => (png, "image/png"),
        // A clip we cannot decode still plays in PowerPoint; its Cameo shows the raster camera
        // placeholder (the renderer decodes rasters, not SVG).
        None => (deckcraft_pptx::cameo_poster(), "image/png"),
    };
    let data = bytes.clone();
    let (target, id, media, poster_id) = s.edit(move |doc, sel| {
        let n = doc.slides.len();
        if n == 0 {
            return Err(bad("show.cameo", "no slides"));
        }
        let target = match slide {
            Some(i) if i < n => i,
            Some(i) => return Err(bad("show.cameo", format!("no slide {}", i + 1))),
            None => sel.slide.min(n - 1),
        };
        if let Some(token) = slide_token
            && doc.slides[target].instance != token
        {
            return Err(bad("show.cameo", "the slide changed after the camera recording"));
        }
        let size = doc.slide_size;
        // The Cameo this take replaces, and the clip and poster only it points at: those are freed
        // with the replacement (undo keeps the previous document), so a replaced take does not
        // count against the cap and the deck does not grow with every retake.
        let mut existing = None;
        let mut superseded: Vec<deckcraft_model::MediaId> = Vec::new();
        deckcraft_model::walk(&doc.slides[target].shapes, &mut |sh, _| {
            if existing.is_some() || !sh.is_cameo() {
                return;
            }
            existing = Some(sh.id);
            if let ShapeKind::Picture { fill } = &sh.kind {
                superseded.push(fill.media);
                if let Some(artistic) = &fill.artistic {
                    superseded.push(artistic.original);
                }
            }
            if let Some(recorded) = sh.cameo.as_ref().and_then(|c| c.recorded) {
                superseded.push(recorded);
            }
            if let Some(playback) = sh.cameo.as_ref().and_then(|c| c.playback.as_ref()) {
                superseded.push(playback.media);
                if let Some(poster) = playback.poster {
                    superseded.push(poster);
                }
            }
        });
        // An id is only the replaced take's when every reference to it is on that Cameo (`media_refs`
        // is the walker paste and reuse trust for exactly this question). Anything another shape,
        // slide, note, background or theme also points at is kept and still counts.
        let free: Vec<deckcraft_model::MediaId> = if superseded.is_empty() {
            Vec::new()
        } else {
            let mut counts: HashMap<deckcraft_model::MediaId, usize> = HashMap::new();
            {
                let f: &mut crate::media_refs::visit::F = &mut |id: &deckcraft_model::MediaId| {
                    *counts.entry(*id).or_default() += 1;
                };
                crate::media_refs::visit_presentation(doc, f);
            }
            // Only the references the replacement actually removes count as its own: the shape keeps
            // its line, effects and text, so a picture they also use stays.
            let mut removed: HashMap<deckcraft_model::MediaId, usize> = HashMap::new();
            for m in &superseded {
                *removed.entry(*m).or_default() += 1;
            }
            superseded.into_iter().filter(|m| counts.get(m) == removed.get(m)).collect()
        };
        // Drop them before the new parts are added: identical bytes would otherwise be deduplicated
        // onto a part that is about to go, leaving the new Cameo pointing at nothing.
        doc.media.retain(|m| !free.contains(&m.id));
        // The cap is checked after the parts are added, so media deduplicated onto existing items
        // is not charged twice; a failed edit rolls the added parts back.
        let media = doc.add_media_shared(&name, ct, data).ok_or_else(|| bad("show.cameo", NO_ID_SPACE))?;
        let poster_media = doc.add_media(&format!("{name}-poster.png"), poster_ct, poster.clone()).ok_or_else(|| bad("show.cameo", NO_ID_SPACE))?;
        // Allocate an id only when a shape is really going to be added.
        let new_id = match existing {
            Some(_) => None,
            None => Some(ShapeId(doc.alloc_id().ok_or_else(|| bad("show.cameo", NO_ID_SPACE))?)),
        };
        let existing_fill = existing.and_then(|id| doc.slides.get(target).and_then(|slide| slide.shape(id))).and_then(|shape| match &shape.kind {
            ShapeKind::Picture { fill } => Some(fill.clone()),
            _ => None,
        });
        let artistic_replacement = match existing_fill.as_ref().and_then(|fill| fill.artistic.clone()) {
            Some(artistic) => match super::artistic::process(&artistic.effect, &poster) {
                Ok(png) => {
                    let media = doc
                        .add_media(&format!("{}-{}.png", name.rsplit_once('.').map_or(name.as_str(), |x| x.0), artistic.effect), "image/png", png)
                        .ok_or_else(|| bad("show.cameo", NO_ID_SPACE))?;
                    Some((media, artistic.effect))
                }
                // An unsupported imported artistic effect falls back to the unprocessed poster;
                // recording must not be rejected because of decoration metadata.
                Err(_) => None,
            },
            None => None,
        };
        let held: usize = doc.media.iter().map(|m| m.data.len()).sum();
        if held > crate::cameo::MAX_TOTAL_BYTES {
            return Err(bad(
                "show.cameo",
                format!(
                    "the deck already holds {} MB of media; the {} MB camera cap leaves no room",
                    held >> 20,
                    crate::cameo::MAX_TOTAL_BYTES >> 20
                ),
            ));
        }
        let slide = Arc::make_mut(&mut doc.slides[target]);
        let id = match existing {
            Some(id) => {
                let Some(sh) = slide.shape_mut(id) else {
                    return Err(bad("show.cameo", "the Cameo is missing"));
                };
                let mut fill = match &sh.kind {
                    ShapeKind::Picture { fill } => fill.clone(),
                    _ => PictureFill::default(),
                };
                fill.media = artistic_replacement.as_ref().map_or(poster_media, |(media, _)| *media);
                fill.artistic = artistic_replacement.map(|(_, effect)| deckcraft_model::style::Artistic { effect, original: poster_media });
                sh.kind = ShapeKind::Picture { fill };
                // Keep the imported feed (background in `raw`, device) with the new recording.
                let kept = sh.cameo.take().unwrap_or_default();
                sh.cameo = Some(Cameo { raw: kept.raw, device: kept.device, duration_ms: Some(duration_ms), ..Cameo::recorded(media) });
                if let Some(r) = rect {
                    sh.xfrm = Some(r);
                }
                id
            }
            None => {
                let next_id = new_id.ok_or_else(|| bad("show.cameo", NO_ID_SPACE))?;
                let (taken, count) = slide_names(&slide.shapes);
                let name = first_free_name("Camera", &taken, count);
                let box_ = rect.unwrap_or_else(|| default_rect(size));
                let mut shape = cameo(next_id, name, box_, poster_media);
                shape.cameo = Some(Cameo { duration_ms: Some(duration_ms), ..Cameo::recorded(media) });
                shape.descr = "Recorded camera clip".into();
                slide.shapes.push(shape);
                next_id
            }
        };
        sel.target = crate::Target::Slides;
        sel.slide = target;
        sel.slides = vec![doc.slides[target].id];
        sel.text = None;
        sel.shapes = vec![id];
        Ok((target, id, media, poster_media))
    })?;
    Ok(json!({
        "slide": target,
        "id": id,
        "media": media.0,
        "poster": poster_id.0,
        "durationMs": duration_ms,
        "width": width,
        "height": height,
    }))
}

/// `show.cameo` for the command line and the web bridge: base64 `data` only, with the clip's name.
/// A filesystem `path` is not accepted here — a 64 MB recording would travel as an ~85 MB string,
/// and an arbitrary path is not something a show command should read.
fn record_cameo(s: &mut Session, p: &Value) -> Result<Value> {
    // The engine's own camera recorder hands its clip over directly (`staged`): the same command
    // path a UI caller takes — one undo step, composition settled, the guards run — without a
    // base64 copy of the clip in the parameters.
    if bool_or(p, "staged", false) {
        let clip = s.take_staged_cameo().ok_or_else(|| bad("show.cameo", "no clip was staged for this run"))?;
        return commit_recorded(s, clip);
    }
    if p.get("path").is_some() {
        return Err(bad("show.cameo", "show.cameo takes base64 `data`, not `path`"));
    }
    let name = str_param(p, "name").unwrap_or("cameo.mp4").to_string();
    let data = str_param(p, "data").ok_or_else(|| bad("show.cameo", "missing base64 `data`"))?;
    let bytes = super::base64_decode(data).ok_or_else(|| bad("show.cameo", "invalid base64 `data`"))?;
    let ct = super::insert::content_type(&name, &bytes);
    if !matches!(ct, "video/mp4" | "video/quicktime") {
        return Err(bad("show.cameo", format!("{name} is not an MP4 video ({ct})")));
    }
    let rect = rect_param(p, "rect");
    if rect.is_some_and(|r| r.w < 1.0 || r.h < 1.0) {
        return Err(bad("show.cameo", "rect needs a positive width and height"));
    }
    let slide = opt_usize_param(p, "slide", "show.cameo")?;
    let duration_ms = p.get("durationMs").and_then(Value::as_u64).map(|v| u32::try_from(v).unwrap_or(u32::MAX));
    commit_recorded(s, Recorded { name, bytes: Arc::new(bytes), slide, slide_token: None, duration_ms, rect })
}

fn style(s: &mut Session, p: &Value) -> Result<Value> {
    let id = str_param(p, "style").ok_or_else(|| bad("camera.style", "missing `style`"))?.to_string();
    if id != "none" && look(&id).is_none() {
        return Err(bad("camera.style", format!("unknown style `{id}`; see camera.styles")));
    }
    if bool_or(p, "all", false) {
        s.edit(|doc, _| {
            for slide in &mut doc.slides {
                walk_mut(&mut Arc::make_mut(slide).shapes, &mut |sh| {
                    if sh.is_cameo() {
                        apply(sh, &id);
                    }
                });
            }
            Ok(())
        })?;
        return Ok(json!({"style": id, "all": true}));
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
    edit_shapes(s, &params, "camera.style", |sh| {
        apply(sh, &id);
        Ok(())
    })?;
    Ok(json!({"style": id}))
}

fn copy_format(
    from: &Shape,
    to: &mut Shape,
    line: deckcraft_model::style::Line,
    effects: Option<Effects>,
    style: Option<&deckcraft_model::ShapeStyle>,
) {
    to.geom = from.geom.clone();
    to.line = Some(line);
    to.effects = effects;
    if let Some(style) = style {
        let target = to.style.get_or_insert_with(|| style.clone());
        target.line_ref = style.line_ref.clone();
        target.effect_ref = style.effect_ref.clone();
    }
}

fn apply_to_all(s: &mut Session, p: &Value) -> Result<Value> {
    let mut ids = targets(s, p)?;
    // A mixed selection keeps the tab: without an explicit target the Cameos in it are the source.
    if p.get("ids").is_none() && p.get("id").is_none() {
        let doc = s.doc()?;
        ids.retain(|id| doc.shape(*id).is_some_and(Shape::is_cameo));
    }
    let (source, source_line, source_effects, source_style) = {
        let st = s.doc()?;
        let id = *ids.first().ok_or_else(|| bad("camera.applyToAll", "nothing selected"))?;
        // Resolve the id in the current slide (`targets` came from it): ids repeat across slides,
        // as the PPTX import numbers each slide afresh.
        let source = st.shape(id).filter(|sh| sh.is_cameo()).cloned().ok_or_else(|| bad("camera.applyToAll", "select a Cameo"))?;
        let ctx = st.doc.slides.get(st.selection.slide).and_then(|slide| deckcraft_model::resolve::Ctx::for_slide(&st.doc, slide));
        let (line, line_ph) = ctx.as_ref().map(|ctx| deckcraft_model::resolve::line(ctx, &source)).unwrap_or_default();
        let (effects, effect_ph) = ctx.as_ref().map(|ctx| deckcraft_model::resolve::effects(ctx, &source)).unwrap_or_default();
        // The copies carry no style reference of their own, so the style matrix colour (`phClr`)
        // they still refer to has to become a plain colour here.
        let line = substitute_line_ph(line, line_ph);
        let effects = effects.map(|effects| substitute_effects_ph(effects, effect_ph));
        let style = source.style.clone();
        (source, line, effects, style)
    };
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
                    copy_format(&source, sh, source_line.clone(), source_effects.clone().or_else(|| Some(Effects::default())), source_style.as_ref());
                    styled += 1;
                }
            }
        }
        Ok(styled)
    })?;
    Ok(json!({"styled": styled}))
}

/// The style matrix colour (`phClr`) a copied colour still refers to. The copy has no style
/// reference of its own any more, so `phClr` would fall back to Accent 1; substituting the colour
/// keeps the colour's own transforms (`mods`).
fn substitute_ph(color: &ColorRef, ph: Rgba) -> ColorRef {
    let mut color = color.clone();
    if matches!(color.base, ColorBase::Scheme { slot: SchemeSlot::PhClr }) {
        color.base = ColorBase::Rgb { rgb: ph };
    }
    color
}

/// Substitute `ph` in every colour of a fill.
fn substitute_fill_ph(fill: &mut Fill, ph: Rgba) {
    match fill {
        Fill::Solid { color } => *color = substitute_ph(color, ph),
        Fill::Gradient(gradient) => {
            for stop in &mut gradient.stops {
                stop.color = substitute_ph(&stop.color, ph);
            }
        }
        _ => {}
    }
}

/// Substitute `ph` in a copied line's colour.
fn substitute_line_ph(mut line: Line, ph: Option<Rgba>) -> Line {
    if let (Some(ph), Some(fill)) = (ph, line.fill.as_mut()) {
        substitute_fill_ph(fill, ph);
    }
    line
}

/// Substitute `ph` in the colours of a copied effect.
fn substitute_effects_ph(mut effects: Effects, ph: Option<Rgba>) -> Effects {
    let Some(ph) = ph else { return effects };
    if let Some(shadow) = effects.outer_shadow.as_mut() {
        shadow.color = substitute_ph(&shadow.color, ph);
    }
    if let Some(shadow) = effects.inner_shadow.as_mut() {
        shadow.color = substitute_ph(&shadow.color, ph);
    }
    if let Some(glow) = effects.glow.as_mut() {
        glow.color = substitute_ph(&glow.color, ph);
    }
    if let Some(overlay) = effects.fill_overlay.as_mut() {
        substitute_fill_ph(&mut overlay.fill, ph);
    }
    effects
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
    if shapes.iter().any(|sh| sh.is_cameo()) { Ok(()) } else { Err(super::NOTHING_SELECTED.to_string()) }
}

/// Enabled state of `cameo.preview`: a Cameo is selected, or a preview is running — a preview can
/// always be stopped, even after its Cameo was deselected or deleted.
pub fn has_cameo_or_preview(s: &Session) -> std::result::Result<(), String> {
    // The editor's preview toggle is what the host toggles, so a queued request folds from it
    // and not from the capture status: a show can keep capture live while the editor preview is
    // off, and folding from capture status would read a queued toggle backwards and reject the
    // stop. Requests queued earlier in the same batch count as applied, so a start followed by a
    // stop still reaches the host after its Cameo was deselected.
    let mut preview_on = s.camera_preview_on;
    for request in &s.ui_requests {
        if let crate::UiRequest::CameraPreview { on, .. } = request {
            preview_on = on.unwrap_or(!preview_on);
        }
    }
    if preview_on {
        return Ok(());
    }
    // The selection exemption (`NOTHING_SELECTED`) means "no explicit `ids`", not "a preview
    // may start with nothing selected": report it distinctly so the toggle stays disabled.
    has_cameo(s).map_err(|e| if e == super::NOTHING_SELECTED { "no Cameo selected".into() } else { e })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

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
        assert_eq!(doc.doc.media(media).map(|m| m.content_type.as_str()), Some("image/png"));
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

    /// The copied glow keeps the style matrix colour (`phClr`) of the source: the copy carries the
    /// resolved effect on its own shape, so a `phClr` left in it would fall back to Accent 1.
    #[test]
    fn apply_to_all_keeps_the_style_matrix_colour_of_the_copied_effects() {
        use deckcraft_model::{ColorBase, ColorRef, SchemeSlot};
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({})).expect("slide");
        s.execute("insert.cameo", &json!({"all": true})).expect("insert");
        s.execute("design.effects", &json!({"name": "Glow"})).expect("the glow scheme");
        let doc = s.doc().expect("doc");
        let (index, source) = doc
            .doc
            .slides
            .iter()
            .enumerate()
            .find_map(|(index, slide)| slide.shapes.iter().find(|sh| sh.is_cameo()).map(|sh| (index, sh.id.0)))
            .expect("a cameo");
        s.execute("slide.go", &json!({"index": index})).expect("go");
        s.execute("selection.select", &json!({"ids": [source]})).expect("select");
        s.execute("shape.quickStyle", &json!({"index": 30})).expect("quick style");
        // The source takes its glow from the theme and colours it with the style matrix colour.
        let doc = s.doc().expect("doc");
        let slide = &doc.doc.slides[index];
        let ctx = deckcraft_model::resolve::Ctx::for_slide(&doc.doc, slide).expect("ctx");
        let source_shape = slide.shape(deckcraft_model::ShapeId(source)).expect("cameo");
        let (effects, ph) = deckcraft_model::resolve::effects(&ctx, source_shape);
        assert!(effects.as_ref().and_then(|e| e.glow.as_ref()).is_some(), "the quick style brings the glow");
        let ph = ph.expect("the style matrix colour");
        assert_eq!(ph, ctx.color(&ColorRef::scheme(SchemeSlot::Accent2), None), "the glow's colour is Accent 2");
        s.execute("camera.applyToAll", &json!({})).expect("apply");
        let doc = s.doc().expect("doc");
        for slide in &doc.doc.slides {
            for sh in slide.shapes.iter().filter(|sh| sh.is_cameo()) {
                let glow = sh.effects.as_ref().and_then(|e| e.glow.as_ref()).expect("the copied glow");
                assert_eq!(glow.color.base, ColorBase::Rgb { rgb: ph }, "the copied glow keeps Accent 2");
                assert_eq!(glow.color.mods.len(), 1, "the glow's own transform is kept");
            }
        }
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
        assert!(sh.line.as_ref().is_none_or(|l| matches!(l.fill, None | Some(deckcraft_model::Fill::None))));
        assert!(sh.effects.as_ref().is_none_or(|e| *e == deckcraft_model::style::Effects::default()));
        assert_eq!(super::style_of(sh), Some("none"));
        let mut custom = sh.clone();
        custom.geom = deckcraft_model::Geom::Custom { paths: vec![] };
        assert_eq!(super::style_of(&custom), Some("none"), "No Style also matches custom geometry");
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

    /// A batch that starts the preview, deselects its Cameo and stops the preview must let the
    /// stop through so the queued start cannot leave the camera on.
    #[test]
    fn a_queued_start_lets_a_stop_through_after_deselect() {
        let mut s = Session::with_new();
        s.execute("insert.cameo", &json!({})).expect("cameo");
        let result = s
            .execute(
                "edit.batch",
                &json!({"commands": [
                    {"id": "cameo.preview", "params": {"on": true}},
                    {"id": "edit.deselect"},
                    {"id": "cameo.preview", "params": {"on": false}},
                ]}),
            )
            .expect("batch");
        assert_eq!(result["ran"], 3, "the stop runs after the queued start: {result}");
        assert!(result["failed"].as_array().is_some_and(Vec::is_empty), "{result}");
        let mut on = false;
        let mut requests = 0;
        for request in &s.ui_requests {
            if let crate::UiRequest::CameraPreview { on: requested, .. } = request {
                requests += 1;
                on = requested.unwrap_or(!on);
            }
        }
        assert_eq!(requests, 2, "the start and the stop both reached the host");
        assert!(!on, "the batch leaves the camera off");
    }

    /// A show keeps capture live while the editor's preview toggle is off: a queued toggle, a
    /// deselect and an explicit stop must all reach the host, or the editor preview is left on
    /// after the show ends. Folding from the capture status read the toggle backwards.
    #[test]
    fn a_queued_toggle_and_stop_pass_through_show_owned_capture() {
        let mut s = Session::with_new();
        s.execute("insert.cameo", &json!({})).expect("cameo");
        s.camera_status = deckcraft_media::camera::CameraStatus::Live(Default::default());
        assert!(!s.camera_preview_on, "the show owns the capture; the editor preview is off");
        let result = s
            .execute(
                "edit.batch",
                &json!({"commands": [
                    {"id": "cameo.preview", "params": {}},
                    {"id": "edit.deselect"},
                    {"id": "cameo.preview", "params": {"on": false}},
                ]}),
            )
            .expect("batch");
        assert_eq!(result["ran"], 3, "the stop runs after the queued toggle: {result}");
        assert!(result["failed"].as_array().is_some_and(Vec::is_empty), "{result}");
        // The host toggles `preview_on()`, which is off: the toggle turns the editor preview on
        // and the explicit stop turns it off again.
        let mut on = s.camera_preview_on;
        let mut requests = 0;
        for request in &s.ui_requests {
            if let crate::UiRequest::CameraPreview { on: requested, .. } = request {
                requests += 1;
                on = requested.unwrap_or(!on);
            }
        }
        assert_eq!(requests, 2, "the toggle and the stop both reached the host");
        assert!(!on, "the batch leaves the editor preview off");
    }

    /// A framed camera preset draws its own solid white outline: a dashed theme line inherited
    /// through the Cameo's style reference must not dash the frame.
    #[test]
    fn a_framed_preset_ignores_a_dashed_theme_outline() {
        use deckcraft_model::SchemeSlot;
        use deckcraft_model::style::{Dash, Fill, ShapeStyle};
        let mut s = Session::with_new();
        s.execute("insert.cameo", &json!({})).expect("cameo");
        // A Cameo imported from PowerPoint can keep a style whose theme line is dashed.
        s.edit(|doc, _| {
            let master = std::sync::Arc::make_mut(&mut doc.masters[0]);
            master.theme.format.lines[1].dash = Some(Dash::Preset { name: "dash".into() });
            let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
            let shape = slide.shapes.iter_mut().find(|sh| sh.is_cameo()).expect("cameo");
            shape.style = Some(ShapeStyle::accent(SchemeSlot::Accent1));
            Ok(())
        })
        .expect("dashed theme line");
        s.execute("camera.style", &json!({"style": "simpleFrameRectangle"})).expect("style");
        let doc = s.doc().expect("doc");
        let slide = &doc.doc.slides[0];
        let ctx = deckcraft_model::resolve::Ctx::for_slide(&doc.doc, slide).expect("ctx");
        let shape = slide.shapes.iter().find(|sh| sh.is_cameo()).expect("cameo");
        let (line, _) = deckcraft_model::resolve::line(&ctx, shape);
        assert!(line.dash.is_none(), "the preset's solid frame must not inherit the theme dash: {:?}", line.dash);
        assert!(matches!(line.fill, Some(Fill::Solid { .. })), "the white frame stays");
    }
}
