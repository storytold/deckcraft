/// "Mark as decorative" starts checked when every selected shape is already decorative.
pub(super) fn alt_text_starts_decorative(decorative: impl IntoIterator<Item = bool>) -> bool {
    let mut any = false;
    for on in decorative {
        if !on {
            return false;
        }
        any = true;
    }
    any
}

#[cfg(test)]
mod alt_text_tests {
    use super::alt_text_starts_decorative;

    #[test]
    fn decorative_starts_checked_only_when_every_shape_is() {
        assert!(!alt_text_starts_decorative([]));
        assert!(!alt_text_starts_decorative([false]));
        assert!(alt_text_starts_decorative([true]));
        assert!(alt_text_starts_decorative([true, true]));
        assert!(!alt_text_starts_decorative([true, false]));
    }
}

use craft::ui::patterns::form_dialogs::{HostedParamDialog, ParamResult};

/// Opens this hosted form with the supplied parameters.
#[allow(dead_code)] // P3(dialogs-w12): dl.A9
pub(crate) fn open(app: &crate::SlideApp, ctx: &egui::Context, params: &serde_json::Value) -> HostedParamDialog {
    let _ = (app, ctx, params);
    todo!("dl.A9")
}

/// Applies an accepted form result.
#[allow(dead_code)] // P3(dialogs-w12): dl.A9
pub(crate) fn finish(app: &mut crate::SlideApp, result: &ParamResult, host: &mut craft::ui::dialog::DialogHost) -> Result<(), String> {
    // P3(dialogs-w12): dl.A9
    let _ = host;
    let _ = (app, result);
    todo!("dl.A9")
}
