//! Animations tab and Animation Pane.

use std::sync::Arc;

use deckcraft_model::anim::{
    ANIMATIONS, AnimClass, AnimStart, Animation, KEYFRAMES_EFFECT, KeyAction, KeyEase, Keyframe, MAX_KEY_ACTIONS, MAX_KEYFRAMES, TextBuild,
    animation_info, keyframes_path,
};
use serde_json::{Value, json};

use super::{
    CommandSpec, always, bad, bool_or, bool_param, cmd, f64_param, has_selection, has_slide, id_param, ok, opt_usize_param, str_param, targets,
    usize_param,
};
use crate::{Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "animation.set",
            "Animation Styles",
            ["Animations", "Animation"],
            None,
            "{effect: fade|fly|zoom|wipe|appear|spin|pulse|fadeOut|lines|… (animation.list), class?: entrance|emphasis|exit|path, option?, path?: [[x,y],…] or OOXML string, closed?: bool, ids?} — replaces the shapes' animations. path (motion paths): points in slide points, as offsets from where the shape sits, or the OOXML path string (slide fractions) animation.get answers",
            has_selection,
            set
        ),
        cmd!(
            "animation.add",
            "Add Animation",
            ["Animations", "Advanced Animation"],
            None,
            "{effect, class?, option?, path?: [[x,y],…] or OOXML string, closed?: bool, start?: onClick|withPrevious|afterPrevious, duration?: ms, delay?: ms, smoothStart?: number (0–1), smoothEnd?: number (0–1), bounceEnd?: number (0–1), ids?} → {count, path?}",
            has_selection,
            add
        ),
        cmd!("animation.remove", "Remove Animation", ["Animation Pane"], None, "{index} | {ids? (all of the shapes' animations)}", has_slide, remove),
        cmd!("animation.move", "Reorder Animation", ["Animations", "Timing"], None, "{index, to}", has_slide, move_anim),
        cmd!(
            "animation.timing",
            "Timing",
            ["Animations", "Timing"],
            None,
            "{index? (else selected shapes), start?: onClick|withPrevious|afterPrevious, duration?: ms, delay?: ms, repeat?: n, rewind?: bool, trigger?: shape id | null, smoothStart?: number (0–1), smoothEnd?: number (0–1), bounceEnd?: number (0–1)}",
            has_slide,
            timing
        ),
        cmd!(
            "animation.options",
            "Effect Options",
            ["Animations", "Animation"],
            None,
            "{option?, textBuild?: asOne|byParagraph|byWord|byLetter, path?: [[x,y],…] or OOXML string, closed?: bool, index?}",
            has_slide,
            options
        ),
        cmd!(
            "animation.keyframe",
            "Set Keyframe",
            ["Animation Pane"],
            None,
            "{at: ms from the effect's start, x?, y? (offset in points from where the shape sits), scale?, scaleX?, scaleY?, rotate?: degrees, opacity?: 0..1, ease?: linear|easeIn|easeOut|easeInOut|hold, index? (else the selected shapes' keyframes effects)} — adds a keyframe at `at` (starting from the values the shape has there) or changes the one there → {changed, effects: [{index, durationMs, keyframes}]}",
            has_slide,
            keyframe_set
        ),
        cmd!(
            "animation.keyframeRemove",
            "Remove Keyframe",
            ["Animation Pane"],
            None,
            "{at: ms, index?} — removes the keyframe at `at` (the effect keeps at least one)",
            has_slide,
            keyframe_remove
        ),
        cmd!(
            "animation.keyframeMove",
            "Move Keyframe",
            ["Animation Pane"],
            None,
            "{at: ms, to: ms, index?} — moves the keyframe at `at` to `to`, replacing one already there",
            has_slide,
            keyframe_move
        ),
        cmd!(
            "animation.keyframeAction",
            "Add Effect at Keyframe",
            ["Animation Pane"],
            None,
            "{at: ms, effect: entrance|emphasis|exit effect id or play (animation.list), shape?: id (else the keyframed shape), duration?: ms, index?} — the effect plays when the keyframes effect reaches the keyframe at `at` (added there if missing)",
            has_slide,
            keyframe_action
        ),
        cmd!(
            "animation.keyframeActionRemove",
            "Remove Effect at Keyframe",
            ["Animation Pane"],
            None,
            "{at: ms, action: n (0-based), index?}",
            has_slide,
            keyframe_action_remove
        ),
        cmd!(
            "animation.keyframeMedia",
            "Add Media at Keyframe",
            ["Animation Pane"],
            None,
            "{at: ms, kind: picture|video|audio, path? | data: base64, name?, rect?, index?} — inserts the picture, video or sound and has it appear (a picture or video) and play (a video or sound) when the keyframes effect reaches `at` → {id, effects}",
            has_slide,
            keyframe_media
        ),
        cmd!("animation.clear", "Remove All Animations", [], None, "{index?: slide}", has_slide, clear),
        cmd!(
            noundo "animation.painter",
            "Animation Painter",
            ["Animations", "Advanced Animation"],
            Some("Alt+Shift+C"),
            "{sticky?: bool, on?: bool, id?}",
            painter_enabled,
            painter_pick
        ),
        cmd!("animation.painterApply", "Apply Animation", [], Some("Alt+Shift+V"), "{ids?}", has_selection, painter_apply),
        cmd!(query "animation.list", "Animation Gallery", [], None, "{} → [{id, label, class, options}]", always, list),
        cmd!(query "animation.get", "Animations on Slide", [], None, "{slide?} → [animation]", has_slide, get),
    ]
}

fn class_of(s: Option<&str>) -> Option<AnimClass> {
    s.map(|c| match c {
        "emphasis" | "emph" => AnimClass::Emphasis,
        "exit" => AnimClass::Exit,
        "path" | "motion" | "motionPath" => AnimClass::Path,
        "media" => AnimClass::Media,
        _ => AnimClass::Entrance,
    })
}

fn start_of(s: &str) -> AnimStart {
    match s {
        "withPrevious" | "with" => AnimStart::WithPrevious,
        "afterPrevious" | "after" => AnimStart::AfterPrevious,
        _ => AnimStart::OnClick,
    }
}

/// The effect option `given` as one of `allowed`. Besides the stored codes ("b", "lt", "u", …)
/// it takes the direction words people type: "fromBottom", "bottom", "fromTopLeft",
/// "upRight". `None` when it matches none of them: the renderer reads direction codes letter
/// by letter, so an unchecked "fromBottom" would fly in from the right and the bottom.
fn resolve_option(allowed: &[&str], given: &str) -> Option<String> {
    if allowed.is_empty() || allowed.contains(&given) {
        return Some(given.to_string());
    }
    let low = given.to_ascii_lowercase();
    if let Some(o) = allowed.iter().find(|o| o.to_ascii_lowercase() == low) {
        return Some(o.to_string());
    }
    let mut rest = low.strip_prefix("from").unwrap_or(&low).trim_start_matches(['-', '_', ' ']);
    // Direction words in order, each as both its edge letter and its arrow letter.
    let mut dirs: Vec<(char, char)> = Vec::new();
    while !rest.is_empty() {
        let words: [(&str, (char, char)); 8] = [
            ("bottom", ('b', 'd')),
            ("down", ('b', 'd')),
            ("top", ('t', 'u')),
            ("up", ('t', 'u')),
            ("left", ('l', 'l')),
            ("right", ('r', 'r')),
            ("-", ('-', '-')),
            ("_", ('-', '-')),
        ];
        let (w, d) = words.iter().find(|(w, _)| rest.starts_with(w))?;
        if d.0 != '-' {
            dirs.push(*d);
        }
        rest = &rest[w.len()..];
    }
    if dirs.is_empty() || dirs.len() > 2 {
        return None;
    }
    let mut cands: Vec<String> = Vec::new();
    for pick in [|d: &(char, char)| d.0, |d: &(char, char)| d.1] {
        let code: String = dirs.iter().map(pick).collect();
        let rev: String = code.chars().rev().collect();
        cands.push(code);
        cands.push(rev);
    }
    cands.into_iter().find(|c| allowed.contains(&c.as_str()))
}

fn build(p: &Value, slide: (f64, f64)) -> Result<Animation> {
    let effect = str_param(p, "effect").ok_or_else(|| bad("animation", "missing `effect`"))?;
    let class = class_of(str_param(p, "class"));
    let info = match class {
        Some(c) => animation_info(effect, c),
        None => ANIMATIONS.iter().find(|a| a.0 == effect),
    }
    .ok_or_else(|| bad("animation", format!("unknown effect `{effect}`")))?;
    let mut a = Animation {
        class: info.2,
        effect: info.0.to_string(),
        option: match str_param(p, "option") {
            Some(o) => {
                resolve_option(info.5, o).ok_or_else(|| bad("animation", format!("option `{o}` is not one of {:?} for `{}`", info.5, info.0)))?
            }
            None => info.5.first().map(|o| o.to_string()).unwrap_or_default(),
        },
        duration_ms: p.get("duration").and_then(Value::as_u64).map(|v| v.min(600_000) as u32).unwrap_or(info.4),
        delay_ms: p.get("delay").and_then(Value::as_u64).map(|v| v.min(600_000) as u32).unwrap_or(0),
        preset_id: Some(info.3),
        ..Default::default()
    };
    if let Some(st) = str_param(p, "start") {
        a.start = start_of(st);
    }
    if a.effect == KEYFRAMES_EFFECT {
        if p.get("path").is_some() {
            return Err(bad("animation", "a keyframes effect takes its path from its keyframes (animation.keyframe)"));
        }
        // Starts and ends at rest: keyframes added later give it its moves.
        let end = Keyframe { at_ms: a.duration_ms, ..Default::default() };
        a.keyframes = if a.duration_ms > 0 { vec![Keyframe::default(), end] } else { vec![Keyframe::default()] };
        a.path = Some(keyframes_path(&a.keyframes, slide.0, slide.1));
    } else if a.class == AnimClass::Path {
        a.path = Some(path_param(p, slide)?.unwrap_or_else(|| default_path(&a.effect, &a.option)));
    } else if p.get("path").is_some() {
        return Err(bad("animation", "`path` only fits a motion path (class `path`)"));
    }
    if a.effect == "spin" {
        a.amount = Some(360.0);
    }
    if a.effect == "growShrink" {
        a.amount = Some(1.5);
    }
    Ok(a)
}

/// Most points of a motion path given as an array, and longest path string given as text.
const MAX_PATH_POINTS: usize = 1_000;
const MAX_PATH_TEXT: usize = 16 * 1024;
/// Largest offset of a point, in slide points; anything beyond is not a place on any slide.
const MAX_PATH_OFFSET: f64 = 1.0e6;

/// A number of a path string: slide fractions, rounded to 6 places.
fn path_num(v: f64) -> String {
    let t = format!("{:.6}", v);
    let t = t.trim_end_matches('0').trim_end_matches('.');
    if t == "-0" || t.is_empty() { "0".into() } else { t.into() }
}

/// Does a raw motion path string draw: only commands and numbers, every number finite, and at
/// least two points? (A lone `e`, or `1e999`, would play as an empty or partial path.)
fn raw_path_draws(text: &str) -> bool {
    let cs: Vec<char> = text.chars().collect();
    let (mut i, mut nums) = (0, 0usize);
    while let Some(&c) = cs.get(i) {
        if c.is_ascii_digit() || c == '.' || ((c == '-' || c == '+') && cs.get(i + 1).is_some_and(|d| d.is_ascii_digit() || *d == '.')) {
            let start = i;
            i += 1;
            while cs.get(i).is_some_and(|d| d.is_ascii_digit() || *d == '.') {
                i += 1;
            }
            if cs.get(i).is_some_and(|d| *d == 'e' || *d == 'E') {
                let n1 = cs.get(i + 1).copied().unwrap_or(' ');
                let n2 = cs.get(i + 2).copied().unwrap_or(' ');
                if n1.is_ascii_digit() || ((n1 == '-' || n1 == '+') && n2.is_ascii_digit()) {
                    i += 2;
                    while cs.get(i).is_some_and(char::is_ascii_digit) {
                        i += 1;
                    }
                }
            }
            let tok: String = cs.get(start..i).map(|t| t.iter().collect()).unwrap_or_default();
            match tok.parse::<f64>() {
                Ok(v) if v.is_finite() => nums += 1,
                _ => return false,
            }
        } else if " ,MmLlCcQqHhVvZzE".contains(c) {
            i += 1;
        } else {
            return false;
        }
    }
    nums >= 4
}

/// The motion path `path` asks for, as the OOXML path string animations store: either points
/// (`[[x, y], …]`, slide points as offsets from where the shape sits, joined by lines, `closed?`
/// to return to the first) or that string itself.
fn path_param(p: &Value, slide: (f64, f64)) -> Result<Option<String>> {
    let Some(v) = p.get("path") else { return Ok(None) };
    let refuse = |why: &str| bad("animation", format!("`path` {why}"));
    match v {
        Value::String(text) => {
            let ok = text.len() <= MAX_PATH_TEXT
                && text.contains(|c: char| c.is_ascii_digit())
                && text.chars().all(|c| c.is_ascii_digit() || " .+-eE,MmLlCcQqHhVvZz".contains(c))
                && raw_path_draws(text);
            if !ok {
                return Err(refuse("string must be an OOXML motion path such as `M 0 0 L 0.25 0 E` (at most 16 KiB)"));
            }
            Ok(Some(text.clone()))
        }
        Value::Array(points) => {
            if !(2..=MAX_PATH_POINTS).contains(&points.len()) {
                return Err(refuse(&format!("needs 2 to {MAX_PATH_POINTS} points")));
            }
            if !(slide.0.is_finite() && slide.1.is_finite() && slide.0 > 0.0 && slide.1 > 0.0) {
                return Err(refuse("can't be placed: the slide has no size"));
            }
            let mut out = String::new();
            for (k, pt) in points.iter().enumerate() {
                let xy = pt.as_array().filter(|a| a.len() == 2).and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?)));
                let Some((x, y)) = xy.filter(|(x, y)| x.abs() <= MAX_PATH_OFFSET && y.abs() <= MAX_PATH_OFFSET) else {
                    return Err(refuse(&format!("point {k} must be [x, y], two finite numbers within ±{MAX_PATH_OFFSET} points")));
                };
                out.push_str(&format!("{} {} {} ", if k == 0 { "M" } else { "L" }, path_num(x / slide.0), path_num(y / slide.1)));
            }
            if p.get("closed").and_then(Value::as_bool) == Some(true) {
                out.push_str("Z ");
            }
            out.push('E');
            Ok(Some(out))
        }
        _ => Err(refuse("must be [[x, y], …] or an OOXML path string")),
    }
}

/// Default motion paths, in slide-fraction units relative to the shape's position.
pub fn default_path(effect: &str, option: &str) -> String {
    let (dx, dy) = match option {
        "up" => (0.0, -0.25),
        "right" => (0.25, 0.0),
        "left" => (-0.25, 0.0),
        _ => (0.0, 0.25),
    };
    match effect {
        "arcs" => format!("M 0 0 C {} {} {} {} {dx} {dy} E", dx * 0.1 + dy * 0.5, dy * 0.1 - dx * 0.5, dx * 0.9 + dy * 0.5, dy * 0.9 - dx * 0.5),
        "turns" => format!("M 0 0 L {} {} C {} {} {dx} {} {dx} {dy} E", dx * 0.5, dy * 0.5, dx, dy * 0.5, dy * 0.75),
        "shapes" => "M 0 0 C 0.1 0 0.1 0.15 0 0.15 C -0.1 0.15 -0.1 0 0 0 Z E".into(),
        "loops" => "M 0 0 C 0.1 -0.1 0.2 0.1 0.1 0.1 C 0 0.1 0.1 -0.1 0.25 0 E".into(),
        other => deckcraft_model::anim::preset_path(other).unwrap_or_else(|| format!("M 0 0 L {dx} {dy} E")),
    }
}

fn set(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = targets(s, p)?;
    let a = build(p, slide_extent(s)?)?;
    s.edit(|doc, sel| {
        let sl = doc.slides.get_mut(sel.slide).ok_or_else(|| bad("animation.set", "no slide"))?;
        let sl = Arc::make_mut(sl);
        // Replace each shape's animations, keeping their place in the sequence.
        let mut out = vec![];
        let mut placed = vec![];
        for x in sl.animations.drain(..) {
            if ids.contains(&x.shape) {
                if !placed.contains(&x.shape) {
                    placed.push(x.shape);
                    out.push(Animation { shape: x.shape, start: x.start, ..a.clone() });
                }
            } else {
                out.push(x);
            }
        }
        for id in &ids {
            if !placed.contains(id) {
                out.push(Animation { shape: *id, ..a.clone() });
            }
        }
        if a.effect == "none" {
            out.retain(|x| !ids.contains(&x.shape));
        }
        sl.animations = out;
        Ok(json!({"count": sl.animations.len()}))
    })
}

/// The slide's width and height in points.
fn slide_extent(s: &mut Session) -> Result<(f64, f64)> {
    let size = &s.doc()?.doc.slide_size;
    Ok((size.width, size.height))
}

fn easing_fraction(p: &Value, key: &str, cmd: &str) -> Result<Option<f64>> {
    p.get(key)
        .map(|value| value.as_f64().filter(|v| (0.0..=1.0).contains(v)).ok_or_else(|| bad(cmd, format!("`{key}` must be a number between 0 and 1"))))
        .transpose()
}

fn add(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = targets(s, p)?;
    let a = Animation {
        smooth_start: easing_fraction(p, "smoothStart", "animation.add")?.unwrap_or_default(),
        smooth_end: easing_fraction(p, "smoothEnd", "animation.add")?.unwrap_or_default(),
        bounce_end: easing_fraction(p, "bounceEnd", "animation.add")?.unwrap_or_default(),
        ..build(p, slide_extent(s)?)?
    };
    let path = a.path.clone();
    s.edit(|doc, sel| {
        let sl = Arc::make_mut(doc.slides.get_mut(sel.slide).ok_or_else(|| bad("animation.add", "no slide"))?);
        for (k, id) in ids.iter().enumerate() {
            let mut x = Animation { shape: *id, ..a.clone() };
            if k > 0 {
                x.start = AnimStart::WithPrevious;
            }
            sl.animations.push(x);
        }
        Ok(match &path {
            Some(path) => json!({"count": sl.animations.len(), "path": path}),
            None => json!({"count": sl.animations.len()}),
        })
    })
}

fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    let index = opt_usize_param(p, "index", "animation.remove")?;
    let ids = if index.is_none() { targets(s, p)? } else { vec![] };
    s.edit(|doc, sel| {
        let sl = Arc::make_mut(doc.slides.get_mut(sel.slide).ok_or_else(|| bad("animation.remove", "no slide"))?);
        match index {
            Some(i) if i < sl.animations.len() => {
                sl.animations.remove(i);
            }
            Some(_) => return Err(bad("animation.remove", "no such animation")),
            None => sl.animations.retain(|a| !ids.contains(&a.shape)),
        }
        Ok(())
    })?;
    ok()
}

fn move_anim(s: &mut Session, p: &Value) -> Result<Value> {
    let i = opt_usize_param(p, "index", "animation.move")?.ok_or_else(|| bad("animation.move", "missing `index`"))?;
    let to = usize_param(p, "to").ok_or_else(|| bad("animation.move", "missing `to`"))?;
    s.edit(|doc, sel| {
        let sl = Arc::make_mut(doc.slides.get_mut(sel.slide).ok_or_else(|| bad("animation.move", "no slide"))?);
        if i >= sl.animations.len() {
            return Err(bad("animation.move", "no such animation"));
        }
        let a = sl.animations.remove(i);
        let to = to.min(sl.animations.len());
        sl.animations.insert(to, a);
        Ok(())
    })?;
    ok()
}

fn each_target(s: &mut Session, p: &Value, f: impl Fn(&mut Animation) -> Result<()>) -> Result<Value> {
    let index = opt_usize_param(p, "index", "animation")?;
    let ids = if index.is_none() { targets(s, p)? } else { vec![] };
    s.edit(|doc, sel| {
        let sl = Arc::make_mut(doc.slides.get_mut(sel.slide).ok_or_else(|| bad("animation", "no slide"))?);
        let mut n = 0;
        for (k, a) in sl.animations.iter_mut().enumerate() {
            if index == Some(k) || (index.is_none() && ids.contains(&a.shape)) {
                f(a)?;
                n += 1;
            }
        }
        if n == 0 {
            return Err(bad("animation", "no animation to change (select an animated object or give `index`)"));
        }
        Ok(json!({"changed": n}))
    })
}

fn timing(s: &mut Session, p: &Value) -> Result<Value> {
    let start = str_param(p, "start").map(start_of);
    let dur = p.get("duration").and_then(Value::as_u64).map(|v| v.min(600_000) as u32);
    let delay = p.get("delay").and_then(Value::as_u64).map(|v| v.min(600_000) as u32);
    let repeat = p.get("repeat").and_then(Value::as_u64).map(|v| v.min(u32::MAX as u64) as u32);
    let rewind = bool_param(p, "rewind");
    let trigger = p.get("trigger").map(|v| v.as_u64().and_then(|x| u32::try_from(x).ok()).map(deckcraft_model::ShapeId));
    let smooth_start = easing_fraction(p, "smoothStart", "animation.timing")?;
    let smooth_end = easing_fraction(p, "smoothEnd", "animation.timing")?;
    let bounce_end = easing_fraction(p, "bounceEnd", "animation.timing")?;
    let (sw, sh) = slide_extent(s)?;
    each_target(s, p, |a| {
        if let Some(x) = start {
            a.start = x;
        }
        if let Some(x) = dur {
            // A keyframes effect's keys stretch with it, so the motion still ends at its last key.
            if a.effect == KEYFRAMES_EFFECT && a.duration_ms > 0 {
                let k = f64::from(x) / f64::from(a.duration_ms);
                for key in &mut a.keyframes {
                    key.at_ms = (f64::from(key.at_ms) * k).round().min(f64::from(MAX_KEY_MS)) as u32;
                }
                // Keys squeezed onto one time keep the later one (its actions too, merged).
                let mut merged: Vec<Keyframe> = Vec::with_capacity(a.keyframes.len());
                for key in a.keyframes.drain(..) {
                    match merged.last_mut() {
                        Some(last) if last.at_ms == key.at_ms => {
                            if last.actions.len() + key.actions.len() > MAX_KEY_ACTIONS {
                                return Err(bad(
                                    "animation.timing",
                                    format!("this duration puts more than {MAX_KEY_ACTIONS} actions on the keyframe at {} ms", key.at_ms),
                                ));
                            }
                            let mut actions = std::mem::take(&mut last.actions);
                            actions.extend(key.actions.iter().cloned());
                            *last = Keyframe { actions, ..key };
                        }
                        _ => merged.push(key),
                    }
                }
                a.keyframes = merged;
                a.path = Some(keyframes_path(&a.keyframes, sw, sh));
            }
            a.duration_ms = x;
        }
        if let Some(x) = delay {
            a.delay_ms = x;
        }
        if let Some(x) = repeat {
            a.repeat = x;
        }
        if let Some(x) = rewind {
            a.rewind = x;
        }
        if let Some(t) = trigger {
            a.trigger = t;
        }
        if let Some(x) = smooth_start {
            a.smooth_start = x;
        }
        if let Some(x) = smooth_end {
            a.smooth_end = x;
        }
        if let Some(x) = bounce_end {
            a.bounce_end = x;
        }
        Ok(())
    })
}

fn options(s: &mut Session, p: &Value) -> Result<Value> {
    let option = str_param(p, "option").map(String::from);
    let build_mode = p
        .get("textBuild")
        .filter(|v| !v.is_null())
        .map(|v| match v.as_str() {
            Some("asOne") => Ok(TextBuild::AsOne),
            Some("byParagraph") => Ok(TextBuild::ByParagraph),
            Some("byWord") => Ok(TextBuild::ByWord),
            Some("byLetter") => Ok(TextBuild::ByLetter),
            _ => Err(bad("animation.options", format!("`textBuild` must be asOne, byParagraph, byWord or byLetter, not {v}"))),
        })
        .transpose()?;
    let path = path_param(p, slide_extent(s)?)?;
    each_target(s, p, |a| {
        if let (Some(path), AnimClass::Path) = (&path, a.class) {
            a.path = Some(path.clone());
        }
        if let Some(o) = &option {
            // Each target takes the option in its own effect's terms; one it has no such
            // option for keeps its own.
            let allowed = animation_info(&a.effect, a.class).map(|i| i.5).unwrap_or(&[]);
            if let Some(o) = resolve_option(allowed, o) {
                if a.class == AnimClass::Path && path.is_none() {
                    a.path = Some(default_path(&a.effect, &o));
                }
                a.option = o;
            }
        }
        if let Some(b) = build_mode {
            a.text_build = b;
        }
        Ok(())
    })
}

/// Longest time a keyframe can sit at, matching `animation.timing`'s clamp.
const MAX_KEY_MS: u32 = 600_000;

fn key_ms(p: &Value, key: &str, cmd: &str) -> Result<u32> {
    let v = p.get(key).ok_or_else(|| bad(cmd, format!("missing `{key}` (milliseconds)")))?;
    let ms = v.as_f64().filter(|v| v.is_finite() && *v >= 0.0).ok_or_else(|| bad(cmd, format!("`{key}` is not a time in milliseconds: {v}")))?;
    Ok(ms.round().min(f64::from(MAX_KEY_MS)) as u32)
}

/// Run `f` on every keyframes effect `p` points at (`index`, else the selected shapes'), then
/// sort its keys, stretch the effect to its last key and rebuild its motion path.
fn each_keyed(s: &mut Session, p: &Value, cmd: &str, f: impl Fn(&mut Vec<Keyframe>) -> Result<()>) -> Result<Value> {
    let index = opt_usize_param(p, "index", cmd)?;
    let ids = if index.is_none() { targets(s, p)? } else { vec![] };
    let (sw, sh) = slide_extent(s)?;
    s.edit(|doc, sel| {
        let sl = Arc::make_mut(doc.slides.get_mut(sel.slide).ok_or_else(|| bad(cmd, "no slide"))?);
        if let Some(i) = index {
            let a = sl.animations.get(i).ok_or_else(|| bad(cmd, "no such animation"))?;
            if a.effect != KEYFRAMES_EFFECT {
                return Err(bad(cmd, format!("animation {i} is `{}`, not a keyframes effect", a.effect)));
            }
        }
        let mut out = vec![];
        for (k, a) in sl.animations.iter_mut().enumerate() {
            let hit = index == Some(k) || (index.is_none() && ids.contains(&a.shape));
            if !hit || a.effect != KEYFRAMES_EFFECT {
                continue;
            }
            f(&mut a.keyframes)?;
            a.keyframes.sort_by_key(|k| k.at_ms);
            a.duration_ms = a.keyframes.last().map_or(0, |k| k.at_ms);
            a.path = Some(keyframes_path(&a.keyframes, sw, sh));
            out.push(json!({"index": k, "durationMs": a.duration_ms, "keyframes": a.keyframes}));
        }
        if out.is_empty() {
            return Err(bad(
                cmd,
                "no keyframes effect to change (add one with animation.add {effect: keyframes}, then select its shape or give `index`)",
            ));
        }
        Ok(json!({"changed": out.len(), "effects": out}))
    })
}

fn keyframe_set(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "animation.keyframe";
    let at = key_ms(p, "at", CMD)?;
    let ease = match str_param(p, "ease") {
        Some(e) => Some(KeyEase::parse(e).ok_or_else(|| bad(CMD, format!("`ease` is not one of linear, easeIn, easeOut, easeInOut, hold: {e}")))?),
        None => None,
    };
    // A number the slide can hold: offsets within a million points, scales and opacities as given.
    let num = |key: &str, lo: f64, hi: f64| -> Result<Option<f64>> {
        match p.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => f64_param(p, key)
                .filter(|x| (lo..=hi).contains(x))
                .map(Some)
                .ok_or_else(|| bad(CMD, format!("`{key}` must be a number in {lo}..={hi}: {v}"))),
        }
    };
    let (x, y) = (num("x", -1.0e6, 1.0e6)?, num("y", -1.0e6, 1.0e6)?);
    let scale = num("scale", -100.0, 100.0)?;
    let (sx, sy) = (num("scaleX", -100.0, 100.0)?.or(scale), num("scaleY", -100.0, 100.0)?.or(scale));
    let rotate = num("rotate", -1.0e5, 1.0e5)?;
    let opacity = num("opacity", 0.0, 1.0)?;
    each_keyed(s, p, CMD, |keys| {
        // A new key holds what the shape shows there, so adding one changes nothing yet.
        let i = key_at(keys, at, CMD)?;
        let Some(k) = keys.get_mut(i) else { return Ok(()) };
        k.x = x.unwrap_or(k.x);
        k.y = y.unwrap_or(k.y);
        k.scale_x = sx.unwrap_or(k.scale_x);
        k.scale_y = sy.unwrap_or(k.scale_y);
        k.rotate = rotate.unwrap_or(k.rotate);
        k.opacity = opacity.unwrap_or(k.opacity);
        k.ease = ease.unwrap_or(k.ease);
        Ok(())
    })
}

/// The keyframe the shape shows `at` ms in, taking the easing of the key before it.
fn key_now(keys: &[Keyframe], at: u32) -> Keyframe {
    let st = deckcraft_anim::keyframe_state(keys, f64::from(at));
    let ease = keys.iter().rev().find(|k| k.at_ms <= at).map_or(KeyEase::Linear, |k| k.ease);
    Keyframe {
        at_ms: at,
        x: st.offset_x,
        y: st.offset_y,
        scale_x: st.scale_x,
        scale_y: st.scale_y,
        rotate: st.rotate,
        opacity: st.opacity,
        ease,
        actions: Vec::new(),
    }
}

/// The keyframe at `at`, added (from where the shape is then) when missing.
fn key_at(keys: &mut Vec<Keyframe>, at: u32, cmd: &str) -> Result<usize> {
    if let Some(i) = keys.iter().position(|k| k.at_ms == at) {
        return Ok(i);
    }
    if keys.len() >= MAX_KEYFRAMES {
        return Err(bad(cmd, format!("an effect keeps at most {MAX_KEYFRAMES} keyframes")));
    }
    keys.push(key_now(keys, at));
    Ok(keys.len() - 1)
}

/// The action `p` describes, checked against the gallery and the slide's shapes.
fn action_param(s: &Session, p: &Value, cmd: &str) -> Result<KeyAction> {
    let effect = str_param(p, "effect").ok_or_else(|| bad(cmd, "missing `effect`"))?;
    let Some(info) = ANIMATIONS.iter().find(|a| a.0 == effect && !matches!(a.2, AnimClass::Path)) else {
        return Err(bad(cmd, format!("`{effect}` is not an entrance, emphasis, exit or media effect (animation.list)")));
    };
    // A keyframe can start a sound or video; pausing or stopping one from a keyframe is not supported.
    if info.2 == AnimClass::Media && effect != "play" {
        return Err(bad(cmd, format!("a keyframe can play media but not `{effect}` it")));
    }
    let shape = id_param(p, "shape", cmd)?;
    if let Some(id) = shape
        && s.doc()?.current_slide().is_none_or(|sl| deckcraft_model::find_shape(&sl.shapes, id).is_none())
    {
        return Err(bad(cmd, format!("no shape {id} on this slide")));
    }
    let duration_ms = p.get("duration").and_then(Value::as_u64).map(|v| v.min(600_000) as u32);
    Ok(KeyAction { shape, effect: effect.to_string(), duration_ms })
}

fn push_actions(keys: &mut Vec<Keyframe>, at: u32, actions: &[KeyAction], cmd: &str) -> Result<()> {
    let i = key_at(keys, at, cmd)?;
    let Some(k) = keys.get_mut(i) else { return Ok(()) };
    if k.actions.len() + actions.len() > MAX_KEY_ACTIONS {
        return Err(bad(cmd, format!("a keyframe keeps at most {MAX_KEY_ACTIONS} effects")));
    }
    k.actions.extend_from_slice(actions);
    Ok(())
}

fn keyframe_action(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "animation.keyframeAction";
    let at = key_ms(p, "at", CMD)?;
    let action = action_param(s, p, CMD)?;
    each_keyed(s, p, CMD, |keys| push_actions(keys, at, std::slice::from_ref(&action), CMD))
}

fn keyframe_action_remove(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "animation.keyframeActionRemove";
    let at = key_ms(p, "at", CMD)?;
    let n = usize_param(p, "action").ok_or_else(|| bad(CMD, "missing `action` (its 0-based place on the keyframe)"))?;
    each_keyed(s, p, CMD, |keys| {
        let k = keys.iter_mut().find(|k| k.at_ms == at).ok_or_else(|| bad(CMD, format!("no keyframe at {at} ms")))?;
        if n >= k.actions.len() {
            return Err(bad(CMD, format!("the keyframe at {at} ms has no effect {n}")));
        }
        k.actions.remove(n);
        Ok(())
    })
}

fn keyframe_media(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "animation.keyframeMedia";
    let at = key_ms(p, "at", CMD)?;
    let kind = str_param(p, "kind").ok_or_else(|| bad(CMD, "missing `kind` (picture, video or audio)"))?;
    let insert = match kind {
        "picture" => "insert.picture",
        "video" => "insert.video",
        "audio" => "insert.audio",
        other => return Err(bad(CMD, format!("`kind` must be picture, video or audio: {other}"))),
    };
    // The keyframes effect is found before the insert selects the new shape.
    let index = match opt_usize_param(p, "index", CMD)? {
        Some(i) => i,
        None => {
            let ids = targets(s, p)?;
            let sl = s.doc()?.current_slide().ok_or_else(|| bad(CMD, "no slide"))?;
            sl.animations
                .iter()
                .position(|a| a.effect == KEYFRAMES_EFFECT && ids.contains(&a.shape))
                .ok_or_else(|| bad(CMD, "select a shape with a keyframes effect or give `index`"))?
        }
    };
    if s.doc()?.current_slide().and_then(|sl| sl.animations.get(index)).is_none_or(|a| a.effect != KEYFRAMES_EFFECT) {
        return Err(bad(CMD, format!("animation {index} is not a keyframes effect")));
    }
    let selected = s.doc()?.selection.shapes.clone();
    let mut params = p.clone();
    if let Some(o) = params.as_object_mut() {
        for key in ["at", "kind", "index", "ids", "id"] {
            o.remove(key);
        }
    }
    let inserted = s.execute(insert, &params)?;
    let id = inserted.get("id").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).map(deckcraft_model::ShapeId);
    let Some(id) = id else { return Err(bad(CMD, "the insert gave no shape id")) };
    let action = |effect: &str| KeyAction { shape: Some(id), effect: effect.into(), duration_ms: None };
    let actions = match kind {
        "picture" => vec![action("fade")],
        "video" => vec![action("fade"), action("play")],
        _ => vec![action("play")],
    };
    let out = each_keyed(s, &json!({"index": index}), CMD, |keys| push_actions(keys, at, &actions, CMD))?;
    // Keep working on the keyframed shape.
    s.select(|_, sel| {
        sel.shapes = selected.clone();
        sel.text = None;
    })?;
    Ok(json!({"id": id, "effects": out["effects"]}))
}

fn keyframe_remove(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "animation.keyframeRemove";
    let at = key_ms(p, "at", CMD)?;
    each_keyed(s, p, CMD, |keys| {
        let i = keys.iter().position(|k| k.at_ms == at).ok_or_else(|| bad(CMD, format!("no keyframe at {at} ms")))?;
        if keys.len() <= 1 {
            return Err(bad(CMD, "a keyframes effect keeps at least one keyframe (remove the effect instead)"));
        }
        keys.remove(i);
        Ok(())
    })
}

fn keyframe_move(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "animation.keyframeMove";
    let (at, to) = (key_ms(p, "at", CMD)?, key_ms(p, "to", CMD)?);
    each_keyed(s, p, CMD, |keys| {
        let i = keys.iter().position(|k| k.at_ms == at).ok_or_else(|| bad(CMD, format!("no keyframe at {at} ms")))?;
        let mut k = keys.remove(i);
        k.at_ms = to;
        keys.retain(|o| o.at_ms != to);
        keys.push(k);
        Ok(())
    })
}

fn clear(s: &mut Session, p: &Value) -> Result<Value> {
    let i = match opt_usize_param(p, "index", "animation.clear")? {
        Some(i) => i,
        None => s.doc()?.selection.slide,
    };
    if i >= s.doc()?.doc.slides.len() {
        return Err(bad("animation.clear", "no such slide"));
    }
    s.edit(|doc, _| {
        if let Some(sl) = doc.slides.get_mut(i) {
            Arc::make_mut(sl).animations.clear();
        }
        Ok(())
    })?;
    ok()
}

fn list(_s: &mut Session, _p: &Value) -> Result<Value> {
    Ok(Value::Array(ANIMATIONS.iter().map(|a| json!({"id": a.0, "label": a.1, "class": a.2.xml(), "options": a.5})).collect()))
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let i = usize_param(p, "slide").unwrap_or(st.selection.slide);
    let sl = st.doc.slides.get(i).ok_or_else(|| bad("animation.get", "no such slide"))?;
    Ok(serde_json::to_value(&sl.animations).unwrap_or_default())
}

fn painter_enabled(s: &Session) -> std::result::Result<(), String> {
    if s.anim_painter.is_some() { Ok(()) } else { has_selection(s) }
}

fn painter_pick(s: &mut Session, p: &Value) -> Result<Value> {
    if p.get("on").and_then(Value::as_bool) == Some(false) {
        s.anim_painter = None;
        return Ok(json!({"armed": false}));
    }
    let st = s.doc()?;
    let id = id_param(p, "id", "animation.painter")?
        .or_else(|| st.selection.shapes.first().copied())
        .ok_or_else(|| bad("animation.painter", "select an animated shape first"))?;
    let sl = st.current_slide().ok_or_else(|| bad("animation.painter", "no slide"))?;
    let anims: Vec<Animation> = sl.animations.iter().filter(|a| a.shape == id).cloned().collect();
    if anims.is_empty() {
        return Err(bad("animation.painter", format!("shape {id} has no animations to copy")));
    }
    let sticky = bool_or(p, "sticky", false);
    let count = anims.len();
    s.anim_painter = Some((anims, sticky));
    Ok(json!({"armed": true, "count": count}))
}

fn painter_apply(s: &mut Session, p: &Value) -> Result<Value> {
    let Some((painted, sticky)) = s.anim_painter.clone() else {
        return Err(bad("animation.painterApply", "pick animations with the Animation Painter first"));
    };
    if !sticky {
        s.anim_painter = None;
    }
    let ids = targets(s, p)?;
    if ids.is_empty() {
        return Err(bad("animation.painterApply", "no target shapes selected"));
    }
    s.edit(|doc, sel| {
        let sl = Arc::make_mut(doc.slides.get_mut(sel.slide).ok_or_else(|| bad("animation.painterApply", "no slide"))?);
        // As in PowerPoint, painting replaces the target's own animations (painting a shape onto
        // itself doesn't double them). A paragraph effect keeps its paragraph only if the target
        // has that paragraph; otherwise it animates the whole shape.
        sl.animations.retain(|a| !ids.contains(&a.shape));
        let mut added = 0;
        for id in &ids {
            let paras = deckcraft_model::find_shape(&sl.shapes, *id).and_then(|sh| sh.text.as_ref()).map_or(0, |t| t.paragraphs.len());
            for a in &painted {
                let mut cloned = a.clone();
                cloned.shape = *id;
                if cloned.paragraph.is_some_and(|i| i as usize >= paras) {
                    cloned.paragraph = None;
                }
                sl.animations.push(cloned);
                added += 1;
            }
        }
        Ok(json!({"applied": added}))
    })
}

#[cfg(test)]
mod tests {
    use super::resolve_option;

    #[test]
    fn direction_words_resolve_to_codes() {
        let fly = &["b", "lb", "l", "lt", "t", "rt", "r", "rb"][..];
        assert_eq!(resolve_option(fly, "fromBottom").as_deref(), Some("b"));
        assert_eq!(resolve_option(fly, "bottom").as_deref(), Some("b"));
        assert_eq!(resolve_option(fly, "fromTopLeft").as_deref(), Some("lt"));
        assert_eq!(resolve_option(fly, "fromBottomRight").as_deref(), Some("rb"));
        assert_eq!(resolve_option(fly, "lt").as_deref(), Some("lt"));
        assert_eq!(resolve_option(fly, "sideways"), None);
        assert_eq!(resolve_option(fly, "fromBottomTopLeft"), None);
        let wipe = &["r", "l", "u", "d", "ru", "lu", "rd", "ld"][..];
        assert_eq!(resolve_option(wipe, "fromBottom").as_deref(), Some("d"));
        assert_eq!(resolve_option(wipe, "upRight").as_deref(), Some("ru"));
        let split = &["horzIn", "horzOut", "vertIn", "vertOut"][..];
        assert_eq!(resolve_option(split, "HorzIn").as_deref(), Some("horzIn"));
        assert_eq!(resolve_option(&[], "anything").as_deref(), Some("anything"));
    }

    use super::*;

    fn keyframed() -> crate::Result<Session> {
        let mut s = Session::with_new();
        s.execute("shape.insert", &json!({"preset": "rect"}))?;
        s.execute("animation.add", &json!({"effect": "keyframes"}))?;
        Ok(s)
    }

    fn keys(s: &Session) -> Vec<Keyframe> {
        s.doc().ok().and_then(|d| d.current_slide().map(|sl| sl.animations[0].keyframes.clone())).unwrap_or_default()
    }

    #[test]
    fn keyframes_are_added_where_the_shape_already_is_and_then_changed() -> crate::Result<()> {
        let mut s = keyframed()?;
        s.execute("animation.keyframe", &json!({"at": 2000, "x": 400, "rotate": 180}))?;
        let before = deckcraft_anim::keyframe_state(&keys(&s), 1000.0);
        s.execute("animation.keyframe", &json!({"at": 1000}))?;
        let k = keys(&s);
        assert_eq!(deckcraft_anim::keyframe_state(&k, 1000.0), before, "a new key keeps the motion as it was");
        assert!(k.windows(2).all(|w| w[0].at_ms < w[1].at_ms), "keys stay in time order");
        s.execute("animation.keyframe", &json!({"at": 1000, "y": -100, "ease": "easeInOut"}))?;
        assert!(deckcraft_anim::keyframe_state(&keys(&s), 1000.0).offset_y < 0.0);
        let a = s.doc()?.current_slide().map(|sl| sl.animations[0].clone()).ok_or_else(|| bad("test", "no slide"))?;
        assert!(a.duration_ms >= 2000, "the effect lasts until its last key");
        assert!(a.path.is_some_and(|p| p.contains('L')), "the motion path follows the keys for files");
        Ok(())
    }

    #[test]
    fn keyframes_move_and_remove_but_one_always_stays() -> crate::Result<()> {
        let mut s = keyframed()?;
        s.execute("animation.keyframe", &json!({"at": 800, "x": 50}))?;
        s.execute("animation.keyframeMove", &json!({"at": 800, "to": 3000}))?;
        let k = keys(&s);
        assert!(k.iter().any(|k| k.at_ms == 3000 && k.x > 0.0) && !k.iter().any(|k| k.at_ms == 800));
        while keys(&s).len() > 1 {
            let at = keys(&s)[0].at_ms;
            s.execute("animation.keyframeRemove", &json!({"at": at}))?;
        }
        let at = keys(&s)[0].at_ms;
        assert!(s.execute("animation.keyframeRemove", &json!({"at": at})).is_err());
        assert!(s.execute("animation.keyframeRemove", &json!({"at": 12345})).is_err(), "no key there");
        Ok(())
    }

    #[test]
    fn keyframe_effects_and_media_land_on_their_keyframe() -> crate::Result<()> {
        let mut s = keyframed()?;
        let other = s.execute("shape.insert", &json!({"preset": "ellipse"}))?["id"].as_u64().unwrap_or_default();
        s.execute("edit.select", &json!({"ids": [keys_shape(&s)]}))?;
        s.execute("animation.keyframeAction", &json!({"index": 0, "at": 700, "effect": "pulse"}))?;
        s.execute("animation.keyframeAction", &json!({"index": 0, "at": 700, "effect": "fade", "shape": other}))?;
        let k = keys(&s).into_iter().find(|k| k.at_ms == 700).expect("a key was added for the action");
        assert_eq!(k.actions.len(), 2);
        assert!(s.execute("animation.keyframeAction", &json!({"index": 0, "at": 700, "effect": "lines"})).is_err(), "a motion path is no key effect");
        assert!(s.execute("animation.keyframeAction", &json!({"index": 0, "at": 700, "effect": "fade", "shape": 99_999})).is_err());
        s.execute("animation.keyframeActionRemove", &json!({"index": 0, "at": 700, "action": 0}))?;
        assert_eq!(keys(&s).into_iter().find(|k| k.at_ms == 700).map(|k| k.actions.len()), Some(1));
        // A picture added at a keyframe fades in there, and the keyframed shape stays selected.
        let png = crate::cmd::base64_encode(&tiny_png());
        let r = s.execute("animation.keyframeMedia", &json!({"index": 0, "at": 1500, "kind": "picture", "data": png, "name": "p.png"}))?;
        let pic = r["id"].as_u64().unwrap_or_default();
        let k = keys(&s).into_iter().find(|k| k.at_ms == 1500).expect("a key for the picture");
        assert!(k.actions.iter().any(|a| a.shape.map(|id| u64::from(id.0)) == Some(pic) && a.effect == "fade"));
        assert_eq!(s.doc()?.selection.shapes, vec![deckcraft_model::ShapeId(keys_shape(&s) as u32)]);
        Ok(())
    }

    fn keys_shape(s: &Session) -> u64 {
        s.doc().ok().and_then(|d| d.current_slide().map(|sl| u64::from(sl.animations[0].shape.0))).unwrap_or_default()
    }

    fn tiny_png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 30, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        let _ = image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png);
        out.into_inner()
    }

    #[test]
    fn retiming_a_keyframes_effect_stretches_its_keys() -> crate::Result<()> {
        let mut s = keyframed()?;
        s.execute("animation.keyframe", &json!({"index": 0, "at": 2000, "x": 400}))?;
        let end_before = deckcraft_anim::keyframe_state(&keys(&s), 2000.0).offset_x;
        s.execute("animation.timing", &json!({"index": 0, "duration": 1000}))?;
        let k = keys(&s);
        let last = k.last().map(|k| k.at_ms).unwrap_or_default();
        assert!(last <= 1000, "the last key moves inside the shorter effect: {last}");
        assert_eq!(deckcraft_anim::keyframe_state(&k, f64::from(last)).offset_x, end_before, "the motion still ends where it did");
        Ok(())
    }

    #[test]
    fn retiming_that_merges_keys_redraws_the_motion_path_through_the_kept_ones() -> crate::Result<()> {
        let mut s = keyframed()?;
        s.execute("animation.keyframe", &json!({"index": 0, "at": 1, "x": 100}))?;
        s.execute("animation.keyframe", &json!({"index": 0, "at": 2000, "x": 200}))?;
        s.execute("animation.timing", &json!({"index": 0, "duration": 500}))?;
        let doc = s.doc()?;
        let size = &doc.doc.slide_size;
        let a = &doc.current_slide().ok_or_else(|| bad("test", "no slide"))?.animations[0];
        assert!(a.keyframes.len() < 3, "the two first keys fell on one time");
        assert_eq!(a.path, Some(keyframes_path(&a.keyframes, size.width, size.height)), "the exported path goes through the kept keys");
        Ok(())
    }

    #[test]
    fn retiming_that_would_overfill_a_merged_key_is_refused_and_changes_nothing() -> crate::Result<()> {
        let mut s = keyframed()?;
        s.execute("animation.keyframe", &json!({"index": 0, "at": 1}))?;
        for at in [0, 1] {
            for _ in 0..=MAX_KEY_ACTIONS / 2 {
                s.execute("animation.keyframeAction", &json!({"index": 0, "at": at, "effect": "pulse"}))?;
            }
        }
        let before = keys(&s);
        assert!(s.execute("animation.timing", &json!({"index": 0, "duration": 500})).is_err(), "no action is dropped");
        assert_eq!(keys(&s), before, "the effect keeps its keys and actions");
        Ok(())
    }

    #[test]
    fn a_keyframe_plays_media_but_does_not_pause_or_stop_it() -> crate::Result<()> {
        let mut s = keyframed()?;
        assert!(s.execute("animation.keyframeAction", &json!({"index": 0, "at": 500, "effect": "pause"})).is_err());
        assert!(s.execute("animation.keyframeAction", &json!({"index": 0, "at": 500, "effect": "stop"})).is_err());
        Ok(())
    }

    #[test]
    fn a_duplicated_slide_points_its_keyframe_actions_at_its_own_shapes() -> crate::Result<()> {
        let mut s = keyframed()?;
        let other = s.execute("shape.insert", &json!({"preset": "ellipse"}))?["id"].as_u64().unwrap_or_default();
        s.execute("animation.keyframeAction", &json!({"index": 0, "at": 700, "effect": "fade", "shape": other}))?;
        s.execute("slide.duplicate", &json!({}))?;
        let doc = s.doc()?;
        let copy = doc.current_slide().ok_or_else(|| bad("test", "no slide"))?;
        let target = copy.animations[0].keyframes.iter().flat_map(|k| &k.actions).find_map(|a| a.shape).expect("the copy keeps the action");
        assert_ne!(u64::from(target.0), other, "the action follows the copied shape");
        assert!(deckcraft_model::find_shape(&copy.shapes, target).is_some(), "and that shape is on the copied slide");
        Ok(())
    }

    #[test]
    fn keyframe_commands_refuse_other_effects_and_bad_numbers() -> crate::Result<()> {
        let mut s = keyframed()?;
        s.execute("animation.add", &json!({"effect": "fade"}))?;
        assert!(s.execute("animation.keyframe", &json!({"index": 1, "at": 100})).is_err(), "fade has no keyframes");
        for bad_params in [json!({"at": -5}), json!({"at": "soon"}), json!({}), json!({"at": 10, "opacity": 2}), json!({"at": 10, "ease": "wobbly"})]
        {
            assert!(s.execute("animation.keyframe", &bad_params).is_err(), "{bad_params} should be refused");
        }
        Ok(())
    }

    #[test]
    fn add_and_timing_set_animation_easing_without_resetting_omitted_values() {
        let mut s = Session::with_new();
        let id = shape(&mut s);
        s.execute("animation.add", &json!({"effect": "float", "ids": [id], "smoothStart": 0.25, "smoothEnd": 0.5, "bounceEnd": 0.1})).unwrap();
        let anims = s.execute("animation.get", &json!({})).unwrap();
        assert_eq!(anims[0]["smoothStart"], 0.25);
        assert_eq!(anims[0]["smoothEnd"], 0.5);
        assert_eq!(anims[0]["bounceEnd"], 0.1);

        s.execute("animation.timing", &json!({"index": 0, "smoothEnd": 0, "bounceEnd": 0.75})).unwrap();
        assert!(s.execute("animation.timing", &json!({"index": 0, "smoothStart": 0.5, "bounceEnd": 1.1})).is_err());
        let anims = s.execute("animation.get", &json!({})).unwrap();
        assert_eq!(anims[0]["smoothStart"], 0.25);
        assert_eq!(anims[0]["smoothEnd"], 0.0);
        assert_eq!(anims[0]["bounceEnd"], 0.75);

        let bytes = deckcraft_pptx::export(&s.doc().unwrap().doc).unwrap();
        let reopened = deckcraft_pptx::import(&bytes).unwrap();
        let effect = &reopened.slides[0].animations[0];
        assert_eq!((effect.smooth_start, effect.smooth_end, effect.bounce_end), (0.25, 0.0, 0.75));
    }

    #[test]
    fn an_armed_animation_painter_can_disarm_without_a_source_but_cannot_rearm() -> crate::Result<()> {
        let mut s = Session::with_new();
        let source = s.execute("shape.insert", &json!({"preset": "rect"}))?["id"].clone();
        s.execute("animation.add", &json!({"effect": "fade"}))?;
        s.execute("animation.painter", &json!({"sticky": true}))?;
        s.select(|_, sel| {
            sel.shapes.clear();
            sel.text = None;
        })?;
        assert!(s.execute("animation.painter", &json!({})).is_err());
        assert!(s.anim_painter.is_some());
        s.execute("animation.painter", &json!({"on": false, "id": "invalid"}))?;
        assert!(s.anim_painter.is_none(), "disarming precedes even explicit source validation");
        assert!(s.execute("animation.painter", &json!({})).is_err());
        s.execute("animation.painter", &json!({"id": source}))?;
        assert!(s.anim_painter.is_some(), "an explicit animated source needs no selection");
        s.execute("animation.painter", &json!({"on": false}))?;
        s.execute("animation.clear", &json!({}))?;
        assert!(s.execute("animation.painter", &json!({"id": source})).is_err());
        assert!(s.anim_painter.is_none());
        Ok(())
    }

    #[test]
    fn clear_rejects_invalid_index() {
        let mut s = Session::with_new();
        let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 10.0, 100.0, 100.0]})).unwrap();
        let id = r.get("id").unwrap().as_u64().unwrap();
        s.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [id]})).unwrap();
        for bad_index in [json!(-1), json!(1.5)] {
            assert!(s.execute("animation.clear", &json!({"index": bad_index})).is_err());
            let left = s.execute("animation.get", &json!({})).unwrap();
            assert_eq!(left.as_array().unwrap().len(), 1);
        }
    }

    #[test]
    fn animation_painter_copies_effects_between_shapes() {
        let mut s = Session::with_new();
        // Insert two shapes
        let s1 = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 10.0, 100.0, 100.0]})).unwrap();
        let id1 = s1.get("id").unwrap().as_u64().unwrap();
        let s2 = s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [150.0, 10.0, 100.0, 100.0]})).unwrap();
        let id2 = s2.get("id").unwrap().as_u64().unwrap();

        // Add 2 animations to shape 1: fade (entrance) and spin (emphasis)
        s.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [id1]})).unwrap();
        s.execute("animation.add", &json!({"effect": "spin", "class": "emphasis", "ids": [id1]})).unwrap();

        // Shape 2 initially has no animations
        let anims_before = s.execute("animation.get", &json!({})).unwrap();
        let arr_before = anims_before.as_array().unwrap();
        assert_eq!(arr_before.len(), 2);
        assert!(arr_before.iter().all(|a| a.get("shape").unwrap().as_u64().unwrap() == id1));

        // Pick animations from shape 1
        s.select(|_, sel| {
            sel.shapes = vec![deckcraft_model::ShapeId(id1 as u32)];
        })
        .unwrap();
        let res = s.execute("animation.painter", &json!({})).unwrap();
        assert_eq!(res.get("armed").unwrap().as_bool(), Some(true));
        assert_eq!(res.get("count").unwrap().as_u64(), Some(2));
        assert!(s.anim_painter.is_some());

        // Apply animations to shape 2
        s.select(|_, sel| {
            sel.shapes = vec![deckcraft_model::ShapeId(id2 as u32)];
        })
        .unwrap();
        let applied = s.execute("animation.painterApply", &json!({})).unwrap();
        assert_eq!(applied.get("applied").unwrap().as_u64(), Some(2));

        // Single-click should disarm the painter
        assert!(s.anim_painter.is_none());

        // Painting again replaces shape 2's animations instead of adding to them; undo restores.
        s.execute("animation.painter", &json!({"id": id1})).unwrap();
        s.execute("animation.painterApply", &json!({"ids": [id2]})).unwrap();
        let count_on = |s: &mut Session, id: u64| {
            let all = s.execute("animation.get", &json!({})).unwrap();
            all.as_array().unwrap().iter().filter(|a| a.get("shape").unwrap().as_u64().unwrap() == id).count()
        };
        assert_eq!(count_on(&mut s, id2), 2);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(count_on(&mut s, id2), 2, "undo restores the first painting");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(count_on(&mut s, id2), 0, "undo removes the painted animations");
        s.execute("edit.redo", &json!({})).unwrap();

        // Verify shape 2 now has the 2 animations cloned
        let anims_after = s.execute("animation.get", &json!({})).unwrap();
        let arr_after = anims_after.as_array().unwrap();
        assert_eq!(arr_after.len(), 4);
        let s2_anims: Vec<_> = arr_after.iter().filter(|a| a.get("shape").unwrap().as_u64().unwrap() == id2).collect();
        assert_eq!(s2_anims.len(), 2);
        assert_eq!(s2_anims[0].get("effect").unwrap().as_str(), Some("fade"));
        assert_eq!(s2_anims[1].get("effect").unwrap().as_str(), Some("spin"));

        // Picking from shape with no animations returns an error
        s.execute("animation.clear", &json!({})).unwrap();
        let err = s.execute("animation.painter", &json!({"id": id1}));
        assert!(err.is_err());
    }

    #[test]
    fn animation_painter_sticky_mode() {
        let mut s = Session::with_new();
        let s1 = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 10.0, 100.0, 100.0]})).unwrap();
        let id1 = s1.get("id").unwrap().as_u64().unwrap();
        let s2 = s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [150.0, 10.0, 100.0, 100.0]})).unwrap();
        let id2 = s2.get("id").unwrap().as_u64().unwrap();
        let s3 = s.execute("shape.insert", &json!({"preset": "roundRect", "rect": [300.0, 10.0, 100.0, 100.0]})).unwrap();
        let id3 = s3.get("id").unwrap().as_u64().unwrap();

        s.execute("animation.add", &json!({"effect": "zoom", "class": "entrance", "ids": [id1]})).unwrap();

        // Pick with sticky = true
        s.execute("animation.painter", &json!({"id": id1, "sticky": true})).unwrap();
        assert!(s.anim_painter.is_some());

        // Apply to shape 2 - painter remains armed
        s.execute("animation.painterApply", &json!({"ids": [id2]})).unwrap();
        assert!(s.anim_painter.is_some());

        // Apply to shape 3 - painter still armed
        s.execute("animation.painterApply", &json!({"ids": [id3]})).unwrap();
        assert!(s.anim_painter.is_some());
    }

    fn setup_triggers() -> (Session, [u64; 4]) {
        let mut s = Session::with_new();
        let mut ids = [0u64; 4];
        for (slot, x) in ids.iter_mut().zip([10.0, 150.0, 300.0, 450.0]) {
            let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [x, 10.0, 100.0, 100.0]})).unwrap();
            *slot = r.get("id").unwrap().as_u64().unwrap();
        }
        (s, ids)
    }

    fn triggers(s: &Session) -> Vec<Option<deckcraft_model::ShapeId>> {
        s.doc().unwrap().current_slide().unwrap().animations.iter().map(|x| x.trigger).collect()
    }

    #[test]
    fn deleting_a_trigger_shape_clears_the_trigger() {
        let (mut s, [a, b, c, d]) = setup_triggers();
        let id = |v: u64| Some(deckcraft_model::ShapeId(v as u32));
        s.execute("animation.add", &json!({"effect": "fade", "ids": [a]})).unwrap();
        s.execute("animation.add", &json!({"effect": "fade", "ids": [d]})).unwrap();
        s.execute("animation.timing", &json!({"index": 0, "trigger": b})).unwrap();
        s.execute("animation.timing", &json!({"index": 1, "trigger": c})).unwrap();
        assert_eq!(triggers(&s), vec![id(b), id(c)]);

        s.execute("edit.delete", &json!({"ids": [b]})).unwrap();
        assert_eq!(triggers(&s), vec![None, id(c)], "only the deleted trigger is cleared");
        assert_eq!(s.doc().unwrap().current_slide().unwrap().animations.len(), 2, "the animated shapes keep their effects");
    }

    #[test]
    fn deleting_a_group_clears_triggers_of_its_children() {
        let (mut s, [a, b, c, _]) = setup_triggers();
        let g = s.execute("arrange.group", &json!({"ids": [b, c]})).unwrap().get("id").unwrap().as_u64().unwrap();
        s.execute("animation.add", &json!({"effect": "fade", "ids": [a]})).unwrap();
        s.execute("animation.timing", &json!({"index": 0, "trigger": b})).unwrap();
        assert_eq!(triggers(&s), vec![Some(deckcraft_model::ShapeId(b as u32))]);

        s.execute("edit.delete", &json!({"ids": [g]})).unwrap();
        assert_eq!(triggers(&s), vec![None], "the trigger was inside the deleted group");
        assert_eq!(s.doc().unwrap().current_slide().unwrap().animations.len(), 1);
    }

    #[test]
    fn invalid_index_is_an_error_not_the_selection() {
        let mut s = Session::with_new();
        let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 10.0, 100.0, 100.0]})).unwrap();
        let id = r.get("id").unwrap().as_u64().unwrap();
        s.execute("animation.add", &json!({"effect": "fade", "class": "entrance", "ids": [id]})).unwrap();
        s.select(|_, sel| {
            sel.shapes = vec![deckcraft_model::ShapeId(id as u32)];
        })
        .unwrap();
        for bad_index in [json!(-1), json!(1.5), json!("x")] {
            for cmd in ["animation.remove", "animation.timing", "animation.options"] {
                let r = s.execute(cmd, &json!({"index": bad_index, "duration": 100}));
                assert!(r.is_err(), "{cmd} accepted index {bad_index}: {r:?}");
            }
            let r = s.execute("animation.move", &json!({"index": bad_index, "to": 0}));
            assert!(r.is_err(), "animation.move accepted index {bad_index}: {r:?}");
            assert_eq!(s.execute("animation.get", &json!({})).unwrap().as_array().unwrap().len(), 1);
        }
    }

    fn path_of(s: &mut Session) -> Option<String> {
        let all = s.execute("animation.get", &json!({})).unwrap();
        all.as_array().unwrap().last().and_then(|a| a.get("path")).and_then(Value::as_str).map(String::from)
    }

    fn shape(s: &mut Session) -> u64 {
        s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [100.0, 400.0, 20.0, 20.0]})).unwrap().get("id").unwrap().as_u64().unwrap()
    }

    #[test]
    fn an_unknown_text_build_is_refused_and_keeps_the_current_one() {
        let mut s = Session::with_new();
        let id = shape(&mut s);
        s.execute("animation.add", &json!({"effect": "fade", "ids": [id]})).unwrap();
        s.execute("animation.options", &json!({"index": 0, "textBuild": "byParagraph"})).unwrap();
        for value in [json!("byParagrah"), json!(1)] {
            assert!(s.execute("animation.options", &json!({"index": 0, "textBuild": value})).is_err());
            let anims = s.execute("animation.get", &json!({})).unwrap();
            assert_eq!(anims[0]["textBuild"], "byParagraph");
        }
        s.execute("animation.options", &json!({"index": 0, "textBuild": "asOne"})).unwrap();
        let anims = s.execute("animation.get", &json!({})).unwrap();
        assert_eq!(anims[0]["textBuild"], "asOne");
    }

    /// #1576: points in slide points, as offsets from the shape, become the slide-fraction path.
    #[test]
    fn a_custom_path_takes_its_points() {
        let mut s = Session::with_new();
        let id = shape(&mut s);
        let w = s.doc().unwrap().doc.slide_size.width;
        let h = s.doc().unwrap().doc.slide_size.height;
        let r = s
            .execute(
                "animation.add",
                &json!({"effect": "customPath", "class": "path", "path": [[0, 0], [w / 2.0, -h / 4.0], [w, -h / 2.0]], "ids": [id]}),
            )
            .unwrap();
        assert_eq!(r["path"], "M 0 0 L 0.5 -0.25 L 1 -0.5 E");
        assert_eq!(path_of(&mut s).as_deref(), Some("M 0 0 L 0.5 -0.25 L 1 -0.5 E"));
        // closed shapes end back at the start; set replaces; no path keeps the default
        s.execute("animation.set", &json!({"effect": "customPath", "path": [[0, 0], [w / 4.0, 0], [w / 4.0, h / 4.0]], "closed": true, "ids": [id]}))
            .unwrap();
        assert_eq!(path_of(&mut s).as_deref(), Some("M 0 0 L 0.25 0 L 0.25 0.25 Z E"));
        s.execute("animation.set", &json!({"effect": "customPath", "ids": [id]})).unwrap();
        assert_eq!(path_of(&mut s).as_deref(), Some("M 0 0 L 0 0.25 E"));
    }

    #[test]
    fn a_raw_path_string_is_kept_and_options_edits_it() {
        let mut s = Session::with_new();
        let id = shape(&mut s);
        s.execute("animation.add", &json!({"effect": "customPath", "path": "M 0 0 C 0.1 0 0.2 0.1 0.3 0.1 E", "ids": [id]})).unwrap();
        assert_eq!(path_of(&mut s).as_deref(), Some("M 0 0 C 0.1 0 0.2 0.1 0.3 0.1 E"));
        s.execute("animation.options", &json!({"index": 0, "path": [[0, 0], [96, 54]]})).unwrap();
        assert_eq!(path_of(&mut s).as_deref(), Some("M 0 0 L 0.1 0.1 E"));
    }

    #[test]
    fn a_bad_path_is_refused_and_changes_nothing() {
        let mut s = Session::with_new();
        let id = shape(&mut s);
        let many: Vec<Value> = (0..2_000).map(|i| json!([i, i])).collect();
        for bad_path in [
            json!([[0, 0]]),
            json!([]),
            json!([[0, 0], [1]]),
            json!([[0, 0], ["a", 1]]),
            json!([[0, 0], [1e300, 1]]),
            json!([[0, 0], [null, 1]]),
            json!("M 0 0 L <script> E"),
            json!("not a path"),
            json!("eeee1"),
            json!("M 0 0 L 1e999 0 E"),
            json!(5),
            Value::Array(many),
            Value::String("M 0 0 L 0.1 0.1 ".repeat(10_000)),
        ] {
            let r = s.execute("animation.add", &json!({"effect": "customPath", "path": bad_path, "ids": [id]}));
            assert!(r.is_err(), "{bad_path:.60}");
        }
        assert!(
            s.execute("animation.add", &json!({"effect": "fade", "path": [[0, 0], [1, 1]], "ids": [id]})).is_err(),
            "path only fits a motion path"
        );
        assert!(s.execute("animation.get", &json!({})).unwrap().as_array().unwrap().is_empty(), "a refused add left an animation behind");
    }
}
