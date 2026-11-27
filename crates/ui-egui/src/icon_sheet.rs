use crate::icons::Icon;
use craft::behavior::ColumnWidth;
use craft::theme::{ControlSize, TypeRole};
use craft::ui::contract::{Bind, Props as _, Scroll, Show as _, ShowContainer as _};
use craft::ui::dialog::Dialog;
use craft::ui::display::{Icon as DisplayIcon, Shade, Text};
use craft::ui::layout::GridFit;
use craft::ui::layout_components::{Grid, Row, Stack};
use egui::Ui;

const COLUMNS: &[ColumnWidth] = &[ColumnWidth::Content; 12];

/// Lists matching icons in their declaration order.
pub(crate) fn matching(filter: &str) -> impl Iterator<Item = Icon> {
    Icon::ALL.iter().copied().filter(move |icon| icon.name().contains(filter))
}

/// Shows token-sized icon samples and reports whether the sheet remains open.
pub(crate) fn window(ui: &mut Ui, filter: &str) -> bool {
    let mut open = true;
    let shown = Dialog::new("Icon sheet")
        .modeless()
        .resizable(true)
        .opened(Bind::bound(&mut open))
        // The grid scrolls both ways, so the dialog body does not scroll.
        .overlay(|overlay| overlay.body_scroll(false))
        .show(ui, |ui, _| {
            Grid::new(COLUMNS).fit(GridFit::Fixed).scroll(Scroll::both()).fill().show(ui, |ui, _| {
                for icon in matching(filter) {
                    Stack::new().id_salt(icon.name()).show(ui, |ui, _| {
                        Row::new().show(ui, |ui, _| {
                            DisplayIcon::new(icon.id().into()).size(ControlSize::Md).show(ui);
                            DisplayIcon::new(icon.id().into()).size(ControlSize::Sm).show(ui);
                            DisplayIcon::new(icon.id().into())
                                .size(ControlSize::Sm)
                                .enabled(false)
                                .show(ui);
                        });
                        Text::new(icon.name()).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
                    });
                }
            });
        });
    open && shown.output.closed.is_none()
}
