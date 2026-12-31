//! Camera Format ▸ Camera Styles: the nine preset frames (shape, outline, effects), Camera Shape,
//! Camera Border, Camera Effects and Format Object. A style is plain DrawingML on the picture, so
//! every other picture command keeps working on a styled cameo.

use super::super::Icon;
use super::super::SlideApp;
use super::super::galleries::{apply_line_answer_for, effects_menu_for, outline_menu_for, shapes_gallery_presets};
use craft::menu::ribbon::{Gallery, GalleryFace, GalleryItem, RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, SplitButton, SplitMenu};
use craft::ui::contract::{PopupKind, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::display::Divider;
use craft::ui::list::ThumbAspect;
use craft::ui::menu::Menu;
use craft::ui::primitives::{ContentPainterCx, DataWidth, PaintShape, StrokePlace};
use craft::ui::runtime::commands::CommandRef;
use craft::ui::style::DataColor;
use deckcraft_engine::cmd::camera::{STYLES, style_of_in};
use egui::{Color32, CornerRadius, Rect, pos2, vec2};
use serde_json::json;

pub(super) fn styles_section(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    // Camera Border and Camera Effects act on the Cameos of the selection: a rectangle selected
    // beside a Cameo must not be restyled with it.
    let cameo_ids = super::cameo_ids(app);
    let targets = (!cameo_ids.is_empty()).then_some(cameo_ids.as_slice());
    // Consume the Camera Border eyedropper's answer outside the menu body, as Picture Border does.
    apply_line_answer_for(app, "ribbon.cameraFormat.cameraBorder", targets);
    // `style_of` is `None` when Camera Border or Camera Effects made the Cameo match no preset:
    // leave the gallery unselected then, instead of lighting up the "No Style" tile.
    let current: Option<String> = app
        .session
        .active()
        .and_then(|d| d.selected_shapes().into_iter().find(|sh| sh.is_cameo()))
        .and_then(|sh| app.session.active().and_then(|d| style_of_in(&d.doc, d.selection.slide, sh)))
        .map(str::to_owned);
    row.group(RibbonGroup::new("camera.styles", "Camera Styles", Icon::QuickStyles.id().into()), |ui| {
        let paints: Vec<_> = (0..STYLES.len()).map(|i| move |cx: &ContentPainterCx<'_>, r: Rect| paint_style(cx, r, i)).collect();
        let items: Vec<_> = STYLES
            .iter()
            .zip(&paints)
            .map(|(style, paint)| GalleryItem { key: style.id.to_owned(), label: style.label.into(), face: GalleryFace::Paint(paint) })
            .collect();
        let out = Gallery::<String>::new("Camera Styles", &items, current.as_ref()).tiles(9, 3).aspect(ThumbAspect::new(40, 34)).show(ui);
        if let Some(id) = out.picked {
            let _ = app.run("camera.style", json!({"style": id}));
        }
        Button::command(CommandRef::with_params("camera.applyToAll", json!({})))
            .icon(Icon::ApplyToAll.id())
            .label("Apply to All Slides")
            .tooltip("Copy this Cameo's shape, frame and effects to every Cameo in the deck")
            .show(ui);
        let opener = Button::new("Camera\nShape").icon(Icon::Shapes.id()).arrangement(Arrangement::Stacked).popup(PopupKind::Menu).show(ui);
        Menu::new("Camera Shape").opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            if let Some(preset) = shapes_gallery_presets(ui, cx) {
                let ids: Vec<u32> = app
                    .session
                    .active()
                    .map(|st| st.selected_shapes().into_iter().filter(|s| s.is_cameo()).map(|s| s.id.0).collect())
                    .unwrap_or_default();
                if ids.is_empty() {
                    cx.request_close();
                } else {
                    let _ = app.run("shape.change", json!({"preset": preset, "ids": ids}));
                    cx.request_close();
                }
            }
        });
        let ids = cameo_ids.clone();
        SplitButton::<()>::command(
            // The border command resolves the selected Cameos when it runs, so a saved toolbar
            // button never restyles the Cameo that was selected when it was saved.
            CommandRef::with_params("camera.border", json!({"color": "#ffffff", "width": 2.0})),
            SplitMenu::Body(Box::new(|ui, cx| outline_menu_for(app, ui, cx, "ribbon.cameraFormat.cameraBorder", Some(&ids)))),
        )
        .label("Camera Border")
        .arrangement(Arrangement::Stacked)
        .icon(Icon::ShapeOutline.id())
        .show(ui);
        let opener = Button::new("Camera\nEffects").icon(Icon::ShapeEffects.id()).arrangement(Arrangement::Stacked).popup(PopupKind::Menu).show(ui);
        Menu::new("Camera Effects").opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| effects_menu_for(app, ui, cx, targets));
        Divider::vertical().show(ui);
        Button::command(CommandRef::with_params("view.pane", json!({"pane": "format"})))
            .icon(Icon::FormatBackground.id())
            .label("Format\nObject…")
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
}

/// A gallery tile: the style's shape, frame and shadow over a camera-blue body.
fn paint_style(cx: &ContentPainterCx<'_>, r: Rect, i: usize) {
    let Some(st) = STYLES.get(i) else { return };
    let r = r.shrink(5.0);
    let body = Color32::from_rgb(0x6F, 0xB8, 0xDD);
    let outline = st.frame.map_or(Color32::from_gray(130), |_| Color32::WHITE);
    let width = st.frame.map_or(0.8, |w| (w as f32 / 3.0).clamp(1.0, 3.0));
    let points = |n: usize| -> Vec<egui::Pos2> {
        let c = r.center();
        (0..n)
            .map(|k| {
                let a = std::f32::consts::TAU * k as f32 / n as f32;
                pos2(c.x + (r.width() / 2.0) * a.cos(), c.y + (r.height() / 2.0) * a.sin())
            })
            .collect()
    };
    let shape = match st.preset {
        "ellipse" => PaintShape::Polygon(points(48)),
        "diamond" => PaintShape::Polygon(vec![
            pos2(r.center().x, r.top()),
            pos2(r.right(), r.center().y),
            pos2(r.center().x, r.bottom()),
            pos2(r.left(), r.center().y),
        ]),
        "hexagon" => PaintShape::Polygon(points(6)),
        _ => PaintShape::Rect(r, CornerRadius::same(2)),
    };
    cx.with_draw(|d| {
        if st.shadow {
            d.data_fill(&PaintShape::Rect(r.translate(vec2(1.5, 1.5)), CornerRadius::same(2)), DataColor::from(Color32::from_black_alpha(55)));
        }
        if st.soft_edge.is_some() {
            d.data_fill(&PaintShape::Rect(r.expand(2.0), CornerRadius::same(6)), DataColor::from(body.gamma_multiply(0.25)));
        }
        d.data_fill(&shape, DataColor::from(body));
        d.stroke_placed(&shape, StrokePlace::Centre, DataWidth::points(width), DataColor::from(outline));
        // The lens, so the tile reads as a camera rather than a bare shape.
        let lens = r.center();
        let lr = (r.width().min(r.height()) * 0.18).max(1.5);
        let dot: Vec<_> = (0..24)
            .map(|k| {
                let a = std::f32::consts::TAU * k as f32 / 24.0;
                pos2(lens.x + lr * a.cos(), lens.y + lr * a.sin())
            })
            .collect();
        d.data_fill(&PaintShape::Polygon(dot), DataColor::from(Color32::from_rgb(0x1B, 0x2A, 0x36)));
    });
}
