use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult, PreviewState};
use craft::ui::runtime::env::{Label, Word};
use craft::ui::sections::{DialogRole, FooterButton};
use deckcraft_engine::DocState;
use deckcraft_media::ClipParams;
use deckcraft_model::{MediaClip, ShapeId, ShapeKind};
use serde_json::json;

use crate::FilePlace;
use crate::media::{TrimPreviewFrame, TrimTarget};

fn selected_clips(st: &DocState) -> impl Iterator<Item = (ShapeId, &MediaClip)> {
    st.selected_shapes().into_iter().filter_map(|shape| {
        let ShapeKind::Media(clip) = &shape.kind else { return None };
        Some((shape.id, clip))
    })
}

pub(super) fn targets(st: Option<&DocState>) -> Vec<TrimTarget> {
    let Some(st) = st else { return Vec::new() };
    let place = FilePlace::capture(st);
    if place == FilePlace::Unspecified {
        return Vec::new();
    }
    selected_clips(st).map(|(shape, clip)| TrimTarget::capture(st.uid, place, shape, clip, &st.doc)).collect()
}

fn matching_targets(st: Option<&DocState>, opened: &[TrimTarget]) -> bool {
    let Some(st) = st else { return opened.is_empty() };
    let place = FilePlace::capture(st);
    if place == FilePlace::Unspecified {
        return opened.is_empty();
    }
    let mut current = selected_clips(st);
    opened.iter().all(|target| current.next().is_some_and(|(shape, clip)| target.matches(st.uid, place, shape, clip, &st.doc)))
        && current.next().is_none()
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
    let first = st.filter(|st| FilePlace::capture(st) != FilePlace::Unspecified).and_then(|st| selected_clips(st).next());
    let video = first.is_some_and(|(_, clip)| clip.video);
    let can_preview = first.is_some();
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
    if app.show.is_some() {
        return Err(tl!("Stop the slide show before previewing a clip.").into());
    }
    let st = app.session.active().ok_or_else(|| tl!("No presentation is open."))?;
    let shape = st.shape(target.shape).ok_or_else(|| tl!("The clip is no longer selected."))?;
    let ShapeKind::Media(clip) = &shape.kind else { return Err(tl!("The selected object is no longer a media clip.").into()) };
    if !target.matches(st.uid, FilePlace::capture(st), shape.id, clip, &st.doc) {
        return Err(tl!("The selected media changed while Trim Media was open.").into());
    }
    let trim = ClipParams::from_ms(trim_ms(fields, "start"), trim_ms(fields, "end"), trim_ms(fields, "fin"), trim_ms(fields, "fout"), clip.volume);
    app.media.start_trim_preview(target, &st.doc, clip, trim, app.clock.now())
}

pub(super) fn each_pass(app: &mut crate::SlideApp, ctx: &egui::Context, dialog: &mut HostedParamDialog) {
    let valid = matching_targets(app.session.active(), &app.dialogs.trim_targets);
    match dialog.take_action().as_deref() {
        Some("playTrim") => {
            let result = app
                .dialogs
                .trim_targets
                .first()
                .filter(|_| valid)
                .cloned()
                .ok_or_else(|| tl!("The selected media changed while Trim Media was open. Reopen Trim Media before previewing.").to_owned())
                .and_then(|target| play_preview(app, target, dialog.fields()));
            dialog.set_notes(result.err().map(Label::from).into_iter().collect());
            ctx.request_repaint();
        }
        Some("stopTrim") => {
            app.media.stop_trim_preview();
            dialog.set_notes(Vec::new());
        }
        _ => {}
    }
    let selected = app.dialogs.trim_targets.first().filter(|_| valid);
    match app.media.trim_preview_frame(ctx, selected) {
        Ok(TrimPreviewFrame::Video(frame)) => {
            dialog.set_preview(Some(frame.map_or(PreviewState::Pending(None), PreviewState::Ready)));
        }
        Ok(TrimPreviewFrame::Inactive | TrimPreviewFrame::Playing) => dialog.set_preview(None),
        Err(error) => {
            dialog.set_preview(None);
            dialog.set_notes(vec![Label::from(error)]);
        }
    }
    if let Some(warning) = app.media.trim_preview_warning() {
        dialog.set_notes(vec![Label::from(warning)]);
    }
}

/// Stores accepted seconds as rounded milliseconds for the selected media.
pub(crate) fn finish(app: &mut crate::SlideApp, result: &ParamResult, _host: &mut craft::ui::dialog::DialogHost) -> Result<(), String> {
    if !matching_targets(app.session.active(), &app.dialogs.trim_targets) {
        return Err(tl!("The selected media changed while Trim Media was open. Reopen Trim Media before applying.").into());
    }
    if app.dialogs.trim_targets.is_empty() {
        return Err(tl!("Select a media clip before applying a trim.").into());
    }
    let ms = |key| trim_ms(&result.fields, key);
    app.run("media.options", json!({"trimStart": ms("start"), "trimEnd": ms("end"), "fadeIn": ms("fin"), "fadeOut": ms("fout")})).map(|_| ())
}

#[cfg(test)]
mod trim_media_tests {
    use std::sync::Arc;

    use deckcraft_engine::{DocState, Session};
    use deckcraft_geom::Xfrm;
    use deckcraft_model::{Layout, LayoutId, LayoutType, MasterId, MediaClip, MediaId, Presentation, Shape, ShapeId, ShapeKind, SlideId};
    use egui_kittest::kittest::Queryable;
    use serde_json::json;

    use super::trim_seed;
    use crate::FilePlace;
    use crate::media::TrimTarget;

    fn target(shape: u32, media: u32, source: Arc<Vec<u8>>) -> TrimTarget {
        TrimTarget {
            document: 1,
            place: FilePlace::Slide(SlideId(1)),
            shape: ShapeId(shape),
            clip: MediaClip { media: MediaId(media), ..Default::default() },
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

    fn session_with_adjacent_media_layouts() -> (Session, usize, ShapeId, LayoutId, LayoutId) {
        let mut doc = Presentation::default();
        let media = doc.add_media("layout.wav", "audio/wav", vec![1, 2, 3]).expect("media");
        let first = LayoutId(doc.alloc_id().expect("first layout id"));
        let second = LayoutId(doc.alloc_id().expect("second layout id"));
        let shared = ShapeId(500_000);
        let shape = Shape {
            id: shared,
            name: "Shared local media id".into(),
            kind: ShapeKind::Media(MediaClip { media, trim_start_ms: 100, ..Default::default() }),
            ..Default::default()
        };
        let master = Arc::make_mut(&mut doc.masters[0]);
        let first_index = master.layouts.len();
        master.layouts.push(Layout {
            id: first,
            name: "First unused layout".into(),
            kind: LayoutType::Custom,
            shapes: vec![shape.clone()],
            ..Default::default()
        });
        master.layouts.push(Layout {
            id: second,
            name: "Adjacent unused layout".into(),
            kind: LayoutType::Custom,
            shapes: vec![shape],
            ..Default::default()
        });
        let mut state = DocState::new(doc, None, "trim layout identity test".into());
        state.selection.target = deckcraft_engine::Target::Layout { master: 0, layout: first_index };
        state.selection.shapes = vec![shared];
        let mut session = Session::new();
        session.add_document(state);
        (session, first_index, shared, first, second)
    }

    fn dialog_control(harness: &mut egui_kittest::Harness<'static, crate::SlideApp>, method: &str, params: serde_json::Value) {
        let ctx = harness.ctx.clone();
        crate::dialogs::control(harness.state_mut(), &ctx, method, &params).unwrap().unwrap();
        crate::dialogs::pump(harness.state_mut(), &ctx);
    }

    #[test]
    fn hosted_trim_play_is_rejected_while_a_show_is_active() {
        let (mut session, first, _) = session_with_two_clips();
        let state = session.active_mut().unwrap();
        let doc = Arc::make_mut(&mut state.doc);
        let slide = Arc::make_mut(&mut doc.slides[0]);
        let shape = slide.shapes.iter_mut().find(|shape| shape.id == first).unwrap();
        let ShapeKind::Media(clip) = &mut shape.kind else { panic!("selected shape is media") };
        clip.volume = 0.0;
        clip.duration_ms = 10_000;
        let mut harness = crate::test_harness::harness(session, crate::Services::default());
        dialog_control(&mut harness, "ui.dialog.open", json!({"id": "trim", "fields": {"start": 0.5}}));
        harness.run_steps(2);

        harness.get_by_label("Play Preview").click();
        harness.run_steps(3);
        assert!(harness.state().media.has_trim_preview_voice(), "the hosted action starts the preview voice before a show");

        harness.get_by_label("Stop Preview").click();
        harness.run_steps(3);
        assert!(!harness.state().media.has_trim_preview_voice(), "the hosted Stop Preview action removes the voice");

        harness.get_by_label("Play Preview").click();
        harness.run_steps(3);
        assert!(harness.state().media.has_trim_preview_voice(), "the hosted Play Preview action can start a new voice after Stop Preview");

        harness.state_mut().start_show(0, false);
        harness.run_steps(2);
        harness.get_by_label("Play Preview").click();
        harness.run_steps(3);

        assert!(harness.state().show.is_some());
        assert!(!harness.state().media.has_trim_preview_voice(), "the hosted action cannot start the preview voice during a show");
        assert!(harness.query_by_label("Stop the slide show before previewing a clip.").is_some(), "the dialog reports why preview did not start");
    }

    #[test]
    fn hosted_trim_preview_shows_the_translated_decode_error() {
        const ERROR: &str = "DeckCraft couldn't decode audio for preview.";
        const TRANSLATED: &str = "Die Audiovorschau konnte nicht dekodiert werden.";
        crate::i18n::use_fixture(
            "de",
            "@id\tlanguage.name\tDeutsch\n\tDeckCraft couldn't decode audio for preview.\tDie Audiovorschau konnte nicht dekodiert werden.\n",
        );
        let (mut session, first, _) = session_with_two_clips();
        let state = session.active_mut().unwrap();
        let doc = Arc::make_mut(&mut state.doc);
        let slide = Arc::make_mut(&mut doc.slides[0]);
        let shape = slide.shapes.iter_mut().find(|shape| shape.id == first).unwrap();
        let ShapeKind::Media(clip) = &mut shape.kind else { panic!("selected shape is media") };
        clip.duration_ms = 1000;
        clip.volume = 1.0;
        let mut harness = crate::test_harness::harness(session, crate::Services::default());
        harness.state_mut().run("app.language", json!({"language": "de"})).unwrap();
        harness.run_steps(3);
        dialog_control(&mut harness, "ui.dialog.open", json!({"id": "trim"}));
        harness.run_steps(2);

        for (language, expected, other) in [("de", TRANSLATED, ERROR), ("en", ERROR, TRANSLATED)] {
            harness.state_mut().run("app.language", json!({"language": language})).unwrap();
            harness.run_steps(3);
            harness.get_by_label("Play Preview").click();
            harness.run_steps(3);
            assert!(harness.query_by_label(expected).is_some());
            assert!(harness.query_by_label(other).is_none());
            assert!(!harness.state().media.has_trim_preview_voice());
        }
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

        assert!(opened != current);
        assert!(opened == [target(10, 1, source)]);
    }

    #[test]
    fn trim_target_binds_same_local_shape_id_to_its_slide() {
        let source = Arc::new(vec![1, 2, 3]);
        let opened = target(10, 1, source.clone());
        let mut active_elsewhere = target(10, 1, source);
        active_elsewhere.place = FilePlace::Slide(SlideId(2));

        assert!(opened != active_elsewhere);
    }

    #[test]
    fn trim_target_binds_same_local_shape_id_to_its_shape_tree() {
        let source = Arc::new(vec![1, 2, 3]);
        let opened = target(10, 1, source.clone());
        let mut in_layout_tree = target(10, 1, source);
        in_layout_tree.place = FilePlace::Layout { master: MasterId(1), layout: LayoutId(2) };

        assert!(opened != in_layout_tree);
    }

    #[test]
    fn trim_acceptance_rejects_replaced_media_on_the_same_shape() {
        let opened = vec![target(10, 1, Arc::new(vec![1, 2, 3]))];
        let current = vec![target(10, 1, Arc::new(vec![1, 2, 3]))];

        assert!(opened != current);
    }

    #[test]
    fn applying_trim_without_a_clip_reports_a_translated_status() {
        crate::i18n::use_fixture(
            "de",
            "@id\tlanguage.name\tDeutsch\n\tSelect a media clip before applying a trim.\tWählen Sie einen Medienclip aus, bevor Sie ihn kürzen.\n",
        );
        let mut harness = crate::test_harness::harness(Session::with_new(), crate::Services::default());
        harness.state_mut().run("app.language", json!({"language": "de"})).unwrap();
        harness.run_steps(3);
        let history = harness.state().session.active().unwrap().history.undo.len();
        dialog_control(&mut harness, "ui.dialog.open", json!({"id": "trim"}));
        dialog_control(&mut harness, "ui.dialog.confirm", json!({"dialog": "top"}));
        assert_eq!(harness.state().fresh_status(), Some("Wählen Sie einen Medienclip aus, bevor Sie ihn kürzen."));
        assert_eq!(harness.state().session.active().unwrap().history.undo.len(), history);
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
    fn trim_rejects_an_intervening_options_edit_on_the_same_clip() {
        let (mut session, first, _) = session_with_two_clips();
        let state = session.active_mut().unwrap();
        let doc = Arc::make_mut(&mut state.doc);
        let slide = Arc::make_mut(&mut doc.slides[0]);
        let shape = slide.shapes.iter_mut().find(|shape| shape.id == first).unwrap();
        let ShapeKind::Media(clip) = &mut shape.kind else { panic!("selected shape is media") };
        clip.volume = 0.0;
        clip.duration_ms = 10_000;
        let mut harness = crate::test_harness::harness(session, crate::Services::default());

        dialog_control(&mut harness, "ui.dialog.open", json!({"id": "trim", "fields": {"start": 0.5}}));
        harness.run_steps(2);
        harness.get_by_label("Play Preview").click();
        harness.run_steps(3);
        assert!(harness.state().media.has_trim_preview_voice());

        harness.state_mut().session.execute("media.options", &json!({"trimStart": 700})).unwrap();
        let after_edit = harness.state().session.active().unwrap().history.undo.len();
        harness.run_steps(3);
        assert!(!harness.state().media.has_trim_preview_voice());
        harness.get_by_label("Play Preview").click();
        harness.run_steps(3);
        assert!(!harness.state().media.has_trim_preview_voice());
        assert!(harness.query_by_label("The selected media changed while Trim Media was open. Reopen Trim Media before previewing.").is_some());

        dialog_control(&mut harness, "ui.dialog.confirm", json!({"dialog": "top"}));
        let state = harness.state().session.active().unwrap();
        let ShapeKind::Media(clip) = &state.shape(first).unwrap().kind else { panic!("selected shape remains media") };
        assert_eq!(clip.trim_start_ms, 700);
        assert_eq!(state.history.undo.len(), after_edit);

        dialog_control(&mut harness, "ui.dialog.open", json!({"id": "trim", "fields": {"start": 0.9}}));
        dialog_control(&mut harness, "ui.dialog.confirm", json!({"dialog": "top"}));
        let state = harness.state().session.active().unwrap();
        let ShapeKind::Media(clip) = &state.shape(first).unwrap().kind else { panic!("selected shape remains media") };
        assert_eq!(clip.trim_start_ms, 900);
        assert_eq!(state.history.undo.len(), after_edit + 1);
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
    fn trim_apply_rejects_same_local_shape_id_after_layout_slot_rebinds() {
        let (session, layout_index, shared, removed_layout, retained_layout) = session_with_adjacent_media_layouts();
        let mut harness = crate::test_harness::harness(session, crate::Services::default());
        dialog_control(&mut harness, "ui.dialog.open", json!({"id": "trim", "fields": {"start": 0.5}}));
        harness.state_mut().session.execute("master.deleteLayout", &json!({})).expect("delete the unreferenced layout while Trim remains open");
        let state = harness.state().session.active().unwrap();
        assert_eq!(state.selection.target, deckcraft_engine::Target::Layout { master: 0, layout: layout_index });
        let master = &state.doc.masters[0];
        assert!(master.layout(removed_layout).is_none());
        assert!(master.layout(retained_layout).is_some());
        assert_eq!(FilePlace::capture(state), FilePlace::Layout { master: master.id, layout: retained_layout });
        let after_delete_history = state.history.undo.len();

        dialog_control(&mut harness, "ui.dialog.confirm", json!({"dialog": "top"}));

        let state = harness.state().session.active().unwrap();
        let master = &state.doc.masters[0];
        let replacement = master.layout(retained_layout).expect("replacement layout remains");
        let clip = match &replacement.shapes.iter().find(|shape| shape.id == shared).expect("same local ID").kind {
            ShapeKind::Media(clip) => clip,
            _ => panic!("replacement target remains media"),
        };
        assert_eq!(clip.trim_start_ms, 100, "Apply rejects a changed stable layout target");
        assert_eq!(state.history.undo.len(), after_delete_history, "Apply adds no edit to the delete command");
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
