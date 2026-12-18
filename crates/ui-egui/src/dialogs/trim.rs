use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult, PreviewState};
use craft::ui::runtime::env::{Label, Word};
use craft::ui::sections::{DialogRole, FooterButton};
use deckcraft_engine::DocState;
use deckcraft_media::ClipParams;
use deckcraft_model::ShapeKind;
use serde_json::json;

use crate::media::{TrimPreviewFrame, TrimTarget};

pub(super) fn target(st: Option<&DocState>) -> Option<TrimTarget> {
    targets(st).into_iter().next()
}

pub(super) fn targets(st: Option<&DocState>) -> Vec<TrimTarget> {
    let Some(st) = st else { return Vec::new() };
    st.selected_shapes()
        .into_iter()
        .filter_map(|shape| {
            let ShapeKind::Media(clip) = &shape.kind else { return None };
            let source = st.doc.media(clip.media).map(|item| item.data.clone());
            let slide = (st.selection.target == deckcraft_engine::Target::Slides)
                .then(|| st.doc.slides.get(st.selection.slide).map(|slide| slide.id))
                .flatten();
            Some(TrimTarget { document: st.uid, target: st.selection.target, slide, shape: shape.id, media: clip.media, source })
        })
        .collect()
}

fn same_targets(opened: &[TrimTarget], current: &[TrimTarget]) -> bool {
    opened == current
}

/// Seconds for start trim, end trim, fade in and fade out of the first selected media clip.
pub(super) fn trim_seed(st: Option<&deckcraft_engine::DocState>) -> [f64; 4] {
    st.and_then(|st| {
        st.selected_shapes().into_iter().find_map(|sh| match &sh.kind {
            deckcraft_model::ShapeKind::Media(clip) => {
                Some([clip.trim_start_ms, clip.trim_end_ms, clip.fade_in_ms, clip.fade_out_ms].map(|ms| f64::from(ms) / 1000.0))
            }
            _ => None,
        })
    })
    .unwrap_or([0.0; 4])
}

/// Opens Trim Media with seconds fields, without a unit selector.
pub(crate) fn open(app: &crate::SlideApp, ctx: &egui::Context, _params: &serde_json::Value) -> HostedParamDialog {
    let st = app.session.active();
    let seed = trim_seed(st);
    let shape = target(st).and_then(|target| st?.shape(target.shape));
    let video = shape.is_some_and(|shape| matches!(&shape.kind, ShapeKind::Media(clip) if clip.video));
    let can_preview = shape.is_some();
    // The rows are built on each pass, so their translated labels follow a language switch.
    HostedParamDialog::new(ctx, "trim", DialogFields::new(), move |fields| {
        let rows = [("start", "Start time (s):"), ("end", "End trim (s):"), ("fin", "Fade in (s):"), ("fout", "Fade out (s):")]
            .into_iter()
            .zip(seed)
            .map(|((key, label), value)| Param::new(key, Word::plain(crate::i18n::t(label)), ParamKind::number(Some(0.0), None, value, 0.1, 3)))
            .collect::<Vec<_>>();
        ParamDialog::new("trim", Word::plain(tl!("Trim Media")), rows)
            .layout(ParamLayout::Document)
            .caption_column(true)
            .values(Bind::bound(fields))
            .previews(video)
            .extra_buttons(vec![
                ("playTrim".into(), FooterButton::new(tl!("Play Preview"), DialogRole::Other).stays_open(true).enabled(can_preview)),
                ("stopTrim".into(), FooterButton::new(tl!("Stop Preview"), DialogRole::Other).stays_open(true).enabled(can_preview)),
            ])
    })
}

fn trim_ms(fields: &DialogFields, key: &str) -> u32 {
    (fields.number(key).unwrap_or(0.0) * 1000.0).round() as u32
}

fn play_preview(app: &mut crate::SlideApp, target: TrimTarget, fields: &DialogFields) -> Result<(), String> {
    let st = app.session.active().ok_or("No presentation is open.")?;
    let shape = st.shape(target.shape).ok_or("The clip is no longer selected.")?;
    let ShapeKind::Media(clip) = &shape.kind else { return Err("The selected object is no longer a media clip.".into()) };
    let slide =
        (st.selection.target == deckcraft_engine::Target::Slides).then(|| st.doc.slides.get(st.selection.slide).map(|slide| slide.id)).flatten();
    if !target.matches(st.uid, st.selection.target, slide, shape.id, clip, &st.doc) {
        return Err("The selected media changed while Trim Media was open.".into());
    }
    let trim = ClipParams::from_ms(trim_ms(fields, "start"), trim_ms(fields, "end"), trim_ms(fields, "fin"), trim_ms(fields, "fout"), clip.volume);
    app.media.start_trim_preview(target, &st.doc, clip, trim, app.clock.now())
}

pub(super) fn each_pass(app: &mut crate::SlideApp, ctx: &egui::Context, dialog: &mut HostedParamDialog) {
    let current = targets(app.session.active());
    let selected = same_targets(&current, &app.dialogs.trim_targets).then(|| current.first().cloned()).flatten();
    for action in dialog.take_actions() {
        match action.as_str() {
            "playTrim" => {
                let result = selected
                    .as_ref()
                    .ok_or_else(|| "Select the original clip before previewing.".to_owned())
                    .and_then(|target| play_preview(app, target.clone(), dialog.fields()));
                dialog.set_notes(result.err().map(Label::from).into_iter().collect());
                ctx.request_repaint();
            }
            "stopTrim" => {
                app.media.stop_trim_preview();
                dialog.set_notes(Vec::new());
            }
            _ => {}
        }
    }
    match app.media.trim_preview_frame(ctx, selected.as_ref()) {
        Ok(TrimPreviewFrame::Video(frame)) => {
            dialog.set_preview(Some(frame.map_or(PreviewState::Pending(None), PreviewState::Ready)));
        }
        Ok(TrimPreviewFrame::Inactive | TrimPreviewFrame::Playing) => dialog.set_preview(None),
        Err(error) => {
            dialog.set_preview(None);
            dialog.set_notes(vec![Label::from(error)]);
        }
    }
}

/// Stores accepted seconds as rounded milliseconds for the selected media.
pub(crate) fn finish(app: &mut crate::SlideApp, result: &ParamResult, _host: &mut craft::ui::dialog::DialogHost) -> Result<(), String> {
    if !same_targets(&targets(app.session.active()), &app.dialogs.trim_targets) {
        return Err("The selected media changed while Trim Media was open. Reopen Trim Media before applying.".into());
    }
    let ms = |key| trim_ms(&result.fields, key);
    app.run("media.options", json!({"trimStart": ms("start"), "trimEnd": ms("end"), "fadeIn": ms("fin"), "fadeOut": ms("fout")})).map(|_| ())
}

#[cfg(test)]
mod trim_media_tests {
    use std::sync::Arc;

    use deckcraft_engine::{DocState, Session};
    use deckcraft_geom::Xfrm;
    use deckcraft_model::{MediaClip, MediaId, Presentation, ShapeId, ShapeKind, SlideId};
    use serde_json::json;

    use super::{same_targets, trim_seed};
    use crate::media::TrimTarget;

    fn target(shape: u32, media: u32, source: Arc<Vec<u8>>) -> TrimTarget {
        TrimTarget {
            document: 1,
            target: deckcraft_engine::Target::Slides,
            slide: Some(SlideId(1)),
            shape: ShapeId(shape),
            media: MediaId(media),
            source: Some(source),
        }
    }

    fn session_with_two_clips() -> (Session, ShapeId, ShapeId) {
        let mut doc = Presentation::default();
        let first_media = doc.add_media("first.wav", "audio/wav", vec![1]).expect("first media");
        let second_media = doc.add_media("second.wav", "audio/wav", vec![2]).expect("second media");
        let slide = Arc::make_mut(&mut doc.slides[0]);
        for (raw_id, media) in [(101, first_media), (102, second_media)] {
            let mut shape = slide.shapes[0].clone();
            shape.id = ShapeId(raw_id);
            shape.xfrm = Some(Xfrm::new(0.0, 0.0, 100.0, 60.0));
            shape.kind = ShapeKind::Media(MediaClip { media, trim_start_ms: 100, ..Default::default() });
            slide.shapes.push(shape);
        }
        let first = ShapeId(101);
        let second = ShapeId(102);
        let mut state = DocState::new(doc, None, "trim target test".into());
        state.selection.shapes = vec![first];
        let mut session = Session::new();
        session.add_document(state);
        (session, first, second)
    }

    fn session_with_same_shape_id_on_two_slides() -> (Session, ShapeId) {
        let mut doc = Presentation::default();
        let media = doc.add_media("shared.wav", "audio/wav", vec![1]).expect("media");
        let shared = ShapeId(101);
        let second_slide = {
            let slide = Arc::make_mut(&mut doc.slides[0]);
            let mut shape = slide.shapes[0].clone();
            shape.id = shared;
            shape.xfrm = Some(Xfrm::new(0.0, 0.0, 100.0, 60.0));
            shape.kind = ShapeKind::Media(MediaClip { media, trim_start_ms: 100, ..Default::default() });
            slide.shapes.push(shape);
            let mut second = slide.clone();
            second.id = SlideId(2);
            second
        };
        doc.slides.push(Arc::new(second_slide));
        let mut state = DocState::new(doc, None, "duplicate local shape id".into());
        state.selection.slide = 0;
        state.selection.shapes = vec![shared];
        let mut session = Session::new();
        session.add_document(state);
        (session, shared)
    }

    fn dialog_control(harness: &mut egui_kittest::Harness<'static, crate::SlideApp>, method: &str, params: serde_json::Value) {
        let ctx = harness.ctx.clone();
        crate::dialogs::control(harness.state_mut(), &ctx, method, &params).unwrap().unwrap();
        crate::dialogs::pump(harness.state_mut(), &ctx);
    }

    #[test]
    fn trim_dialog_reads_the_selected_clip() {
        assert_eq!(trim_seed(None), [0.0; 4]);
        let mut doc = Presentation::default();
        let clip = MediaClip { trim_start_ms: 1500, trim_end_ms: 250, fade_in_ms: 333, fade_out_ms: 1000, ..Default::default() };
        let expected = [clip.trim_start_ms, clip.trim_end_ms, clip.fade_in_ms, clip.fade_out_ms].map(|ms| f64::from(ms) / 1000.0);
        let media_id = {
            let slide = Arc::make_mut(&mut doc.slides[0]);
            let title = slide.shapes[0].id;
            let mut media = slide.shapes[0].clone();
            media.id = ShapeId(900);
            media.kind = ShapeKind::Media(clip);
            slide.shapes.push(media);
            (title, ShapeId(900))
        };
        let mut st = deckcraft_engine::DocState::new(doc, None, "t".into());
        st.selection.shapes = vec![media_id.0];
        assert_eq!(trim_seed(Some(&st)), [0.0; 4], "a title shape is not a clip");
        st.selection.shapes = vec![media_id.0, media_id.1];
        assert_eq!(trim_seed(Some(&st)), expected);
    }

    #[test]
    fn trim_acceptance_rejects_a_changed_selected_shape() {
        let source = Arc::new(vec![1, 2, 3]);
        let opened = vec![target(10, 1, source.clone())];
        let current = vec![target(11, 1, source.clone())];

        assert!(!same_targets(&opened, &current));
        assert!(same_targets(&opened, &[target(10, 1, source)]));
    }

    #[test]
    fn trim_target_binds_same_local_shape_id_to_its_slide() {
        let source = Arc::new(vec![1, 2, 3]);
        let opened = target(10, 1, source.clone());
        let mut active_elsewhere = target(10, 1, source);
        active_elsewhere.slide = Some(SlideId(2));

        assert!(opened != active_elsewhere);
    }

    #[test]
    fn trim_target_binds_same_local_shape_id_to_its_shape_tree() {
        let source = Arc::new(vec![1, 2, 3]);
        let opened = target(10, 1, source.clone());
        let mut in_layout_tree = target(10, 1, source);
        in_layout_tree.target = deckcraft_engine::Target::Layout { master: 0, layout: 0 };

        assert!(opened != in_layout_tree);
    }

    #[test]
    fn trim_acceptance_rejects_replaced_media_on_the_same_shape() {
        let opened = vec![target(10, 1, Arc::new(vec![1, 2, 3]))];
        let current = vec![target(10, 1, Arc::new(vec![1, 2, 3]))];

        assert!(!same_targets(&opened, &current));
    }

    #[test]
    fn trim_apply_rejects_selection_change_without_edit_or_undo() {
        let (session, first, second) = session_with_two_clips();
        let mut harness = crate::test_harness::harness(session, crate::Services::default());
        let before_history = harness.state().session.active().unwrap().history.undo.len();
        dialog_control(&mut harness, "ui.dialog.open", json!({"id": "trim", "fields": {"start": 0.5}}));
        harness.state_mut().session.active_mut().unwrap().selection.shapes = vec![second];
        dialog_control(&mut harness, "ui.dialog.confirm", json!({"dialog": "top"}));

        let state = harness.state().session.active().unwrap();
        let first_clip = match &state.shape(first).unwrap().kind {
            ShapeKind::Media(clip) => clip,
            _ => panic!("first target remains media"),
        };
        let second_clip = match &state.shape(second).unwrap().kind {
            ShapeKind::Media(clip) => clip,
            _ => panic!("second target remains media"),
        };
        assert_eq!(first_clip.trim_start_ms, 100);
        assert_eq!(second_clip.trim_start_ms, 100);
        assert_eq!(state.history.undo.len(), before_history);
    }

    #[test]
    fn trim_apply_rejects_same_shape_id_on_a_different_slide() {
        let (session, shared) = session_with_same_shape_id_on_two_slides();
        let mut harness = crate::test_harness::harness(session, crate::Services::default());
        let before_history = harness.state().session.active().unwrap().history.undo.len();
        dialog_control(&mut harness, "ui.dialog.open", json!({"id": "trim", "fields": {"start": 0.5}}));
        let state = harness.state_mut().session.active_mut().unwrap();
        state.selection.slide = 1;
        state.selection.shapes = vec![shared];
        dialog_control(&mut harness, "ui.dialog.confirm", json!({"dialog": "top"}));

        let state = harness.state().session.active().unwrap();
        for slide in &state.doc.slides {
            let clip = slide.shapes.iter().find(|shape| shape.id == shared).expect("same-id clip on each slide");
            let ShapeKind::Media(clip) = &clip.kind else { panic!("same-id shape remains media") };
            assert_eq!(clip.trim_start_ms, 100);
        }
        assert_eq!(state.history.undo.len(), before_history);
    }

    #[test]
    fn trim_apply_keeps_original_target_and_is_one_undo_step() {
        let (session, first, _) = session_with_two_clips();
        let mut harness = crate::test_harness::harness(session, crate::Services::default());
        let before_history = harness.state().session.active().unwrap().history.undo.len();
        dialog_control(&mut harness, "ui.dialog.open", json!({"id": "trim", "fields": {"start": 0.5}}));
        dialog_control(&mut harness, "ui.dialog.confirm", json!({"dialog": "top"}));

        let state = harness.state_mut().session.active_mut().unwrap();
        let clip = match &state.shape(first).unwrap().kind {
            ShapeKind::Media(clip) => clip,
            _ => panic!("original target remains media"),
        };
        assert_eq!(clip.trim_start_ms, 500);
        assert_eq!(state.history.undo.len(), before_history + 1);
        harness.state_mut().session.execute("edit.undo", &json!({})).unwrap();
        let restored = harness.state().session.active().unwrap();
        let clip = match &restored.shape(first).unwrap().kind {
            ShapeKind::Media(clip) => clip,
            _ => panic!("original target remains media after undo"),
        };
        assert_eq!(clip.trim_start_ms, 100);
    }
}
