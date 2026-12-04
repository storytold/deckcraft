//! Camera Format ▸ Camera: the preview controls. Live capture lands with the capture section, so
//! both buttons stay disabled here and the reason is visible, not only on a mouse hover.

use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button};
use craft::ui::contract::{Props as _, Show as _, ShowContainer as _};
use craft::ui::display::Text;
use craft::ui::layout_components::Stack;
use craft::ui::runtime::env::Word;

use super::super::{Icon, SlideApp};

pub(super) fn camera_section(_app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("cameraFormat.camera", "Camera", Icon::Cameo.id().into()), |ui| {
        Stack::new().show(ui, |ui, _| {
            Button::new("Enable Camera Preview").icon(Icon::Cameo.id()).arrangement(Arrangement::Stacked).enabled(false).show(ui);
            Button::new("More Options").icon(Icon::Preview.id()).arrangement(Arrangement::Stacked).enabled(false).show(ui);
        });
        // A disabled button cannot take keyboard focus, so the reason is spelled out on the tab as
        // well as on the (mouse-only) disabled hover.
        Text::new(Word::plain("Live camera preview arrives with camera capture")).show(ui);
    });
}
