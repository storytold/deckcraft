use super::{Icon, SlideApp, json};
use craft::keymap::CommandRef;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, ToggleButton};
use craft::ui::contract::{Props as _, Show as _, ShowContainer as _, TooltipSpec};
use craft::ui::layout_components::Stack;
use craft::ui::runtime::commands;
use craft::ui::runtime::env::Word;

/// Opens proofing, comparison and comment commands.
pub(crate) fn review(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("review.proofing", Word::plain("Proofing"), Icon::Spelling.id().into()), |ui| {
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "spelling"})))
            .icon(Icon::Spelling.id())
            .label(Word::plain("Spelling"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        Button::command("review.thesaurusPane").icon(Icon::Thesaurus.id()).label(Word::plain("Thesaurus")).arrangement(Arrangement::Stacked).show(ui);
    });
    row.group(RibbonGroup::new("review.accessibility", Word::plain("Accessibility"), Icon::Accessibility.id().into()), |ui| {
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "accessibility"})))
            .icon(Icon::Accessibility.id())
            .label(Word::plain("Check Accessibility"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("review.language", Word::plain("Language"), Icon::Language.id().into()), |ui| {
        Button::new(Word::plain("Translate"))
            .icon(Icon::Translate.id())
            .arrangement(Arrangement::Stacked)
            .enabled(false)
            .tooltip(TooltipSpec::new("Translate").disabled_text("Translation needs a language model (not bundled)"))
            .show(ui);
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "language"})))
            .icon(Icon::Language.id())
            .label(Word::plain("Language"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    row.group(RibbonGroup::new("review.compare", Word::plain("Compare"), Icon::Compare.id().into()), |ui| {
        Button::command("app.compareDialog").icon(Icon::Compare.id()).label(Word::plain("Compare")).arrangement(Arrangement::Stacked).show(ui);
        let comparing = commands::resolve(ui.ctx(), "review.endCompare").enabled;
        Button::command(CommandRef::with_params("review.accept", json!({"all": true})))
            .icon(Icon::Check.id())
            .label(Word::plain("Accept All"))
            .enabled(comparing)
            .arrangement(Arrangement::Stacked)
            .show(ui);
        if Button::command("review.endCompare")
            .icon(Icon::Close.id())
            .label(Word::plain("End Review"))
            .arrangement(Arrangement::Stacked)
            .show(ui)
            .clicked()
            && app.ui.pane.as_deref() == Some("revisions")
        {
            // The pane close follows End Review in the bound command's dispatch queue.
            let _ = commands::fire(ui.ctx(), CommandRef::with_params("view.pane", json!({"pane": null})), commands::FireSource::Pointer);
        }
    });
    row.group(RibbonGroup::new("review.comments", Word::plain("Comments"), Icon::ShowComments.id().into()), |ui| {
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "comment"})))
            .icon(Icon::NewComment.id())
            .label(Word::plain("New Comment"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
        Stack::new().show(ui, |ui, _| {
            let params = match app.ui.comment_focus {
                Some((slide, index)) if app.session.active().is_some_and(|d| d.selection.slide == slide) => json!({"slide": slide, "index": index}),
                _ => json!({}),
            };
            Button::command(CommandRef::with_params("comment.prev", params.clone()))
                .icon(Icon::PrevComment.id())
                .label(Word::plain("Previous"))
                .show(ui);
            Button::command(CommandRef::with_params("comment.next", params)).icon(Icon::NextComment.id()).label(Word::plain("Next")).show(ui);
        });
        Button::command("comment.delete").icon(Icon::DeleteComment.id()).label(Word::plain("Delete")).arrangement(Arrangement::Stacked).show(ui);
        ToggleButton::command(CommandRef::with_params("view.pane", json!({"pane": "comments", "toggle": true})))
            .icon(Icon::ShowComments.id())
            .label(Word::plain("Show Comments"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
}
