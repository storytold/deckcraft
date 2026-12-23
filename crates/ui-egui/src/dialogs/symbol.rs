use craft::ui::contract::Bind;
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamLayout, ParamResult};
use craft::ui::pickers::{IconPicker, IconPickerGroup, IconPickerGroups, IconPickerItem, IconPickerSearch};
use craft::ui::tile_grid::GlyphLayout;
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;

/// The palette's groups: a heading and its characters.
const GROUPS: [(&str, &str); 7] = [
    ("Punctuation", "–—‘’“”…•·§¶†‡‰′″‹›«»¡¿@©®™℠"),
    ("Currency", "$€£¥¢₹₩₽₺₿"),
    ("Math", "±×÷≠≈≤≥∞√∑∏∫∂∆∇∈∉∩∪⊂⊃∀∃¬∧∨⇒⇔°′∅µ"),
    ("Numbers", "¼½¾①②③④⑤⑥⑦⑧⑨⑩"),
    ("Greek", "αβγδεζηθικλμνξοπρστυφχψωΓΔΘΛΞΠΣΦΨΩ"),
    ("Arrows", "←↑→↓↔↕⇐⇑⇒⇓↖↗↘↙⟵⟶⇨"),
    ("Shapes", "■□▪▫▲△▶▷▼▽◀◁◆◇○●◎★☆✓✔✗✘♠♣♥♦"),
];

/// Opens a modeless symbol palette that inserts at the text caret.
pub(crate) fn open(_app: &SlideApp, ctx: &Context, _params: &Value) -> HostedParamDialog {
    let groups: Vec<_> = GROUPS
        .into_iter()
        .map(|(name, characters)| {
            IconPickerGroup::new(
                name,
                characters
                    .chars()
                    .map(|character| {
                        let glyph = character.to_string();
                        // A square tile cuts a wide sign such as ① to "…".
                        IconPickerItem::new(glyph.clone(), glyph.clone()).glyph(glyph).glyph_layout(GlyphLayout::Wide)
                    })
                    .collect(),
            )
        })
        .collect();
    HostedParamDialog::new(ctx, "symbol", DialogFields::new(), move |fields| {
        let groups = groups.clone();
        let params = vec![
            Param::read_only_text("instructions", "", tl!("Click a symbol to insert it at the insertion point.")).full_width(),
            Param::custom("symbol", "Symbols", move |ui, _, cx| {
                let out = IconPicker::new("Symbols", Bind::given(None::<String>), &groups)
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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use deckcraft_engine::Session;
    use egui_kittest::kittest::Queryable;
    use serde_json::json;

    use super::GROUPS;
    use crate::Services;

    /// #1131: the signs people look for are in the palette, and a click puts one at the caret.
    #[test]
    fn a_click_inserts_the_common_signs() {
        let mut session = Session::with_new();
        session.execute("text.edit", &json!({"id": session.active().unwrap().shapes()[0].id.0})).unwrap();
        let mut h = crate::test_harness::harness(session, Services::default());
        h.state_mut().open_dialog("symbol", json!({}));
        h.run_steps(4);
        for sign in ["©", "™", "½", "①"] {
            h.get_by_label(sign).click();
            h.run_steps(3);
        }
        assert_eq!(h.state().session.active().unwrap().shapes()[0].text.as_ref().unwrap().text(), "©™½①");
    }

    /// A group picks by character, so a repeated one would be two tiles with one identity.
    #[test]
    fn no_group_repeats_a_character() {
        for (name, characters) in GROUPS {
            let mut seen = HashSet::new();
            assert!(characters.chars().all(|c| seen.insert(c)), "{name} repeats a character");
        }
    }

    /// Every tile shows its sign: the interface fonts, with the faces they borrow, draw all of them.
    #[test]
    fn the_interface_draws_every_symbol() {
        let mut h = crate::test_harness::harness(Session::with_new(), Services::default());
        h.state_mut().open_dialog("symbol", json!({}));
        h.run_steps(4);
        let font = egui::FontId::proportional(13.0);
        for c in GROUPS.iter().flat_map(|(_, characters)| characters.chars()) {
            // A build without the optional font input may have no face for a sign.
            let available = deckcraft_fonts::FontDb::global().fallback_for_filtered(c, u32::MAX, |face| !face.is_color()).is_some();
            assert!(available || option_env!("CRAFT_FONTS_REQUIRED").is_none(), "the required font input lacks {c}");
            assert!(!available || h.ctx.fonts_mut(|fonts| fonts.has_glyph(&font, c)), "the palette cannot draw {c}");
        }
    }

    /// Every tile has room for its sign: a square tile cut the wide ones, such as ‰ and ①, to "…".
    #[test]
    fn the_palette_paints_every_symbol_whole() {
        fn texts(shape: &egui::Shape, out: &mut HashSet<String>) {
            match shape {
                egui::Shape::Text(text) => {
                    out.insert(text.galley.job.text.clone());
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
                _ => {}
            }
        }
        let mut h = crate::test_harness::harness(Session::with_new(), Services::default());
        // Tall enough to show every group without scrolling.
        h.set_size(egui::vec2(1440.0, 1600.0));
        h.state_mut().open_dialog("symbol", json!({}));
        h.run_steps(4);
        let mut painted = HashSet::new();
        h.output().shapes.iter().for_each(|clipped| texts(&clipped.shape, &mut painted));
        let missing: String = GROUPS.iter().flat_map(|(_, characters)| characters.chars()).filter(|c| !painted.contains(&c.to_string())).collect();
        assert!(missing.is_empty(), "the palette does not paint {missing}");
    }
}
