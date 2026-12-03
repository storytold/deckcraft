use craft::ui::contract::Bind;
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{
    DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult, ParamTab, SharedRows,
};
use craft::ui::pickers::{IconPicker, IconPickerGroup, IconPickerItem, IconPickerSearch};
use craft::ui::runtime::env::UnitKind;
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::tile_grid::{GlyphLayout, PictureEdge};
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;

const BULLETED_TAB: usize = 0;
const NUMBERED_TAB: usize = 1;
const MIN_SIZE: f64 = 25.0;
const MAX_SIZE: f64 = 400.0;
const MIN_START: i64 = 1;
const MAX_START: i64 = 32767;

/// The styles as a grid `columns` cells across.
fn styles(
    key: &'static str,
    label: &'static str,
    cells: &'static [(&'static str, &'static str)],
    default: &'static str,
    wide: bool,
    columns: usize,
) -> Param {
    let groups = vec![IconPickerGroup::new(
        "",
        cells
            .iter()
            .map(|(key, glyph)| {
                let item = IconPickerItem::new((*key).to_owned(), *glyph).glyph((*glyph).to_owned());
                if wide { item.glyph_layout(GlyphLayout::Wide) } else { item }
            })
            .collect(),
    )];
    Param::custom(key, label, move |ui, fields, _| {
        let selected = fields.text(key).map(str::to_owned);
        let out = IconPicker::new(label, Bind::given(selected), &groups)
            .search(IconPickerSearch::None)
            .columns(columns)
            .picture_edge(PictureEdge::Fill)
            .show(ui);
        if let Some(picked) = out.picked {
            fields.set(key, picked);
        }
        out.response
    })
    .opens_with(default)
    .full_width()
}

/// Opens the paragraph list styles on the requested tab.
pub(crate) fn open(_app: &SlideApp, ctx: &Context, params: &Value) -> HostedParamDialog {
    let tab = match params.get("tab").and_then(Value::as_str) {
        Some("numbered") => NUMBERED_TAB,
        _ => BULLETED_TAB,
    };
    HostedParamDialog::new(ctx, "bullets", DialogFields::new(), |fields| {
        let shared = vec![
            Param::new("size", craft::i18n::Word::plain("Size (% of text)"), ParamKind::number(Some(MIN_SIZE), Some(MAX_SIZE), 100.0, 1.0, 0))
                .unit(UnitKind::Percent),
            Param::new(
                "color",
                craft::i18n::Word::plain("Color"),
                ParamKind::choice(
                    vec![
                        ("".into(), "Automatic".into()),
                        ("tx1".into(), "Text".into()),
                        ("accent1".into(), "Accent 1".into()),
                        ("accent2".into(), "Accent 2".into()),
                        ("accent3".into(), "Accent 3".into()),
                        ("accent4".into(), "Accent 4".into()),
                        ("accent5".into(), "Accent 5".into()),
                        ("accent6".into(), "Accent 6".into()),
                    ],
                    Some(String::new()),
                ),
            ),
        ];
        let tabs = vec![
            ParamTab::new(
                "Bulleted",
                vec![
                    styles(
                        "char",
                        "Bullets",
                        &[("•", "•"), ("○", "○"), ("■", "■"), ("□", "□"), ("◆", "◆"), ("➢", "➢"), ("✓", "✓"), ("–", "–"), ("★", "★")],
                        "•",
                        false,
                        5,
                    ),
                    Param::new("custom", craft::i18n::Word::plain("Custom character"), ParamKind::text("")),
                ],
            ),
            ParamTab::new(
                "Numbered",
                vec![
                    styles(
                        "scheme",
                        "Numbering",
                        &[
                            ("arabicPeriod", "1. 2. 3."),
                            ("arabicParenR", "1) 2) 3)"),
                            ("romanUcPeriod", "I. II. III."),
                            ("romanLcPeriod", "i. ii. iii."),
                            ("alphaUcPeriod", "A. B. C."),
                            ("alphaLcParenR", "a) b) c)"),
                            ("alphaLcPeriod", "a. b. c."),
                        ],
                        "arabicPeriod",
                        true,
                        4,
                    ),
                    Param::new("start", craft::i18n::Word::plain("Start at"), ParamKind::int(Some(MIN_START), Some(MAX_START), MIN_START)),
                ],
            ),
        ];
        ParamDialog::new("bullets", craft::i18n::Word::plain("Bullets and Numbering"), shared)
            .tabs(tabs)
            .shared_rows(SharedRows::Below)
            .layout(ParamLayout::Document)
            .caption_column(true)
            .extra_buttons(vec![("none".into(), FooterButton::new("None", DialogRole::Alternative))])
            .values(Bind::bound(fields))
    })
    .tab(tab)
}

/// Applies the accepted tab's list style or removes that kind of list.
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let numbered = result.tab == NUMBERED_TAB;
    let command = if numbered { "format.numbering" } else { "format.bullets" };
    if result.button.as_deref() == Some("none") {
        return app.run(command, json!({"on": false})).map(|_| ());
    }
    let fields = &result.fields;
    let size = fields.number("size").filter(|value| value.is_finite()).unwrap_or(100.0).clamp(MIN_SIZE, MAX_SIZE);
    let mut params = json!({"on": true, "size": size});
    if let Some(color) = fields.text("color").filter(|value| !value.is_empty()) {
        params["color"] = json!(color);
    }
    if numbered {
        params["scheme"] = json!(fields.text("scheme").unwrap_or("arabicPeriod"));
        params["start"] = json!(fields.int("start").unwrap_or(MIN_START).clamp(MIN_START, MAX_START));
    } else {
        let custom = fields.text("custom").unwrap_or("").chars().find(|character| !character.is_whitespace());
        params["char"] = json!(custom.map(String::from).unwrap_or_else(|| fields.text("char").unwrap_or("•").to_owned()));
    }
    app.run(command, params).map(|_| ())
}
