use super::{Icon, SlideApp, json};
use craft::keymap::CommandRef;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, ToggleButton};
use craft::ui::contract::{Props as _, Show as _, ShowContainer as _, TooltipSpec};
use craft::ui::layout_components::Stack;
use craft::ui::runtime::commands;

/// Opens proofing, comparison and comment commands.
pub(crate) fn review(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("review.proofing", craft::i18n::Word::plain("Proofing"), Icon::Spelling.id().into()), |ui| {
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "spelling"})))
            .icon(Icon::Spelling.id())
            .label("Spelling")
            .arrangement(Arrangement::Stacked)
            .show(ui);
        Button::command("review.thesaurusPane").icon(Icon::Thesaurus.id()).label("Thesaurus").arrangement(Arrangement::Stacked).show(ui);
    });
    row.group(RibbonGroup::new("review.accessibility", craft::i18n::Word::plain("Accessibility"), Icon::Accessibility.id().into()), |ui| {
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "accessibility"})))
            .icon(Icon::Accessibility.id())
            .label("Check Accessibility")
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("review.language", craft::i18n::Word::plain("Language"), Icon::Language.id().into()), |ui| {
        Button::new(craft::i18n::Word::plain("Translate"))
            .icon(Icon::Translate.id())
            .arrangement(Arrangement::Stacked)
            .enabled(false)
            .tooltip(TooltipSpec::new("Translate").disabled_text("Translation needs a language model (not bundled)"))
            .show(ui);
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "language"})))
            .icon(Icon::Language.id())
            .label("Language")
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("review.compare", craft::i18n::Word::plain("Compare"), Icon::Compare.id().into()), |ui| {
        Button::command("app.compareDialog").icon(Icon::Compare.id()).label("Compare").arrangement(Arrangement::Stacked).show(ui);
        let comparing = commands::resolve(ui.ctx(), "review.endCompare").enabled;
        Button::command(CommandRef::with_params("review.accept", json!({"all": true})))
            .icon(Icon::Check.id())
            .label("Accept All")
            .enabled(comparing)
            .arrangement(Arrangement::Stacked)
            .show(ui);
        if Button::command("review.endCompare").icon(Icon::Close.id()).label("End Review").arrangement(Arrangement::Stacked).show(ui).clicked()
            && app.ui.pane.as_deref() == Some("revisions")
        {
            // The pane close follows End Review in the bound command's dispatch queue.
            let _ = commands::fire(ui.ctx(), CommandRef::with_params("view.pane", json!({"pane": null})), commands::FireSource::Pointer);
        }
    });
    row.group(RibbonGroup::new("review.comments", craft::i18n::Word::plain("Comments"), Icon::ShowComments.id().into()), |ui| {
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "comment"})))
            .icon(Icon::NewComment.id())
            .label("New Comment")
            .arrangement(Arrangement::Stacked)
            .show(ui);
        Stack::new().show(ui, |ui, _| {
            let params = match app.ui.comment_focus {
                Some((slide, index)) if app.session.active().is_some_and(|d| d.selection.slide == slide) => json!({"slide": slide, "index": index}),
                _ => json!({}),
            };
            Button::command(CommandRef::with_params("comment.prev", params.clone())).icon(Icon::PrevComment.id()).label("Previous").show(ui);
            Button::command(CommandRef::with_params("comment.next", params)).icon(Icon::NextComment.id()).label("Next").show(ui);
        });
        Button::command("comment.delete").icon(Icon::DeleteComment.id()).label("Delete").arrangement(Arrangement::Stacked).show(ui);
        ToggleButton::command(CommandRef::with_params("view.pane", json!({"pane": "comments", "toggle": true})))
            .icon(Icon::ShowComments.id())
            .label("Show Comments")
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
}
