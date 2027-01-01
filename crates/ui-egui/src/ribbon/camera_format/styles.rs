//! Camera Format ▸ Camera Styles: the nine preset frames (shape, outline, effects), Camera Shape,
//! Camera Border, Camera Effects and Format Object. A style is plain DrawingML on the picture, so
//! every other picture command keeps working on a styled cameo.

use super::super::Icon;
use super::super::SlideApp;
use super::super::galleries::{apply_line_pick_to, effects_menu, mask_gallery, outline_menu};
use super::{all_selected_cameos, selected_cameo_ids};
use craft::menu::ribbon::{Gallery, GalleryFace, GalleryItem, RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, SplitButton, SplitMenu};
use craft::ui::contract::{PopupKind, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::display::Divider;
use craft::ui::list::ThumbAspect;
use craft::ui::menu::Menu;
use craft::ui::primitives::{ContentPainterCx, DataWidth, PaintShape, StrokePlace};
use craft::ui::runtime::commands::CommandRef;
use craft::ui::style::DataColor;
use deckcraft_engine::cmd::camera::{STYLES, style_of};
use egui::{Color32, CornerRadius, Rect, pos2, vec2};
use serde_json::json;

pub(super) fn styles_section(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    // `style_of` is `None` when Camera Border or Camera Effects made the Cameo match no preset:
    // leave the gallery unselected then, instead of lighting up the "No Style" tile.
    let current = current_style(app);
    let ids = selected_cameo_ids(app);
    let all_cameos = all_selected_cameos(app);
    row.group(RibbonGroup::new("camera.styles", tl!("Camera Styles"), Icon::QuickStyles.id().into()), |ui| {
        let paints: Vec<_> = (0..STYLES.len()).map(|i| move |cx: &ContentPainterCx<'_>, r: Rect| paint_style(cx, r, i)).collect();
        let items: Vec<_> = STYLES
            .iter()
            .zip(&paints)
            .map(|(style, paint)| GalleryItem { key: style.id.to_owned(), label: tl!(style.label).into(), face: GalleryFace::Paint(paint) })
            .collect();
        let out = Gallery::<String>::new(tl!("Camera Styles"), &items, current.as_ref()).tiles(9, 3).aspect(ThumbAspect::new(40, 34)).show(ui);
        if let Some(id) = out.picked {
            let _ = app.run("camera.style", json!({"style": id}));
        }
        Button::command(CommandRef::with_params("camera.applyToAll", json!({})))
            .icon(Icon::ApplyToAll.id())
            .label(tl!("Apply to All Slides"))
            .tooltip(tl!("Copy this Cameo's shape, frame and effects to every Cameo in the deck"))
            .show(ui);
        let opener = Button::new(tl!("Camera\nShape")).icon(Icon::Shapes.id()).arrangement(Arrangement::Stacked).popup(PopupKind::Menu).show(ui);
        Menu::new(tl!("Camera Shape")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            if let Some(preset) = mask_gallery(ui, cx) {
                let _ = app.run("shape.change", json!({"preset": preset, "ids": ids.clone()}));
                cx.request_close();
            }
        });
        if all_cameos {
            SplitButton::<()>::command(
                CommandRef::with_params("shape.line", json!({"color": "#ffffff", "width": 2.0})),
                SplitMenu::Body(Box::new(|ui, cx| outline_menu(app, ui, cx, "ribbon.cameraFormat.cameraBorder"))),
            )
            .label(tl!("Camera Border"))
            .arrangement(Arrangement::Stacked)
            .icon(Icon::ShapeOutline.id())
            .show(ui);
            let opener =
                Button::new(tl!("Camera\nEffects")).icon(Icon::ShapeEffects.id()).arrangement(Arrangement::Stacked).popup(PopupKind::Menu).show(ui);
            Menu::new(tl!("Camera Effects")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| effects_menu(app, ui, cx));
        } else {
            Button::new(tl!("Camera\nBorder")).icon(Icon::ShapeOutline.id()).arrangement(Arrangement::Stacked).enabled(false).show(ui);
            Button::new(tl!("Camera\nEffects")).icon(Icon::ShapeEffects.id()).arrangement(Arrangement::Stacked).enabled(false).show(ui);
        }
        Divider::vertical().show(ui);
        Button::command(CommandRef::with_params("view.pane", json!({"pane": "format"})))
            .icon(Icon::FormatBackground.id())
            .label(tl!("Format\nObject…"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    if let Some(pick) = crate::panels::color_row::take_color_answer(app, "ribbon.cameraFormat.cameraBorder")
        && all_cameos
    {
        apply_line_pick_to(app, pick, &ids);
    }
}

/// The Camera Style the selection currently shows: the style every selected Cameo shares, or
/// `None` when the selection holds no Cameo, mixes styles, or holds a custom Cameo. Ordinary
/// selected shapes are ignored, so a rectangle beside a styled Cameo does not clear the highlight.
pub(super) fn current_style(app: &SlideApp) -> Option<String> {
    app.session.active().and_then(|d| {
        let selected: Vec<_> = d.selected_shapes().into_iter().filter(|sh| sh.is_cameo()).collect();
        let mut styles = selected.iter().map(|sh| style_of(sh));
        let first = styles.next().flatten();
        (first.is_some() && styles.all(|style| style == first)).then(|| first.unwrap_or_default().to_owned())
    })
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use serde_json::json;

    use crate::test_harness;

    /// The style comparison covers the selected Cameos only: an ordinary rectangle beside a
    /// styled Cameo must not clear the gallery highlight that a later re-application restores.
    #[test]
    fn a_selected_rectangle_does_not_clear_the_cameo_style_highlight() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        let cameo = session.execute("insert.cameo", &json!({"rect": [200, 100, 162, 162]})).unwrap()["id"].as_u64().unwrap();
        session.execute("camera.style", &json!({"style": "centerShadowCircle", "ids": [cameo]})).unwrap();
        let rect = session.execute("shape.insert", &json!({"preset": "rect", "rect": [500, 100, 120, 80]})).unwrap()["id"].as_u64().unwrap();
        session.execute("edit.select", &json!({"ids": [cameo, rect]})).unwrap();
        let mut app = test_harness::test_app(session, crate::Services::default());
        assert_eq!(super::current_style(&app), Some("centerShadowCircle".to_owned()), "the Cameo's style stays current beside an ordinary rectangle");
        app.session.execute("edit.select", &json!({"ids": [rect]})).unwrap();
        assert_eq!(super::current_style(&app), None, "a selection without a Cameo has no current style");
    }
}
