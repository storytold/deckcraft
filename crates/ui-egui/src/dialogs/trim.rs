use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::runtime::env::Word;
use serde_json::json;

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
    let seed = trim_seed(app.session.active());
    // The rows are built on each pass, so their translated labels follow a language switch.
    HostedParamDialog::new(ctx, "trim", DialogFields::new(), move |fields| {
        let rows = [("start", "Start time (s):"), ("end", "End trim (s):"), ("fin", "Fade in (s):"), ("fout", "Fade out (s):")]
            .into_iter()
            .zip(seed)
            .map(|((key, label), value)| Param::new(key, Word::plain(crate::i18n::t(label)), ParamKind::number(Some(0.0), None, value, 0.1, 3)))
            .collect::<Vec<_>>();
        ParamDialog::new("trim", Word::plain(tl!("Trim Media")), rows).layout(ParamLayout::Document).caption_column(true).values(Bind::bound(fields))
    })
}

/// Stores accepted seconds as rounded milliseconds for the selected media.
pub(crate) fn finish(app: &mut crate::SlideApp, result: &ParamResult, _host: &mut craft::ui::dialog::DialogHost) -> Result<(), String> {
    let ms = |key| (result.fields.number(key).unwrap_or(0.0) * 1000.0).round() as u32;
    app.run("media.options", json!({"trimStart": ms("start"), "trimEnd": ms("end"), "fadeIn": ms("fin"), "fadeOut": ms("fout")})).map(|_| ())
}

#[cfg(test)]
mod trim_media_tests {
    use std::sync::Arc;

    use deckcraft_model::{MediaClip, Presentation, ShapeId, ShapeKind};

    use super::trim_seed;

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
}
