//! Camera Format ▸ Camera Styles: the nine preset frames (shape, outline, effects), Camera Shape,
//! Camera Border, Camera Effects and Format Object. A style is plain DrawingML on the picture, so
//! every other picture command keeps working on a styled cameo.

use std::sync::LazyLock;

use craft::keymap::CommandRef;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Button, SplitButton, SplitMenu};
use craft::ui::contract::{ActivateOn, Bind, CollectionEvent, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Trigger};
use craft::ui::controls::disclosure::DisclosureGlyph;
use craft::ui::layout_components::Stack;
use craft::ui::menu::Menu;
use craft::ui::primitives::{Glyph, IconSpec};
use craft::ui::runtime::access::PopupKind;
use craft::ui::runtime::commands;
use craft::ui::style::UiTokens;
use craft::ui::tile_grid::{CaptionPlace, Tile, TileGrid};
use deckcraft_engine::cmd::camera::{STYLES, style_of};
use egui::{Color32, Rect, vec2};
use serde_json::json;

use super::super::galleries::{apply_line_answer, effects_menu, mask_gallery, outline_menu, paint_preset};
use super::super::{Icon, SlideApp};

/// A style tile's glyph: the style's shape, frame and shadow over a camera-blue body. The shadow
/// and soft edge follow the same preset as the body, so an ellipse looks like an ellipse.
#[derive(craft::ui::contract::MemoProps)]
struct StyleGlyph {
    index: usize,
}

impl Glyph for StyleGlyph {
    fn paint(&self, p: &egui::Painter, _: &UiTokens, rect: Rect, _color: Color32, _dark: bool) {
        let Some(st) = STYLES.get(self.index) else { return };
        let r = rect.shrink(5.0);
        let body = Color32::from_rgb(0x6F, 0xB8, 0xDD);
        let stroke = if st.frame.is_some() { Color32::WHITE } else { Color32::from_gray(130) };
        // "No Style" keeps whatever Camera Shape the user chose; the tile shows the default round
        // Cameo rather than imposing a rectangle.
        let preset = if st.preset.is_empty() { "ellipse" } else { st.preset };
        if st.shadow {
            paint_preset(p, r.translate(vec2(1.5, 1.5)), preset, Color32::from_black_alpha(55), Color32::TRANSPARENT);
        }
        if st.soft_edge.is_some() {
            paint_preset(p, r.expand(2.0), preset, body.gamma_multiply(0.25), Color32::TRANSPARENT);
        }
        paint_preset(p, r, preset, body, stroke);
        // The lens, so the tile reads as a camera rather than a bare shape.
        let lens = r.center();
        let lr = (r.width().min(r.height()) * 0.18).max(1.5);
        p.add(egui::Shape::circle_filled(lens, lr, Color32::from_rgb(0x1B, 0x2A, 0x36)));
    }
}

static STYLE_GLYPHS: LazyLock<Vec<StyleGlyph>> = LazyLock::new(|| (0..STYLES.len()).map(|index| StyleGlyph { index }).collect());

fn activated<K: Clone, E>(events: &[CollectionEvent<K, E>]) -> Option<K> {
    events.iter().find_map(|event| match event {
        CollectionEvent::Activate(key) => Some(key.clone()),
        _ => None,
    })
}

pub(super) fn styles_section(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    // The border menu's answers outlive their popup body.
    apply_line_answer(app, "ribbon.cameraFormat.cameraOutline");
    row.group(RibbonGroup::new("cameraFormat.styles", "Camera Styles", Icon::QuickStyles.id().into()), |ui| {
        // A tile is selected only when every selected Cameo has the same gallery style. A custom
        // frame (`style_of` is `None`) or a plain shape means no tile is selected, instead of the
        // first shape's style standing for all of them.
        let current = app.session.active().and_then(|d| {
            let selected = d.selected_shapes();
            if selected.is_empty() || !selected.iter().all(|sh| sh.is_cameo()) {
                return None;
            }
            let first = style_of(selected.first()?)?;
            selected.iter().all(|sh| style_of(sh) == Some(first)).then_some(first)
        });
        let selected: Vec<usize> = current.iter().filter_map(|id| STYLES.iter().position(|s| s.id == *id)).collect();
        // The gallery follows the command: a mixed selection or no Cameo greys it out instead of
        // letting a tile report an error.
        let cameo = commands::resolve(ui.ctx(), "camera.style").enabled;
        let indices: Vec<usize> = (0..STYLES.len()).collect();
        let source = craft::behavior::keyed(&indices, |index| *index).with_text(|index| STYLES[*index].label.into());
        let sel = craft::behavior::Selection::new(selected, None, None);
        let out = TileGrid::new("Camera styles")
            .natural_height(true)
            .card_columns(3)
            .caption(CaptionPlace::None)
            .selection(Bind::given(sel))
            .select(SelectMode::Single)
            .activate(ActivateOn::Click)
            .slow_click_rename(false)
            .show_items(ui, &source, &mut |index, _| Tile::new(STYLES[*index].label).icon(IconSpec::glyph(&STYLE_GLYPHS[*index]).clone()));
        if let Some(index) = activated(&out.response.events)
            && let Some(st) = STYLES.get(index)
        {
            let _ = app.run("camera.style", json!({"style": st.id}));
        }
        Stack::new().show(ui, |ui, _| {
            Button::command("camera.applyToAll").icon(Icon::ApplyToAll.id()).label("Apply to All Slides").enabled(cameo).show(ui);
            let shape = Button::new("Camera Shape")
                .icon(Icon::Shapes.id())
                .enabled(cameo)
                .trailing_icon(DisclosureGlyph::menu_button())
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new("Camera Shape").opened_by(&shape.response, Trigger::Click).show(ui, |ui, cx| {
                if let Some(preset) = mask_gallery(ui, cx) {
                    let _ = app.run("shape.change", json!({"preset": preset}));
                    cx.request_close();
                }
            });
            let command = CommandRef::with_params("shape.line", json!({"color": app.last_outline.clone()}));
            SplitButton::<String>::command(
                command,
                SplitMenu::Body(Box::new(|ui, cx| {
                    outline_menu(app, ui, cx, "ribbon.cameraFormat.cameraOutline");
                })),
            )
            .icon(Icon::ShapeOutline.id())
            .label("Camera Border")
            .arrow_label("Camera Border options")
            .enabled(cameo)
            .show(ui);
            let response = Button::new("Camera Effects")
                .icon(Icon::ShapeEffects.id())
                .enabled(cameo)
                .trailing_icon(DisclosureGlyph::menu_button())
                .popup(PopupKind::Menu)
                .show(ui);
            Menu::new("Camera Effects").opened_by(&response.response, Trigger::Click).show(ui, |ui, cx| effects_menu(app, ui, cx));
            Button::command(CommandRef::with_params("view.pane", json!({"pane": "format"})))
                .icon(Icon::FormatBackground.id())
                .label("Format Object…")
                .show(ui);
        });
    });
}
