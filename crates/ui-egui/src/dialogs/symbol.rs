use craft::behavior::keyed;
use craft::ui::contract::{ActivateOn, Bind, CollectionEvent, SelectMode, ShowCollection as _};
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamLayout, ParamResult};
use craft::ui::tile_grid::{CaptionPlace, Tile, TileGrid, TileGroup};
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;

const GROUPS: [(&str, &str); 6] = [
    ("Punctuation", "–—‘’“”…•·§¶†‡‰′″‹›«»¡¿"),
    ("Currency", "$€£¥¢₹₩₽₺₿"),
    ("Math", "±×÷≠≈≤≥∞√∑∏∫∂∆∇∈∉∩∪⊂⊃∀∃¬∧∨⇒⇔°′"),
    ("Greek", "αβγδεζηθικλμνξοπρστυφχψωΓΔΘΛΞΠΣΦΨΩ"),
    ("Arrows", "←↑→↓↔↕⇐⇑⇒⇓↖↗↘↙⟵⟶"),
    ("Shapes", "■□▪▫▲△▶▷▼▽◀◁◆◇○●◎★☆✓✔✗✘♠♣♥♦"),
];

/// Opens a modeless symbol palette that inserts at the text caret.
pub(crate) fn open(_app: &SlideApp, ctx: &Context, _params: &Value) -> HostedParamDialog {
    HostedParamDialog::new(ctx, "symbol", DialogFields::new(), move |fields| {
        let params = vec![
            Param::read_only_text("instructions", "", "Click a symbol to insert it at the insertion point.").full_width(),
            Param::custom("symbol", "Symbols", move |ui, _, cx| {
                let (response, picked) = palette(ui);
                if let Some(symbol) = picked {
                    cx.request_action(symbol);
                }
                response
            })
            .full_width(),
        ];
        ParamDialog::new("symbol", "Symbol", params)
            .layout(ParamLayout::Document)
            .caption_column(true)
            .close_unchanged(true)
            .values(Bind::bound(fields))
    })
    .modeless()
}

/// Shows every group's symbols under its heading, at the grid's full height: the dialog's body scrolls them, as the
/// palette is a document row of that body. Returns the grid's response and the symbol clicked this pass.
fn palette(ui: &mut egui::Ui) -> (egui::Response, Option<String>) {
    let mut symbols = Vec::new();
    let mut named = Vec::new();
    for (name, characters) in GROUPS {
        let start = symbols.len();
        symbols.extend(characters.chars().map(String::from));
        named.push((start, symbols.len() - start, name));
    }
    // The heading rows are keyed after the cells, whose keys are their positions.
    let groups: Vec<TileGroup<usize>> =
        named.iter().enumerate().map(|(at, (start, count, name))| TileGroup::new(symbols.len() + at, *start, *count, *name)).collect();
    let cells: Vec<usize> = (0..symbols.len()).collect();
    let source = keyed(&cells, |at| *at).with_text(|at| symbols[*at].clone().into());
    let out = TileGrid::<usize>::new("Symbols")
        .natural_height(true)
        .select(SelectMode::Single)
        .activate(ActivateOn::Click)
        .caption(CaptionPlace::None)
        .content_cells()
        .slow_click_rename(false)
        .groups(&groups)
        .show_items(ui, &source, &mut |at, _| Tile::new(symbols[*at].clone()).glyph(symbols[*at].clone()));
    let picked = out.response.events.iter().find_map(|event| match event {
        CollectionEvent::Activate(at) => symbols.get(*at).cloned(),
        _ => None,
    });
    (out.response.response, picked)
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
