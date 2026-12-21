//! Screen recording (`show.screenRecord`): the Record tab and the Record window drive it.
//!
//! The command owns the state machine (start, pause, resume, stop, cancel) so the UI, the control
//! channel and MCP all do exactly the same thing. Frames flow through the session's
//! [`ScreenState`](crate::screen::ScreenState), which the UI ticks; stopping inserts the finished
//! MP4 as an ordinary video shape on the current slide, with a poster frame, through
//! `insert.video`. The temporary file is removed once the bytes are in the presentation.

use deckcraft_screen::{CaptureOptions, CaptureRegion};
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, bool_or, cmd, has_slide, opt_usize_param, str_param};
use crate::Session;
use crate::screen::ScreenState;

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        query "show.screenRecord",
        "Screen Recording",
        ["Record", "Record"],
        None,
        "{action?: start|pause|resume|stop|cancel|targets|permission = start, target?: id, targetKind?: display|window, region?: {x, y, width, height} px (whole numbers, at least 64×64 inside the target), fps?: 1-60, cursor?: bool, quality?: 10-51} → every answer is {action, state, …}: start {fps, region, cursor} needs a slide to insert the take on and is UI-only, pause|resume|stop|cancel {frames?, durationMs?} need no slide, targets {targets: [{id, kind, title (null to non-UI callers), width (null when unknown), height}], status, implicit} and permission {granted, status} ask the system (permission is UI-only)",
        always,
        run
    )]
}

const CMD: &str = "show.screenRecord";

fn err(e: deckcraft_screen::ScreenError) -> crate::EngineError {
    // The code (`busy`, `noDevice`, …) survives beside the message instead of being flattened
    // into a string: `ScreenError::code` is the one place it is defined.
    e.into()
}

/// Refuse an action an automation client may not take: capturing the screen starts only from the
/// DeckCraft window's own controls (the Record tab's picker or the Record window), so MCP, the CLI
/// and the control channel cannot record the user's screen.
fn ui_only(s: &Session, what: &str) -> crate::Result<()> {
    if s.ui_caller() {
        return Ok(());
    }
    Err(crate::EngineError::Disabled(CMD.into(), format!("screen recording {what} is only available from the DeckCraft window")))
}

fn region(p: &Value) -> Result<Option<CaptureRegion>, crate::EngineError> {
    let Some(v) = p.get("region").filter(|v| !v.is_null()) else { return Ok(None) };
    let o = v.as_object().ok_or_else(|| bad(CMD, "`region` must be {x, y, width, height} in captured pixels"))?;
    let n = |k: &str| o.get(k).and_then(Value::as_f64).filter(|v| v.is_finite());
    let (Some(x), Some(y), Some(w), Some(h)) = (n("x"), n("y"), n("width"), n("height")) else {
        return Err(bad(CMD, "`region` needs numbers for x, y, width and height"));
    };
    let whole = |v: f64| v.fract() == 0.0;
    let int = |v: f64, lo: f64, hi: f64| whole(v) && (lo..=hi).contains(&v);
    if !int(x, f64::from(i32::MIN), f64::from(i32::MAX)) || !int(y, f64::from(i32::MIN), f64::from(i32::MAX)) {
        return Err(bad(CMD, "`region` has a whole-number origin outside its pixel range"));
    }
    if !int(w, 0.0, f64::from(u32::MAX)) || !int(h, 0.0, f64::from(u32::MAX)) {
        return Err(bad(CMD, "`region` has a whole-number size outside its pixel range"));
    }
    CaptureRegion::new(x as i32, y as i32, w as u32, h as u32).map(Some).map_err(|e| bad(CMD, e.to_string()))
}

fn region_json(r: CaptureRegion) -> Value {
    let (x, y, width, height) = r.to_object();
    json!({"x": x, "y": y, "width": width, "height": height})
}

fn fps(p: &Value) -> Result<u32, crate::EngineError> {
    // An absent `fps` takes the default; a present one that is not a whole number is a mistake the
    // caller hears about instead of a silent 30 fps recording.
    let n = opt_usize_param(p, "fps", CMD)?.unwrap_or(30);
    u32::try_from(n).ok().filter(|n| (1..=60).contains(n)).ok_or_else(|| bad(CMD, "`fps` must be from 1 to 60 frames per second"))
}

fn quality(p: &Value) -> Result<u8, crate::EngineError> {
    let n = opt_usize_param(p, "quality", CMD)?.unwrap_or(24);
    u8::try_from(n).ok().filter(|n| (10..=51).contains(n)).ok_or_else(|| bad(CMD, "`quality` must be from 10 (best) to 51 (smallest)"))
}

/// The capture target the caller named: `Ok(None)` when absent (a host that picks the source
/// itself, and the primary display everywhere else), `Err` when present but not a target id, so a
/// malformed id never starts a capture of the default surface instead.
fn target(p: &Value) -> Result<Option<u64>, crate::EngineError> {
    // Id 0 is a real `scap` target: only an absent target means the primary display.
    match p.get("target") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(Some).ok_or_else(|| bad(CMD, format!("`target` is not a capture target id: {v}"))),
    }
}

fn target_kind(p: &Value) -> Result<Option<deckcraft_screen::TargetKind>, crate::EngineError> {
    match str_param(p, "targetKind").map(|k| k.trim().to_ascii_lowercase()) {
        None => Ok(None),
        Some(k) if k.is_empty() => Ok(None),
        Some(k) if k == "display" => Ok(Some(deckcraft_screen::TargetKind::Display)),
        Some(k) if k == "window" => Ok(Some(deckcraft_screen::TargetKind::Window)),
        Some(other) => Err(bad(CMD, format!("`targetKind` “{other}” isn't display or window"))),
    }
}

fn state_json(s: &ScreenState) -> Value {
    let state = if s.is_finishing() {
        // Stop has asked for the file; the take is neither recording nor paused any more.
        "stopping"
    } else if s.is_paused() {
        "paused"
    } else {
        "recording"
    };
    json!({
        "state": state,
        "frames": s.frames(),
        "durationMs": s.elapsed_ms(),
    })
}

fn run(s: &mut Session, p: &Value) -> crate::Result<Value> {
    let action = str_param(p, "action").unwrap_or("start").trim().to_ascii_lowercase();
    match action.as_str() {
        "start" => {
            // `start` is the one action that inserts a take, so it needs somewhere to put it; the
            // other actions must keep working after the document (or every slide) is gone.
            ui_only(s, "can only be started")?;
            let fps = fps(p)?;
            let region = region(p)?;
            let show_cursor = bool_or(p, "cursor", false);
            let kind = target_kind(p)?;
            // The desktop host captures displays: refuse an explicit window request instead of
            // silently recording the display the index points at.
            if matches!(kind, Some(deckcraft_screen::TargetKind::Window)) {
                return Err(bad(CMD, "screen recording captures displays, not individual windows"));
            }
            // Record view from a slide show passes the show's owning document and displayed slide;
            // calls outside a show keep the editor's current-slide fallback.
            let (doc_uid, slide_id, slide_instance) =
                match (p.get("docUid").and_then(Value::as_u64), p.get("slideId").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok())) {
                    (Some(uid), Some(slide)) => {
                        let sid = deckcraft_model::SlideId(slide);
                        let found = s.documents().iter().find(|d| d.uid == uid);
                        let Some(st) = found else { return Err(bad(CMD, "the show's presentation is no longer open")) };
                        let Some(identity) = st.doc.slides.iter().find(|sl| sl.id == sid).map(|sl| sl.instance_id()) else {
                            return Err(bad(CMD, "the displayed slide is no longer in the presentation"));
                        };
                        (uid, sid, identity)
                    }
                    _ => {
                        has_slide(s).map_err(|e| bad(CMD, e))?;
                        let st = s.doc()?;
                        let identity = st
                            .current_slide()
                            .and_then(|_| st.doc.slides.get(st.selection.slide))
                            .ok_or_else(|| bad(CMD, "no slide to insert the recording on"))?;
                        (st.uid, identity.id, identity.instance_id())
                    }
                };
            let options = CaptureOptions { target: target(p)?, kind, region, fps, show_cursor };
            // The host crops each frame to the region it was started with, so the recorder gets
            // no second copy of it: a region applied twice would crop the already-cropped frame.
            let mut cfg = deckcraft_screen::RecorderConfig::new(fps);
            cfg.quality = quality(p)?;
            s.screen.start(options, cfg).map_err(err)?;
            // The finished file belongs to the document and slide that started the take, even if
            // another presentation becomes active before the encoder finishes.
            s.screen.set_destination(doc_uid, slide_id, slide_instance);
            Ok(json!({
                "action": "start",
                "state": "recording",
                "fps": fps,
                "region": region.map(region_json),
                "cursor": show_cursor,
            }))
        }
        "pause" => {
            // Pausing, resuming or stopping the user's take is the window's decision: a local
            // automation client cannot hold or commit a recording the user started.
            ui_only(s, "can only be paused")?;
            if s.screen.is_finishing() {
                return Err(bad(CMD, "the recording is being written"));
            }
            s.screen.pause().map_err(err)?;
            Ok(with_action("pause", state_json(&s.screen)))
        }
        "resume" => {
            ui_only(s, "can only be resumed")?;
            if s.screen.is_finishing() {
                return Err(bad(CMD, "the recording is being written"));
            }
            s.screen.resume().map_err(err)?;
            Ok(with_action("resume", state_json(&s.screen)))
        }
        "cancel" => {
            // Discarding the user's active or finishing take is the window's decision: an
            // automation client cannot cancel a recording it did not start.
            ui_only(s, "can only be cancelled")?;
            let was = s.screen.cancel();
            Ok(json!({"action": "cancel", "state": if was { "cancelled" } else { "idle" }}))
        }
        "stop" => {
            ui_only(s, "can only be stopped")?;
            // The encoder writes the file on its thread; the take is inserted on the tick that
            // receives it, so Stop answers at once instead of freezing the UI on encoding.
            let now = p.get("now").and_then(Value::as_f64).filter(|t| t.is_finite());
            s.screen.stop_at(now).map_err(err)?;
            Ok(json!({"action": "stop", "state": "stopping"}))
        }
        "targets" => {
            // A missing permission or an unsupported host is the picker's state, not a failed
            // request: report it with an empty list so the "Grant permission…" button can appear.
            // The error's own code says which state it is; there is no second mapping here.
            let ui = s.ui_caller();
            let refresh = match p.get("refresh") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(refresh)) => *refresh,
                Some(_) => return Err(bad(CMD, "`refresh` must be true or false")),
            };
            // Metadata-only automation callers read the cached list: when the cache is empty
            // they must not cause the host to capture the whole desktop just to list targets.
            // The window's explicit Refresh re-lists through the host instead of its cache.
            let listed = if !ui {
                s.screen.cached_targets()
            } else if refresh {
                s.screen.refresh_targets()
            } else {
                s.screen.targets()
            };
            let targets = match listed {
                Ok(t) => t,
                Err(e) if matches!(e.code(), "permissionDenied" | "unavailable" | "noDevice") => Vec::new(),
                Err(e) => return Err(err(e)),
            };
            // Titles are the user's own window names: only the DeckCraft window's picker sees
            // them. An automation caller gets the ids and kinds it needs to address a target it
            // already knows, with `title` null and a size the host cannot report also null.
            let list: Vec<Value> = targets
                .iter()
                .map(|t| {
                    json!({
                        "id": t.id,
                        "kind": t.kind.as_str(),
                        "title": if ui { Value::String(t.title.clone()) } else { Value::Null },
                        "width": (t.width > 0).then_some(t.width),
                        "height": (t.height > 0).then_some(t.height),
                    })
                })
                .collect();
            // Some hosts pick the source themselves (Linux, where `scap` returns no targets and
            // chooses when the recorder is built): the picker may start the take with no target.
            let implicit = list.is_empty() && s.screen.status() == deckcraft_screen::CaptureStatus::Ready;
            Ok(json!({
                "action": "targets",
                "state": status_str(s.screen.status()),
                "targets": list,
                "status": status_str(s.screen.status()),
                "implicit": implicit,
            }))
        }
        "permission" => {
            ui_only(s, "permission can only be requested")?;
            let granted = s.screen.request_permission();
            Ok(json!({"action": "permission", "state": status_str(s.screen.status()), "granted": granted, "status": status_str(s.screen.status())}))
        }
        other => Err(bad(CMD, format!("action “{other}” isn't start, pause, resume, stop, cancel, targets or permission"))),
    }
}

/// Put the action name on an answer that already carries `state`, so every response has the same
/// two identifying keys and the rest is documented per action.
fn with_action(action: &str, mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.insert("action".into(), Value::String(action.into()));
    }
    v
}

/// Insert a finished take on the slide and document that started it and delete its temporary
/// file. Both the `stop` action and a recording that a capture failure ended use this, so the
/// shape is the same. A closed document or deleted slide keeps the take (nothing is written
/// into whichever presentation happens to be active now).
#[cfg(test)]
pub(crate) fn insert_take(
    s: &mut Session,
    stopped: &crate::screen::StoppedRecording,
    destination: Option<(u64, deckcraft_model::SlideId)>,
) -> crate::Result<Value> {
    insert_take_bound(s, stopped, destination, None)
}

pub(crate) fn insert_take_bound(
    s: &mut Session,
    stopped: &crate::screen::StoppedRecording,
    destination: Option<(u64, deckcraft_model::SlideId)>,
    identity: Option<u64>,
) -> crate::Result<Value> {
    // Hide the temporary file name from the deck: the shape is named "Screen Recording". The file
    // is the recorder's own (not a caller's path), so it is read outside the automation roots a
    // command may be confined to; a failed insert keeps the take instead of deleting it.
    let destination_slide = match destination {
        Some((doc_uid, slide_id)) => {
            let idx = s
                .documents()
                .iter()
                .position(|d| d.uid == doc_uid)
                .ok_or_else(|| crate::EngineError::Other("the presentation the recording started in is closed".into()))?;
            let slide = s.documents()[idx]
                .doc
                .slide_index(slide_id)
                .ok_or_else(|| crate::EngineError::Other("the slide the recording started on is deleted".into()))?;
            if let Some(expected) = identity
                && s.documents()[idx].doc.slides[slide].instance_id() != expected
            {
                return Err(crate::EngineError::Other("the slide the recording started on was replaced".into()));
            }
            Some((idx, slide))
        }
        None => None,
    };
    let path = stopped.path.to_string_lossy().to_string();
    match destination_slide {
        // `with_active` restores the user's document and its open text edit session whether the
        // insert succeeds or fails, so a recording finishing in the background does not lose the
        // Cancel baseline of the text they are typing in.
        Some((idx, slide)) => s.with_active(idx, |s| insert_video(s, Some(slide), &path, &stopped.path)),
        None => insert_video(s, None, &path, &stopped.path),
    }
}

/// Insert the finished MP4 on `slide` (the active document's tree) and tag it as a recording.
/// The editor's selection is put back on both the successful and failed path, so a take
/// finishing while the user works on another slide does not move them back or clear their
/// selected shapes; `insert.video` still receives the destination slide as its selection.
fn insert_video(s: &mut Session, slide: Option<usize>, path: &str, file: &std::path::Path) -> crate::Result<Value> {
    let saved = s.active().map(|st| st.selection.clone());
    let saved_text = s.text_edit_session.clone();
    let target_slide = slide.or_else(|| saved.as_ref().map(|sel| sel.slide));
    if let Some(slide) = slide
        && let Some(st) = s.active_mut()
    {
        st.selection.target = crate::Target::Slides;
        st.selection.slide = slide;
        st.selection.slides.clear();
        st.selection.shapes.clear();
        st.selection.text = None;
        st.selection.cells = None;
    }
    // A failed insert keeps the take; the caller's message names the kept file (see
    // `Session::screen_tick`), not a second message here that would replace that path.
    let inserted = crate::file_access::unconfined(|| s.execute("insert.video", &json!({"path": path, "name": "Screen Recording.mp4"})));
    let inserted_entry =
        inserted.as_ref().ok().and_then(|_| s.active().and_then(|st| st.history.undo.last()).map(|e| (e.label.clone(), e.vertex_kind.clone())));
    if let Some(saved) = saved.clone()
        && let Some(st) = s.active_mut()
    {
        st.selection = saved;
    }
    // Tag the shape so Clear Recording can remove takes without touching ordinary videos. Do this
    // before rebasing the text boundary, since the tagging edit replaces the document Arc.
    if let Ok(inserted) = &inserted
        && let Some(id) = inserted.get("id").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok())
    {
        let id = deckcraft_model::ShapeId(id);
        let _ = s.edit(|doc, sel| {
            if let Some(slide) = doc.slides.get_mut(target_slide.unwrap_or(sel.slide)) {
                let slide = std::sync::Arc::make_mut(slide);
                if let Some(shape) = slide.shape_mut(id) {
                    shape.tags.push(("deckcraft.recording".into(), "media".into()));
                }
            }
            Ok(())
        });
    }
    // A same-document background insertion must not drop the user's Cancel Text boundary. Rebase
    // the boundary's before-document onto the inserted document with only the edited text body
    // restored, so Cancel Text reverts typing while the inserted take stays in the deck.
    if let Some(mut boundary) = saved_text
        && s.text_target() == Some(boundary.target)
    {
        let (_, slide, target, shape, cell, notes) = boundary.target;
        let text = crate::TextSel { shape, anchor: (0, 0), caret: (0, 0), cell, notes, line_end: None };
        let sel = crate::Selection { slide, target, text: Some(text.clone()), ..Default::default() };
        if let Some(st) = s.active_mut() {
            let mut old_doc = (*boundary.before.doc).clone();
            let mut new_doc = (*st.doc).clone();
            let old_xfrm = if notes {
                None
            } else {
                crate::shapes_mut(&mut old_doc, &sel).and_then(|list| deckcraft_model::find_shape(list, shape)).map(|sh| sh.xfrm)
            };
            if let Some(old_body) = crate::cmd::text::body_mut(&mut old_doc, &sel, &text).cloned()
                && let Some(body) = crate::cmd::text::body_mut(&mut new_doc, &sel, &text)
            {
                *body = old_body;
            }
            if let Some(old_xfrm) = old_xfrm
                && let Some(new_shape) = crate::shapes_mut(&mut new_doc, &sel).and_then(|list| deckcraft_model::find_shape_mut(list, shape))
            {
                new_shape.xfrm = old_xfrm;
            }
            let mut rebased = (*boundary.before).clone();
            rebased.doc = std::sync::Arc::new(new_doc);
            if let Some((label, vertex_kind)) = inserted_entry.clone() {
                // Cancel Text restores this history as well as the document: keep the pre-edit
                // steps, then an independent undo entry whose document is the canceled text
                // without the take, so Undo removes only the recording.
                let mut temp = (*boundary.before).clone();
                temp.doc = rebased.doc.clone();
                crate::push_undo(
                    &mut temp,
                    crate::HistoryEntry { label, doc: boundary.before.doc.clone(), selection: boundary.before.selection.clone(), vertex_kind },
                );
                rebased.history = temp.history;
            }
            boundary.before = std::sync::Arc::new(rebased);
            boundary.latest = st.doc.clone();
        }
        s.text_edit_session = Some(boundary);
    }
    // The insertion's undo entry must restore the editor's original selection, not the
    // temporary destination selection this background insert used. It is the newest entry
    // whether or not the history was at its entry or byte limit and trimmed older steps.
    if inserted_entry.is_some()
        && let Some(st) = s.active_mut()
        && let Some(entry) = st.history.undo.last_mut()
        && let Some(saved) = saved.clone()
    {
        entry.selection = saved;
    }
    let inserted = inserted?;
    let _ = std::fs::remove_file(file);
    Ok(inserted)
}

fn status_str(status: deckcraft_screen::CaptureStatus) -> &'static str {
    match status {
        deckcraft_screen::CaptureStatus::Ready => "ready",
        deckcraft_screen::CaptureStatus::Unsupported => "unavailable",
        deckcraft_screen::CaptureStatus::PermissionDenied => "permissionDenied",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session whose commands come from the DeckCraft window: screen capture starts only there.
    fn ui_session() -> Session {
        let mut s = Session::with_new();
        s.set_ui_caller(true);
        s
    }

    #[test]
    fn a_picker_region_is_a_named_object_of_whole_numbers_at_least_64_by_64() {
        assert_eq!(
            region(&json!({"region": {"x": 10, "y": 20, "width": 640, "height": 480}})).expect("valid"),
            Some(CaptureRegion { x: 10, y: 20, width: 640, height: 480 })
        );
        assert!(region(&json!({"region": {"x": 10, "y": 20, "width": 63, "height": 480}})).is_err());
        assert!(region(&json!({"region": {"x": 10, "y": 20, "width": 640}})).is_err());
        assert!(region(&json!({"region": {"x": -1, "y": 0, "width": 640, "height": 480}})).is_err());
        assert!(region(&json!({"region": {"x": 0.5, "y": 0, "width": 640, "height": 480}})).is_err(), "a fractional origin is refused");
        assert!(region(&json!({"region": {"x": 0, "y": 0, "width": 640.5, "height": 480}})).is_err(), "a fractional size is refused");
        assert!(region(&json!({"region": [10, 20, 640, 480]})).is_err(), "the positional form is gone");
        assert_eq!(region(&json!({})).expect("absent"), None);
    }

    /// A host that lists no targets but can record (Linux: `scap` chooses the source itself) is
    /// startable: the picker must not disable Record for a missing list.
    #[test]
    fn an_empty_target_list_on_a_ready_host_is_startable() {
        struct SelfPicking;
        impl deckcraft_screen::ScreenIn for SelfPicking {
            fn status(&mut self) -> deckcraft_screen::CaptureStatus {
                deckcraft_screen::CaptureStatus::Ready
            }
            fn targets(&mut self) -> Result<Vec<deckcraft_screen::CaptureTarget>, deckcraft_screen::ScreenError> {
                Err(deckcraft_screen::ScreenError::NoDevice)
            }
            fn start(&mut self, _o: &CaptureOptions) -> Result<(), deckcraft_screen::ScreenError> {
                Ok(())
            }
            fn frame(&mut self) -> Result<Option<deckcraft_screen::ScreenFrame>, deckcraft_screen::ScreenError> {
                Ok(None)
            }
            fn stop(&mut self) {}
        }
        let mut s = ui_session();
        s.screen.set_host(Some(Box::new(SelfPicking)));
        let v = s.execute("show.screenRecord", &json!({"action": "targets"})).unwrap();
        assert_eq!(v["targets"].as_array().map(Vec::len), Some(0));
        assert_eq!(v["status"], "ready");
        assert_eq!(v["implicit"], true, "the host picks the source itself: {v}");
        // Starting without a target is what the picker sends then, and the host accepts it.
        let started = s.execute("show.screenRecord", &json!({"action": "start"})).unwrap();
        assert!(started.get("state").is_some(), "{started}");
        let _ = s.screen.cancel();
    }

    /// Capture starts only from the DeckCraft window: an automation caller (MCP, the CLI, a
    /// control-channel request) can list ids but not titles, and cannot start or ask for
    /// permission. The window sees both.
    #[test]
    fn only_the_window_can_start_a_take_or_see_target_titles() {
        let fake = || FakeScreen { frames: std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new())) };
        let mut remote = Session::with_new();
        remote.set_screen_host(Some(Box::new(fake())));
        let v = remote.execute(CMD, &json!({"action": "targets"})).expect("targets lists ids");
        assert_eq!(v["targets"][0]["id"], 1);
        assert_eq!(v["targets"][0]["title"], Value::Null, "a window title is the user's, not an automation caller's: {v}");
        assert_eq!((v["targets"][0]["width"].as_u64(), v["targets"][0]["height"].as_u64()), (Some(160), Some(120)));
        for action in ["start", "pause", "resume", "stop", "cancel", "permission"] {
            let e = remote.execute(CMD, &json!({"action": action})).expect_err(action);
            assert!(matches!(e, crate::EngineError::Disabled(..)), "{action}: {e}");
            assert!(e.to_string().contains("DeckCraft window"), "{action}: {e}");
        }
        // The window's own picker sees the titles it shows in the combo box.
        let mut app = ui_session();
        app.set_screen_host(Some(Box::new(fake())));
        let v = app.execute(CMD, &json!({"action": "targets"})).expect("targets");
        assert_eq!(v["targets"][0]["title"], "Fake display", "{v}");
        let started = app.execute(CMD, &json!({"action": "start"})).expect("the window starts");
        assert_eq!(started["action"], "start");
        let _ = app.screen.cancel();
    }

    #[test]
    fn rates_and_quality_are_bounded() {
        assert_eq!(fps(&json!({"fps": 30})).expect("fps"), 30);
        assert!(fps(&json!({"fps": 0})).is_err());
        assert!(fps(&json!({"fps": 61})).is_err());
        assert_eq!(quality(&json!({})).expect("default"), 24);
        assert!(quality(&json!({"quality": 9})).is_err());
        assert!(quality(&json!({"quality": 52})).is_err());
    }

    /// A `fps` or `quality` that is present but is not a whole number is refused; only an absent
    /// one takes the default. A caller that sends `"30"` or `-1` must not record at 30 fps in silence.
    #[test]
    fn a_malformed_rate_or_quality_is_refused_instead_of_defaulting() {
        for malformed in [json!({"fps": "30"}), json!({"fps": -1}), json!({"fps": 30.5}), json!({"fps": true})] {
            let e = fps(&malformed).expect_err("not a frame rate").to_string();
            assert!(e.contains("`fps`"), "{malformed}: {e}");
        }
        for malformed in [json!({"quality": "24"}), json!({"quality": -1}), json!({"quality": 24.5}), json!({"quality": false})] {
            let e = quality(&malformed).expect_err("not a quality").to_string();
            assert!(e.contains("`quality`"), "{malformed}: {e}");
        }
        assert_eq!(fps(&json!({})).expect("absent takes the default"), 30);
        assert_eq!(quality(&json!({})).expect("absent takes the default"), 24);
    }

    #[test]
    fn a_picked_target_kind_is_read_and_unknown_kinds_are_refused() {
        assert_eq!(target_kind(&json!({})).expect("absent"), None);
        assert_eq!(target_kind(&json!({"targetKind": "window"})).expect("window"), Some(deckcraft_screen::TargetKind::Window));
        assert_eq!(target_kind(&json!({"targetKind": "Display"})).expect("display"), Some(deckcraft_screen::TargetKind::Display));
        assert!(target_kind(&json!({"targetKind": "monitor"})).is_err(), "an unknown kind is refused");
    }

    #[test]
    fn a_target_that_is_not_an_id_is_refused_instead_of_recording_the_default_screen() {
        assert_eq!(target(&json!({})).expect("absent"), None);
        assert_eq!(target(&json!({"target": null})).expect("null is absent"), None);
        assert_eq!(target(&json!({"target": 0})).expect("id 0 is a real target"), Some(0));
        assert_eq!(target(&json!({"target": 7})).expect("a target id"), Some(7));
        for malformed in [json!({"target": -1}), json!({"target": "screen"}), json!({"target": 1.5}), json!({"target": true})] {
            let e = target(&malformed).expect_err("not a target id").to_string();
            assert!(e.contains("`target`"), "{malformed}: {e}");
        }
    }

    /// A start carrying the show's document and displayed slide binds the take to that slide even
    /// when the editor's selection is another slide.
    #[test]
    fn an_explicit_show_destination_inserts_on_the_displayed_slide() {
        let frames = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
        let mut s = ui_session();
        s.execute("slide.new", &json!({"layout": "blank"})).expect("second slide");
        s.execute("slide.go", &json!({"index": 0})).expect("select the first slide");
        let (uid, second) = {
            let st = s.active().expect("document");
            (st.uid, st.doc.slides[1].id.0)
        };
        assert_eq!(s.active().unwrap().selection.slide, 0, "the editor selection stays on the first slide");
        s.set_screen_host(Some(Box::new(FakeScreen { frames: frames.clone() })));
        s.execute(CMD, &json!({"fps": 30, "docUid": uid, "slideId": second})).expect("start");
        frames.lock().expect("queue").push_back(deckcraft_screen::ScreenFrame::solid(160, 120, [1, 2, 3, 255]));
        s.screen_tick(0.0);
        s.execute(CMD, &json!({"action": "stop"})).expect("stop");
        assert!(pump_until_inserted(&mut s, 1), "the take is inserted on the displayed slide");
        assert!(
            s.active().unwrap().doc.slides[0].shapes.iter().all(|sh| !matches!(sh.kind, deckcraft_model::ShapeKind::Media(_))),
            "the editor's selected slide is untouched"
        );
    }

    #[test]
    fn stopping_and_cancelling_need_no_slide() {
        // Closing the document (or deleting every slide) must not strand a running capture: only
        // `start` needs a slide to insert the take on.
        let frames = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
        let mut s = ui_session();
        s.set_screen_host(Some(Box::new(FakeScreen { frames: frames.clone() })));
        s.execute(CMD, &json!({"fps": 30})).expect("start");
        frames.lock().expect("queue").push_back(deckcraft_screen::ScreenFrame::solid(160, 120, [1, 2, 3, 255]));
        s.screen_tick(0.0);
        // No document at all: the recorder still stops, though a start needs a slide to insert on.
        let mut empty = Session::new();
        empty.set_ui_caller(true);
        empty.set_screen_host(Some(Box::new(FakeScreen { frames: std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new())) })));
        assert!(empty.execute(CMD, &json!({"action": "start"})).is_err(), "start still needs a slide");
        empty.execute(CMD, &json!({"action": "cancel"})).expect("cancel needs no slide");
        let v = s.execute(CMD, &json!({"action": "stop"})).expect("stop with a slide");
        assert_eq!(v["state"], "stopping", "{v}");
        let slide = s.active().expect("doc").selection.slide;
        assert!(pump_until_inserted(&mut s, slide), "the finished take is inserted on a tick");
    }

    #[test]
    fn pause_and_resume_are_refused_while_the_take_is_written() {
        let frames = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
        let mut s = ui_session();
        s.set_screen_host(Some(Box::new(FakeScreen { frames: frames.clone() })));
        s.execute(CMD, &json!({"fps": 30})).expect("start");
        frames.lock().expect("queue").push_back(deckcraft_screen::ScreenFrame::solid(160, 120, [5, 6, 7, 255]));
        s.screen_tick(0.0);
        s.execute(CMD, &json!({"action": "stop"})).expect("stop");
        // The take is the encoder's now: pausing it would neither stop nor resume the write.
        for action in ["pause", "resume"] {
            let e = s.execute(CMD, &json!({"action": action})).unwrap_err().to_string();
            assert!(e.contains("being written"), "{action}: {e}");
        }
        assert_eq!(state_json(&s.screen)["state"], "stopping");
        let slide = s.active().expect("doc").selection.slide;
        assert!(pump_until_inserted(&mut s, slide), "the finished take is still inserted");
    }

    /// The picker's explicit Refresh re-lists through the host: a display whose identity key
    /// changed (resolution or position) is rediscovered under its new id, while a plain listing
    /// keeps the cached list and a malformed flag is refused.
    #[test]
    fn refresh_re_lists_targets_through_the_host() {
        struct RefreshingScreen {
            generation: std::sync::Arc<std::sync::Mutex<u32>>,
        }
        impl deckcraft_screen::ScreenIn for RefreshingScreen {
            fn status(&mut self) -> deckcraft_screen::CaptureStatus {
                deckcraft_screen::CaptureStatus::Ready
            }
            fn targets(&mut self) -> Result<Vec<deckcraft_screen::CaptureTarget>, deckcraft_screen::ScreenError> {
                Ok(vec![deckcraft_screen::CaptureTarget {
                    id: 1,
                    kind: deckcraft_screen::TargetKind::Display,
                    title: "Display 1".into(),
                    width: 160,
                    height: 120,
                }])
            }
            fn refresh_targets(&mut self) -> Result<Vec<deckcraft_screen::CaptureTarget>, deckcraft_screen::ScreenError> {
                let mut generation = self.generation.lock().map_err(|_| deckcraft_screen::ScreenError::Failed("poisoned".into()))?;
                *generation += 1;
                Ok(vec![deckcraft_screen::CaptureTarget {
                    id: u64::from(*generation) + 1,
                    kind: deckcraft_screen::TargetKind::Display,
                    title: format!("Display {}", *generation + 1),
                    width: 320,
                    height: 240,
                }])
            }
            fn start(&mut self, _o: &CaptureOptions) -> Result<(), deckcraft_screen::ScreenError> {
                Ok(())
            }
            fn frame(&mut self) -> Result<Option<deckcraft_screen::ScreenFrame>, deckcraft_screen::ScreenError> {
                Ok(None)
            }
            fn stop(&mut self) {}
        }
        let mut s = ui_session();
        let generation = std::sync::Arc::new(std::sync::Mutex::new(1));
        s.set_screen_host(Some(Box::new(RefreshingScreen { generation })));
        let plain = s.execute(CMD, &json!({"action": "targets"})).unwrap();
        assert_eq!(plain["targets"][0]["id"], 1, "{plain}");
        let again = s.execute(CMD, &json!({"action": "targets"})).unwrap();
        assert_eq!(again["targets"][0]["id"], 1, "a plain listing reads the host's cached list: {again}");
        let refreshed = s.execute(CMD, &json!({"action": "targets", "refresh": true})).unwrap();
        assert_eq!(refreshed["targets"][0]["id"], 3, "Refresh re-lists and returns the rediscovered display: {refreshed}");
        assert_eq!(refreshed["targets"][0]["width"], 320, "{refreshed}");
        assert!(s.execute(CMD, &json!({"action": "targets", "refresh": "yes"})).is_err(), "a malformed refresh flag is refused");
        // An automation caller cannot trigger a fresh capture, even with the flag.
        let mut remote = Session::with_new();
        remote.set_screen_host(Some(Box::new(RefreshingScreen { generation: std::sync::Arc::new(std::sync::Mutex::new(10)) })));
        let remote_refresh = remote.execute(CMD, &json!({"action": "targets", "refresh": true})).unwrap();
        assert_eq!(remote_refresh["targets"][0]["id"], 1, "remote callers keep the metadata-only cached list: {remote_refresh}");
    }

    #[test]
    fn without_a_host_screen_recording_reports_unavailable() {
        let mut s = ui_session();
        let e = s.execute(CMD, &json!({"action": "start"})).unwrap_err().to_string();
        assert!(e.contains("isn't available"), "{e}");
        // The picker asks for targets first: an unavailable host is its status, with no screens,
        // rather than an error that would leave "Grant permission…" unreachable.
        let v = s.execute(CMD, &json!({"action": "targets"})).expect("targets reports the state");
        assert_eq!(v["status"], "unavailable", "{v}");
        assert_eq!(v["targets"].as_array().map(Vec::len), Some(0), "{v}");
    }

    /// A fake screen device with a frame queue the test fills.
    struct FakeScreen {
        frames: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<deckcraft_screen::ScreenFrame>>>,
    }

    impl deckcraft_screen::ScreenIn for FakeScreen {
        fn status(&mut self) -> deckcraft_screen::CaptureStatus {
            deckcraft_screen::CaptureStatus::Ready
        }
        fn targets(&mut self) -> Result<Vec<deckcraft_screen::CaptureTarget>, deckcraft_screen::ScreenError> {
            Ok(vec![deckcraft_screen::CaptureTarget {
                id: 1,
                kind: deckcraft_screen::TargetKind::Display,
                title: "Fake display".into(),
                width: 160,
                height: 120,
            }])
        }
        fn start(&mut self, _o: &CaptureOptions) -> Result<(), deckcraft_screen::ScreenError> {
            Ok(())
        }
        fn frame(&mut self) -> Result<Option<deckcraft_screen::ScreenFrame>, deckcraft_screen::ScreenError> {
            Ok(self.frames.lock().map_err(|_| deckcraft_screen::ScreenError::Failed("poisoned".into()))?.pop_front())
        }
        fn stop(&mut self) {}
    }

    /// Run ticks until the encoder hands the take over and the session inserts it (bounded), as
    /// the UI does: Stop itself only asks for the file.
    fn pump_until_inserted(s: &mut Session, slide: usize) -> bool {
        // Wait for the encoder's file on a wall-clock deadline (a loaded CI machine can take a
        // while), never a fixed number of sleeps: the tick inserts the take as soon as the
        // encoder reports it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            s.screen_tick(0.0);
            let done = s.active().is_some_and(|d| {
                d.doc.slides.get(slide).is_some_and(|sl| sl.shapes.iter().any(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Media(_))))
            });
            if done {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        false
    }

    #[test]
    fn stop_inserts_a_click_to_play_video_with_a_poster_and_undo_removes_it() {
        let frames = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
        let mut s = ui_session();
        s.set_screen_host(Some(Box::new(FakeScreen { frames: frames.clone() })));
        s.execute(CMD, &json!({"fps": 30})).expect("start");
        frames.lock().expect("queue").push_back(deckcraft_screen::ScreenFrame::solid(160, 120, [40, 90, 200, 255]));
        s.screen_tick(0.0);
        let r = s.execute(CMD, &json!({"action": "stop"})).expect("stop");
        assert_eq!(r["state"], "stopping", "Stop answers before the encoder writes the file: {r}");
        let slide = s.active().expect("doc").selection.slide;
        assert!(pump_until_inserted(&mut s, slide), "the finished take is inserted on a tick");
        let doc = s.active().expect("doc");
        let shape = doc
            .doc
            .slides
            .get(doc.selection.slide)
            .and_then(|sl| sl.shapes.iter().find(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Media(_))))
            .expect("the recording is on the slide");
        let deckcraft_model::ShapeKind::Media(clip) = &shape.kind else { panic!("media") };
        assert!(clip.video && !clip.autoplay, "a recording starts on click, not by itself");
        assert!(clip.poster.is_some(), "the first frame is the poster");
        assert!(clip.duration_ms > 0);
        assert!(shape.tags.iter().any(|(k, v)| k == "deckcraft.recording" && v == "media"));
        s.execute("edit.undo", &json!({})).expect("undo");
        let doc = s.active().expect("doc");
        assert!(!doc.doc.slides[doc.selection.slide].shapes.iter().any(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Media(_))));
    }

    #[test]
    fn stop_without_a_recording_is_a_plain_error_not_a_panic() {
        let mut s = ui_session();
        let e = s.execute(CMD, &json!({"action": "stop"})).unwrap_err().to_string();
        assert!(e.contains("no screen recording"), "{e}");
    }

    /// A take finishing on another presentation must not clear the open editor session of the
    /// text the user is typing: Cancel Text still restores their original text.
    #[test]
    fn insert_take_preserves_an_unrelated_text_edit_session() {
        let mut s = Session::with_new();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let doc_a = s.active().unwrap().uid;
        let slide_a = s.active().unwrap().current_slide().unwrap().id;
        s.execute("file.new", &json!({})).unwrap();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let doc_b = s.active().unwrap().uid;
        let shape = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 200, 80], "text": "orig"})).unwrap();
        let shape = shape["id"].as_u64().unwrap();
        let text = |s: &Session, shape: u64| {
            s.doc()
                .unwrap()
                .shape(deckcraft_model::ShapeId(u32::try_from(shape).unwrap()))
                .and_then(|sh| sh.text.as_ref())
                .map(|t| t.paragraphs.iter().map(|p| p.text()).collect::<Vec<_>>().join("\n"))
                .unwrap_or_default()
        };
        for missing in [true, false] {
            // The second pass inserts a real take so both the failed and the successful path are
            // wrapped in the same document switch and session restore.
            s.execute("text.edit", &json!({"id": shape})).unwrap();
            s.execute("text.selectAll", &json!({})).unwrap();
            s.execute("text.insert", &json!({"text": "changed"})).unwrap();
            let path = std::env::temp_dir().join(format!("deckcraft-take-{}-{missing}.mp4", std::process::id()));
            if !missing {
                let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../media/tests/fixtures/clip-h264.mp4");
                std::fs::copy(fixture, &path).unwrap();
            }
            let stopped = crate::screen::StoppedRecording { path: path.clone(), frames: 1, width: 16, height: 16, duration_ms: 100 };
            let result = insert_take(&mut s, &stopped, Some((doc_a, slide_a)));
            if missing {
                assert!(result.is_err(), "a missing take file fails the insert");
            } else {
                assert!(result.is_ok(), "a real take inserts: {result:?}");
                assert!(!path.exists(), "the inserted take's temporary file is removed");
            }
            assert_eq!(s.active().unwrap().uid, doc_b, "the user stays in their document");
            let inserted = s.documents().iter().any(|d| {
                d.uid == doc_a && d.doc.slides.iter().any(|sl| sl.shapes.iter().any(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Media(_))))
            });
            assert_eq!(inserted, !missing, "the take lands on the destination only when it inserts (missing={missing})");
            s.finish_text_edit_session(true).unwrap();
            assert_eq!(text(&s, shape), "orig", "Cancel Text still restores the text the user was editing (missing={missing})");
            if !missing {
                assert!(
                    s.journal.iter().any(|(id, _)| id == "insert.video"),
                    "cancelling the text edit keeps the background insertion's journal entry"
                );
            }
            s.execute("text.exit", &json!({})).unwrap();
        }
    }

    /// Screen capture controls are not document edits: a metadata request (`targets`) must not
    /// settle or clear the user's open text-edit Cancel boundary, and none of them journals an
    /// undo step (the finished take gets its own step through `insert.video`).
    #[test]
    fn screen_controls_keep_the_open_text_edit_and_are_not_document_edits() {
        let mut s = ui_session();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let shape = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 200, 80], "text": "orig"})).unwrap()["id"].as_u64().unwrap();
        let text = |s: &Session| {
            s.doc()
                .unwrap()
                .shape(deckcraft_model::ShapeId(u32::try_from(shape).unwrap()))
                .and_then(|sh| sh.text.as_ref())
                .map(|t| t.paragraphs.iter().map(|p| p.text()).collect::<Vec<_>>().join("\n"))
                .unwrap_or_default()
        };
        s.execute("text.edit", &json!({"id": shape})).unwrap();
        s.execute("text.selectAll", &json!({})).unwrap();
        s.execute("text.insert", &json!({"text": "changed"})).unwrap();
        let _ = s.execute(CMD, &json!({"action": "targets"})).expect("targets lists host state");
        s.finish_text_edit_session(true).unwrap();
        assert_eq!(text(&s), "orig", "Cancel Text still restores the edit after a capture query");
        let spec = crate::cmd::find_command(CMD).expect("registered");
        assert!(!spec.journal && !spec.undoable, "screen capture controls are not document edits");
        s.execute("text.exit", &json!({})).unwrap();
    }

    /// A take finishing while the user works on another slide puts the editor's selection back
    /// after inserting on its destination slide, and leaves it alone when the insert fails.
    #[test]
    fn a_background_insert_keeps_the_users_slide_and_selection() {
        let mut s = Session::with_new();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let doc_uid = s.active().unwrap().uid;
        let slide0 = s.doc().unwrap().doc.slides[0].id;
        s.execute("slide.go", &json!({"index": 1})).unwrap();
        let shape = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 100, 50]})).unwrap()["id"].as_u64().unwrap();
        let shape = deckcraft_model::ShapeId(u32::try_from(shape).unwrap());
        let before = s.active().unwrap().selection.clone();
        assert_eq!(before.slide, 1);
        assert_eq!(before.shapes, vec![shape]);
        for missing in [true, false] {
            let path = std::env::temp_dir().join(format!("deckcraft-bg-take-{}-{missing}.mp4", std::process::id()));
            if !missing {
                let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../media/tests/fixtures/clip-h264.mp4");
                std::fs::copy(fixture, &path).unwrap();
            }
            let stopped = crate::screen::StoppedRecording { path: path.clone(), frames: 1, width: 16, height: 16, duration_ms: 100 };
            let result = insert_take(&mut s, &stopped, Some((doc_uid, slide0)));
            assert_eq!(result.is_ok(), !missing, "missing={missing}: {result:?}");
            let after = s.active().unwrap().selection.clone();
            assert_eq!(after.slide, before.slide, "the user's slide stays selected (missing={missing})");
            assert_eq!(after.shapes, before.shapes, "the user's selected shape stays selected (missing={missing})");
            assert_eq!(after.target, before.target);
            assert_eq!(after.slides, before.slides);
            assert_eq!(after.text, before.text);
            assert_eq!(after.cells, before.cells);
            let landed = s.doc().unwrap().doc.slides[0].shapes.iter().any(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Media(_)));
            assert_eq!(landed, !missing, "the take lands on its destination slide only when it inserts");
            if !missing {
                assert!(
                    s.doc().unwrap().doc.slides[0].shapes.iter().any(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Media(_))
                        && sh.tags.iter().any(|(k, v)| k == "deckcraft.recording" && v == "media")),
                    "the inserted take is tagged on the destination slide"
                );
            }
        }
    }

    /// A reissued SlideId after Undo must not redirect a background take to a different slide.
    #[test]
    fn a_reissued_slide_id_does_not_receive_an_old_take() {
        let mut s = Session::with_new();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let doc_uid = s.active().unwrap().uid;
        let slide0 = s.active().unwrap().doc.slides[0].id;
        let identity = s.active().unwrap().doc.slides[0].instance_id();
        {
            let st = s.doc_mut().unwrap();
            let doc = std::sync::Arc::make_mut(&mut st.doc);
            let replacement = deckcraft_model::Slide { id: slide0, ..Default::default() };
            doc.slides[0] = std::sync::Arc::new(replacement);
        }
        let path = std::env::temp_dir().join(format!("deckcraft-reissued-slide-take-{}.mp4", std::process::id()));
        let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../media/tests/fixtures/clip-h264.mp4");
        std::fs::copy(fixture, &path).unwrap();
        let stopped = crate::screen::StoppedRecording { path: path.clone(), frames: 1, width: 16, height: 16, duration_ms: 100 };
        let err = insert_take_bound(&mut s, &stopped, Some((doc_uid, slide0)), Some(identity)).unwrap_err();
        assert!(err.to_string().contains("replaced") || err.to_string().contains("deleted"), "{err}");
        assert!(
            !s.doc().unwrap().doc.slides[0].shapes.iter().any(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Media(_))),
            "the replacement slide did not receive the old take"
        );
        assert!(path.is_file(), "the take is kept for recovery");
        let _ = std::fs::remove_file(&path);
    }

    /// Ordinary copy-on-write edits keep the slide's instance identity, so a background take still
    /// lands on the slide it was recorded for.
    #[test]
    fn an_ordinary_slide_edit_keeps_the_destination_identity() {
        let mut s = Session::with_new();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let doc_uid = s.active().unwrap().uid;
        let slide0 = s.active().unwrap().doc.slides[0].id;
        let identity = s.active().unwrap().doc.slides[0].instance_id();
        let before = s.active().unwrap().doc.slides[0].clone();
        {
            let st = s.doc_mut().unwrap();
            let doc = std::sync::Arc::make_mut(&mut st.doc);
            let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
            slide.name = "edited during recording".into();
        }
        assert!(!std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc.slides[0]), "the edit reallocated the slide through copy-on-write");
        let path = std::env::temp_dir().join(format!("deckcraft-edited-slide-take-{}.mp4", std::process::id()));
        let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../media/tests/fixtures/clip-h264.mp4");
        std::fs::copy(fixture, &path).unwrap();
        let stopped = crate::screen::StoppedRecording { path: path.clone(), frames: 1, width: 16, height: 16, duration_ms: 100 };
        insert_take_bound(&mut s, &stopped, Some((doc_uid, slide0)), Some(identity)).expect("the edited slide still receives its take");
        assert!(
            s.doc().unwrap().doc.slides[0].shapes.iter().any(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Media(_))),
            "the take was inserted on the edited destination slide"
        );
        assert!(!path.exists(), "an inserted take removes its temporary file");
    }

    /// A take finishing while the user edits text in the same document preserves the Cancel Text
    /// boundary and stores the user's original selection in the insertion's undo entry.
    #[test]
    fn a_same_document_insert_preserves_the_text_edit_boundary_and_undo_selection() {
        let mut s = Session::with_new();
        s.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let doc_uid = s.active().unwrap().uid;
        let slide0 = s.active().unwrap().current_slide().unwrap().id;
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let shape = s.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 200, 80], "text": "orig"})).unwrap()["id"].as_u64().unwrap();
        let text = |s: &Session| {
            s.doc()
                .unwrap()
                .shape(deckcraft_model::ShapeId(u32::try_from(shape).unwrap()))
                .and_then(|sh| sh.text.as_ref())
                .map(|t| t.paragraphs.iter().map(|p| p.text()).collect::<Vec<_>>().join("\n"))
                .unwrap_or_default()
        };
        s.execute("text.edit", &json!({"id": shape})).unwrap();
        s.execute("text.selectAll", &json!({})).unwrap();
        s.execute("text.insert", &json!({"text": "changed"})).unwrap();
        // Keep history at one entry: the insertion must still find and update its own entry
        // even though push_undo trims the oldest step and the length does not grow.
        s.active_mut().unwrap().history.limit = 1;
        let saved = s.active().unwrap().selection.clone();
        let path = std::env::temp_dir().join(format!("deckcraft-same-doc-take-{}.mp4", std::process::id()));
        let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../media/tests/fixtures/clip-h264.mp4");
        std::fs::copy(fixture, &path).unwrap();
        let stopped = crate::screen::StoppedRecording { path: path.clone(), frames: 1, width: 16, height: 16, duration_ms: 100 };
        insert_take(&mut s, &stopped, Some((doc_uid, slide0))).expect("the take inserts");
        assert_eq!(s.active().unwrap().selection, saved, "the text selection is restored");
        assert_eq!(
            s.active().unwrap().history.undo.last().map(|e| &e.selection),
            Some(&saved),
            "the insertion undo entry restores the user's selection"
        );
        assert_eq!(text(&s), "changed", "the typed text stays until Cancel Text");
        s.finish_text_edit_session(true).unwrap();
        assert_eq!(text(&s), "orig", "Cancel Text restores the text after the background insertion");
        assert!(
            s.doc().unwrap().doc.slides[0].shapes.iter().any(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Media(_))),
            "Cancel Text keeps the inserted take on its destination slide"
        );
        // Cancel Text must leave the recording as its own undo step: Undo removes only the take
        // and keeps the reverted text and the unrelated rectangle.
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(text(&s), "orig", "Undo after Cancel Text keeps the reverted text");
        assert!(
            !s.doc().unwrap().doc.slides[0].shapes.iter().any(|sh| matches!(sh.kind, deckcraft_model::ShapeKind::Media(_))),
            "Undo after Cancel Text removes the recording"
        );
        assert!(
            s.doc()
                .unwrap()
                .doc
                .slides
                .iter()
                .flat_map(|slide| slide.shapes.iter())
                .any(|sh| sh.id == deckcraft_model::ShapeId(u32::try_from(shape).unwrap())),
            "Undo after Cancel Text leaves unrelated content intact"
        );
    }
}
