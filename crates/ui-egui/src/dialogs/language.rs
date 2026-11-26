use super::SlideApp;

/// The selection's proofing language and whether it's marked Do Not Check Spelling: the run at
/// the caret, else the first run of the first selected shape; US English when none says.
pub fn selected_language(app: &SlideApp) -> (String, bool) {
    let Some(st) = app.session.active() else { return ("en-US".into(), false) };
    let run = |sh: &deckcraft_model::Shape, at: Option<(usize, usize)>| -> Option<deckcraft_model::RunProps> {
        let t = sh.text.as_ref()?;
        if let Some((p, c)) = at {
            let para = t.paragraphs.get(p)?;
            let mut n = 0;
            for r in &para.runs {
                n += r.char_len();
                if c <= n {
                    return Some(r.props.clone());
                }
            }
            return para.runs.last().map(|r| r.props.clone());
        }
        t.paragraphs.iter().flat_map(|p| &p.runs).next().map(|r| r.props.clone())
    };
    let props = match &st.selection.text {
        Some(t) if !t.notes && t.cell.is_none() => st.shape(t.shape).and_then(|sh| run(sh, Some(t.caret))),
        _ => st.selection.shapes.first().and_then(|id| st.shape(*id)).and_then(|sh| run(sh, None)),
    };
    let props = props.unwrap_or_default();
    (props.lang.unwrap_or_else(|| "en-US".into()), props.no_proof == Some(true))
}

use craft::ui::patterns::form_dialogs::{HostedParamDialog, ParamResult};

/// Opens this hosted form with the supplied parameters.
#[allow(dead_code)] // P3(dialogs-w10): dl.A9
pub(crate) fn open(app: &crate::SlideApp, ctx: &egui::Context, params: &serde_json::Value) -> HostedParamDialog {
    let _ = (app, ctx, params);
    todo!("dl.A9")
}

/// Applies an accepted form result.
#[allow(dead_code)] // P3(dialogs-w10): dl.A9
pub(crate) fn finish(app: &mut crate::SlideApp, result: &ParamResult, host: &mut craft::ui::dialog::DialogHost) -> Result<(), String> {
    // P3(dialogs-w10): dl.A9
    let _ = host;
    let _ = (app, result);
    todo!("dl.A9")
}
