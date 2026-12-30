//! Camera Format ▸ Camera: the live Cameo preview.
//!
//! The Preview toggle is the only thing that enumerates devices, so it is what asks the OS for
//! permission. It stays enabled whenever the host injected a capture backend; the tooltip says
//! what the session is doing (off, opening, live, or why it failed).

use super::super::Icon;
use super::super::SlideApp;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, ToggleButton};
use craft::ui::contract::{Bind, Props as _, Show as _, TooltipSpec};

pub(super) fn camera_section(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    let available = app.camera_available();
    let on = app.camera_preview_on();
    let status = app.camera_status_text();
    let mut state = on;
    row.group(RibbonGroup::new("camera.preview", tl!("Camera"), Icon::Cameo.id().into()), |ui| {
        ToggleButton::new(tl!("Enable\nCamera\nPreview").to_owned(), Bind::bound(&mut state))
            .icon(Icon::Cameo.id())
            .arrangement(Arrangement::Stacked)
            .enabled(available)
            .tooltip(TooltipSpec::new(status.clone()))
            .show(ui);
        Button::new(tl!("More\nOptions"))
            .icon(Icon::Preview.id())
            .arrangement(Arrangement::Stacked)
            .enabled(false)
            .tooltip(TooltipSpec::new(tl!("More Options")).disabled_text(tl!("Camera preview options are not available yet")))
            .show(ui);
    });
    if state != on {
        app.set_camera_preview(state);
    }
}
