use super::{Icon, SlideApp, states};
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, ToggleButton};
use craft::ui::contract::{Props as _, Show as _, TooltipSpec};
use deckcraft_engine::ToolKind;
use serde_json::json;

/// The Tools group's toggles.
pub(super) fn tools() -> [(Icon, &'static str, ToolKind); 2] {
    [
        (Icon::LassoSelect, "Select", ToolKind::Select),
        (Icon::Eraser, "Eraser", ToolKind::Ink { mode: "eraser".into(), color: deckcraft_color::Rgba::BLACK, width: 2.0 }),
    ]
}

/// The Pens group's toggles.
pub(super) fn pens() -> [(Icon, &'static str, ToolKind); 5] {
    [
        (Icon::Pen, "Black Pen", "pen", deckcraft_color::Rgba::rgb(20, 20, 20), 1.5),
        (Icon::Pen, "Red Pen", "pen", deckcraft_color::Rgba::rgb(0xD8, 0x3F, 0x3F), 1.5),
        (Icon::Pen, "Blue Pen", "pen", deckcraft_color::Rgba::rgb(0x2E, 0x6F, 0xD8), 1.5),
        (Icon::Pencil, "Pencil", "pen", deckcraft_color::Rgba::rgb(90, 90, 90), 1.0),
        (Icon::HighlighterPen, "Highlighter", "highlighter", deckcraft_color::Rgba::rgb(255, 230, 0), 10.0),
    ]
    .map(|(icon, label, mode, color, width)| (icon, label, ToolKind::Ink { mode: mode.into(), color, width }))
}

/// Opens the drawing tools and ink conversion groups.
pub(crate) fn draw(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("tools", tl!("Tools"), Icon::LassoSelect.id().into()), |ui| {
        for (icon, label, kind) in tools() {
            ToggleButton::command(states::tool_ref(&kind, false)).label(tl!(label)).icon(icon.id()).arrangement(Arrangement::Stacked).show(ui);
        }
    });
    row.group(RibbonGroup::new("pens", tl!("Pens"), Icon::Pen.id().into()), |ui| {
        for (icon, label, kind) in pens() {
            ToggleButton::command(states::tool_ref(&kind, false)).label(tl!(label)).icon(icon.id()).arrangement(Arrangement::Stacked).show(ui);
        }
    });
    row.group(RibbonGroup::new("stencils", tl!("Stencils"), Icon::Ruler.id().into()), |ui| {
        ToggleButton::command("draw.ruler")
            .label(tl!("Ruler"))
            .icon(Icon::Ruler.id())
            .arrangement(Arrangement::Stacked)
            .tooltip(TooltipSpec::new(tl!("Ruler: drag to move it, turn it with the wheel, and align ink and shapes to its edge")))
            .show(ui);
    });
    row.group(RibbonGroup::new("convert", tl!("Convert"), Icon::InkToShape.id().into()), |ui| {
        let has_ink = app.session.doc().is_ok_and(|d| d.shapes().iter().any(|s| matches!(s.kind, deckcraft_model::ShapeKind::Ink { .. })));
        if Button::new(tl!("Ink to Shape"))
            .icon(Icon::InkToShape.id())
            .arrangement(Arrangement::Stacked)
            .enabled(has_ink)
            .tooltip(TooltipSpec::new(tl!("Ink to Shape: turn drawn lines, rectangles, ovals and triangles into shapes")))
            .show(ui)
            .clicked()
        {
            let select = states::tool_ref(&ToolKind::Select, false);
            let _ = app.run(&select.id, select.params);
            let _ = app.run("draw.inkToShape", json!({}));
        }
        for (icon, label, reason) in
            [(Icon::InkToText, "Ink to Text", "Ink to Text (coming soon)"), (Icon::InkToMath, "Ink to Math", "Ink to Math (coming soon)")]
        {
            Button::new(crate::i18n::t_flat(label))
                .icon(icon.id())
                .arrangement(Arrangement::Stacked)
                .enabled(false)
                .tooltip(TooltipSpec::new(crate::i18n::t_flat(label)).disabled_text(tl!(reason)))
                .show(ui);
        }
    });
}
