use craft::ui::contract::Bind;
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamLayout, ParamResult};
use craft::ui::pickers::{IconPicker, IconPickerGroup, IconPickerGroups, IconPickerItem, IconPickerSearch};
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;

/// Opens a modeless symbol palette that inserts at the text caret.
pub(crate) fn open(_app: &SlideApp, ctx: &Context, _params: &Value) -> HostedParamDialog {
    let groups: Vec<_> = [
        ("Punctuation", "–—‘’“”…•·§¶†‡‰′″‹›«»¡¿"),
        ("Currency", "$€£¥¢₹₩₽₺₿"),
        ("Math", "±×÷≠≈≤≥∞√∑∏∫∂∆∇∈∉∩∪⊂⊃∀∃¬∧∨⇒⇔°′"),
        ("Greek", "αβγδεζηθικλμνξοπρστυφχψωΓΔΘΛΞΠΣΦΨΩ"),
        ("Arrows", "←↑→↓↔↕⇐⇑⇒⇓↖↗↘↙⟵⟶"),
        ("Shapes", "■□▪▫▲△▶▷▼▽◀◁◆◇○●◎★☆✓✔✗✘♠♣♥♦"),
    ]
    .into_iter()
    .map(|(name, characters)| {
        IconPickerGroup::new(
            name,
            characters
                .chars()
                .map(|character| {
                    let glyph = character.to_string();
                    IconPickerItem::new(glyph.clone(), glyph.clone()).glyph(glyph)
                })
                .collect(),
        )
    })
    .collect();
    HostedParamDialog::new(ctx, "symbol", DialogFields::new(), move |fields| {
        let mut groups = groups.clone();
        for group in &mut groups {
            group.name = tl!(&group.name).to_owned();
        }
        let params = vec![
            Param::read_only_text("instructions", "", tl!("Click a symbol to insert it at the insertion point.")).full_width(),
            Param::custom("symbol", tl!("Symbols"), move |ui, _, cx| {
                let out = IconPicker::new(tl!("Symbols"), Bind::given(None::<String>), &groups)
                    .group_display(IconPickerGroups::Headings)
                    .natural_height(true)
                    .search(IconPickerSearch::None)
                    .columns(10)
                    .show(ui);
                if let Some(symbol) = out.picked {
                    cx.request_action(symbol);
                }
                out.response
            })
            .full_width(),
        ];
        ParamDialog::new("symbol", tl!("Symbol"), params)
            .layout(ParamLayout::Document)
            .caption_column(true)
            .close_unchanged(true)
            .values(Bind::bound(fields))
    })
    .modeless()
}

/// Completes the palette's Close action without editing text.
pub(crate) fn finish(_app: &mut SlideApp, _result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    Ok(())
}

/// Inserts a symbol requested by the palette at the text caret.
pub(crate) fn action(app: &mut SlideApp, id: &str) -> Result<(), String> {
    if app.session.active().is_some_and(|state| state.selection.text.is_none()) {
        app.run("text.edit", json!({}))?;
    }
    app.run("insert.symbol", json!({"text": id})).map(|_| ())
}
