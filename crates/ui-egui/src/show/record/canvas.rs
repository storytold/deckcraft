//! The slide canvas decorations the Record view shell owns: the cameo bubble placeholder.
//! The slide itself is drawn by the show's own renderer into `Layout.slide`; the canvas section
//! agent owns bubble drag/resize and the live preview texture.

use egui::{Color32, CornerRadius, Stroke, Ui, vec2};

use super::{Layout, RecordView};

/// The camera bubble. Until a camera backend supplies frames this is a clearly empty placeholder:
/// a dashed ring and a camera glyph, never a fabricated live picture.
pub(super) fn bubble(ui: &Ui, rec: &RecordView, layout: &Layout) {
    if !rec.camera_bubble {
        return;
    }
    let rect = layout.camera;
    if rect.width() < 8.0 {
        return;
    }
    // Without a slide to sit on there is nothing to draw the bubble over: a short window
    // leaves the slide area empty.
    if layout.slide.width() < 1.0 || layout.slide.height() < 1.0 {
        return;
    }
    let painter = ui.painter().with_clip_rect(layout.slide);
    painter.circle_filled(rect.center(), rect.width() * 0.5, Color32::from_rgba_unmultiplied(20, 20, 24, 210));
    painter.circle_stroke(rect.center(), rect.width() * 0.5, Stroke::new(2.0, Color32::from_gray(110)));
    let r = rect.width() * 0.22;
    let body = egui::Rect::from_center_size(rect.center(), vec2(r * 2.0, r * 1.4));
    let body = body.translate(vec2(-r * 0.25, 0.0));
    painter.rect_filled(body, CornerRadius::same((r * 0.25) as u8), Color32::from_gray(150));
    let lens = egui::Rect::from_center_size(body.center(), egui::vec2(r * 0.8, r * 0.8));
    painter.circle_filled(lens.center(), r * 0.4, Color32::from_gray(60));
    painter.text(rect.center() + vec2(0.0, r * 1.25), egui::Align2::CENTER_CENTER, tl!("Camera"), crate::theme::font(10.0), Color32::from_gray(160));
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use egui::Rect;

    #[test]
    fn the_camera_placeholder_label_follows_the_interface_language() {
        let lang = crate::i18n::use_fixture("de", "@id\tlanguage.name\tDeutsch\n\tCamera\tKamera\n");
        crate::i18n::set_current(lang);
        let ctx = egui::Context::default();
        let rec = RecordView { camera_bubble: true, ..Default::default() };
        let layout = Layout {
            full: Rect::NOTHING,
            top: Rect::NOTHING,
            notes: Rect::NOTHING,
            slide: Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(400.0, 400.0)),
            bottom: Rect::NOTHING,
            camera: egui::Rect::from_min_size(egui::pos2(10.0, 10.0), vec2(120.0, 120.0)),
            views: Rect::NOTHING,
            camera_preview: Rect::NOTHING,
            next: None,
        };
        let raw =
            || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(raw(), |ui| bubble(ui, &rec, &layout));
        out.textures_delta.clear();
        let texts: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert!(texts.iter().any(|t| t == "Kamera"), "the camera placeholder label is translated: {texts:?}");
    }
}
