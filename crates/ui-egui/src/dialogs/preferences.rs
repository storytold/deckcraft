use super::{Dialog, SlideApp, Value, json, theme};

/// What the Preferences dialog can change, as it was when the dialog opened.
pub(super) fn preferences_snapshot(app: &SlideApp) -> Value {
    json!({
        "dark": app.ui.brightness == theme::Brightness::Dark,
        "uiScale": app.ui.ui_scale,
        "prefs": serde_json::to_value(&app.session.prefs).unwrap_or(Value::Null),
    })
}

/// Puts back the settings the Preferences dialog opened with (Cancel, Esc, the close button).
pub(super) fn restore_preferences(app: &mut SlideApp, d: &Dialog) {
    let Some(before) = d.params.get("before") else { return };
    if let Some(dark) = before.get("dark").and_then(Value::as_bool)
        && dark != (app.ui.brightness == theme::Brightness::Dark)
    {
        let _ = app.run("view.dark", json!({ "on": dark }));
    }
    if let Some(scale) = before.get("uiScale").and_then(Value::as_f64) {
        app.ui.ui_scale = scale as f32;
    }
    if let Some(prefs) = before.get("prefs").and_then(|p| serde_json::from_value(p.clone()).ok()) {
        app.session.prefs = prefs;
    }
}

/// Opens this typed dialog in the host.
#[allow(dead_code)] // P3(dialogs-w17): dl.A10
pub(crate) fn open(
    app: &mut crate::SlideApp,
    ctx: &egui::Context,
    host: &mut craft::ui::dialog::DialogHost,
    params: &serde_json::Value,
) -> Result<Option<craft::ui::dialog::DialogId>, String> {
    let _ = (app, ctx, host, params);
    todo!("dl.A10")
}

/// Advances this typed dialog in the host.
#[allow(dead_code)] // P3(dialogs-w17): dl.A10
pub(crate) fn pump(app: &mut crate::SlideApp, ctx: &egui::Context, host: &mut craft::ui::dialog::DialogHost) {
    let _ = (app, ctx, host);
    todo!("dl.A10")
}

/// The preferences draft with the app and engine setting types.
#[allow(dead_code)] // P3(dialogs-w17): dl.A14
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PrefDraft {
    dark: bool,
    ui_scale: f64,
    units: deckcraft_geom::Unit,
    smart_guides: bool,
    snap_to_grid: bool,
    smart_quotes: bool,
    autocorrect: bool,
    author: String,
    ac_two_initials: bool,
    ac_sentence_caps: bool,
    ac_days: bool,
    ac_caps_lock: bool,
    ac_fractions: bool,
    ac_ordinals: bool,
    ac_lists: bool,
}

/// Copies current preferences into a draft.
#[allow(dead_code)] // P3(dialogs-w17): dl.A14
pub(crate) fn of(app: &crate::SlideApp) -> PrefDraft {
    let _ = app;
    todo!("dl.A14")
}

/// Applies a preferences draft.
#[allow(dead_code)] // P3(dialogs-w17): dl.A14
pub(crate) fn write(app: &mut crate::SlideApp, draft: &PrefDraft) {
    let _ = (app, draft);
    todo!("dl.A14")
}

/// Opens nested AutoCorrect while retaining its Preferences parent.
#[allow(dead_code)] // P3(dialogs-w17): dl.A10
pub(crate) fn open_autocorrect(
    app: &mut crate::SlideApp,
    ctx: &egui::Context,
    host: &mut craft::ui::dialog::DialogHost,
    params: &serde_json::Value,
) -> Result<Option<craft::ui::dialog::DialogId>, String> {
    let _ = (app, ctx, host, params);
    todo!("dl.A10")
}
