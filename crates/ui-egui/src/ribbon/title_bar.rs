//! The window title, Quick Access Toolbar and presentation actions.

use craft::behavior::IconId;
use craft::keymap::CommandRef;
use craft::theme::Variant;
use craft::ui::buttons::{Button, IconButton, ToggleButton};
use craft::ui::contract::{BodyCx, Props as _, Show as _, TooltipSpec};
use craft::ui::shell::{Title, TitleBar, UnsavedMark};
use serde_json::json;

use crate::SlideApp;
use crate::icons::Icon;

/// Shows the document title and command bars using the host's window frame.
pub fn title_bar(app: &mut SlideApp, ui: &mut egui::Ui, _cx: &mut BodyCx<'_>) {
    let text = app.session.active().map(|doc| doc.title().to_string()).unwrap_or_else(|| "DeckCraft".into());
    let dirty = app.session.active().is_some_and(|doc| doc.is_dirty());
    let title = if dirty { Title::unsaved(text).mark(UnsavedMark::Edited) } else { Title::new(text) };
    let dark = app.ui.brightness == crate::state::Brightness::Dark;
    let mut switch_appearance = false;
    // The bar under the OS frame still carries the document's title, centred.
    TitleBar::new().title_when_native().show_titled(
        ui,
        title,
        |ui, _| super::qat::bar(app, ui),
        |ui, _| {
            // Keep the appearance control visually quiet while exposing its current state and action to assistive technology.
            let appearance_label = if dark { tl!("Dark appearance, switch to light") } else { tl!("Light appearance, switch to dark") };
            switch_appearance = IconButton::new(IconId::new("contrast")).label(appearance_label).show(ui).clicked();
            ToggleButton::command(CommandRef::with_params("view.pane", json!({"pane": "comments", "toggle": true})))
                .label(tl!("Comments"))
                .icon(Icon::CommentsBubble.id())
                .icon_only()
                .show(ui);
            // The AI Assistant pane, always in reach whatever the ribbon shows (`assistant`).
            let assistant = ToggleButton::command(CommandRef::with_params("view.pane", json!({"pane": crate::assistant::PANE, "toggle": true})))
                .label(tl!("AI Assistant"))
                .icon(Icon::Assistant.id())
                .tooltip(TooltipSpec::new(tl!("AI Assistant: ask for changes to this presentation in a chat")));
            // A narrow window keeps only the mark, so the title bar's buttons never overlap.
            let assistant = if ui.ctx().content_rect().width() < 1000.0 { assistant.icon_only() } else { assistant };
            assistant.show(ui);
            Button::command(CommandRef::new("show.fromCurrent")).label(tl!("  Present  ").trim()).variant(Variant::PRIMARY).show(ui);
            IconButton::command(Icon::Search.id(), "app.palette").label(tl!("Search commands")).show(ui);
        },
    );
    if switch_appearance {
        let _ = app.run("view.dark", json!({}));
    }
}
