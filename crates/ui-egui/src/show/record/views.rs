//! The Record view's Views dropdown: PowerPoint's three record layouts, plus the camera preview
//! toggle. A section agent owns the menu's contents; the shell only calls it and reads
//! [`ViewKind`] for the layout.

use egui::{Color32, CornerRadius, Rect, Sense, Ui, pos2, vec2};

use super::{Layout, RecordView};
use crate::theme;

/// How the Record view splits the screen between the script and the slide.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ViewKind {
    /// A large script with the slide below it.
    #[default]
    Teleprompter,
    /// The slide with a compact script and a next-slide strip.
    Presenter,
    /// The slide alone.
    Slide,
}

impl ViewKind {
    /// The layout's name in the interface language.
    pub(super) fn label(self) -> String {
        match self {
            ViewKind::Teleprompter => tl!("Teleprompter").to_owned(),
            ViewKind::Presenter => tl!("Presenter View").to_owned(),
            ViewKind::Slide => tl!("Slide").to_owned(),
        }
    }
}

/// How far the label and the caret sit in from the control's edges.
const VIEW_INSET: f32 = 10.0;
/// Clear space kept between the label and the caret.
const ARROW_GAP: f32 = 6.0;
/// The caret painted at the right of the control.
const ARROW: &str = "▾";

/// The widest a view label may be: the control minus both insets and the caret.
pub(super) fn label_max_width(r: Rect, arrow_width: f32) -> f32 {
    (r.width() - 2.0 * VIEW_INSET - arrow_width - ARROW_GAP).max(0.0)
}

/// Cut `text` to `max_width`, measured by `measure`, ending with an ellipsis when it does not fit.
pub(super) fn fit_label(text: &str, max_width: f32, measure: impl Fn(&str) -> f32) -> String {
    if measure(text) <= max_width {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let cut = |len: usize| format!("{}…", chars[..len].iter().collect::<String>().trim_end());
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if measure(&cut(mid)) <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    cut(lo)
}

/// Draw the Views dropdown in the bottom-right slot and the camera-preview icon beside it.
pub(super) fn ui(ui: &mut Ui, rec: &mut RecordView, layout: &Layout) {
    let mut changed = false;
    let painter = ui.painter().clone();
    // Camera preview icon: a filled camera body when the preview is up.
    let cp = layout.camera_preview;
    // The Record view has no camera surface yet: hovering explains that instead of offering a
    // click that toggles state nothing draws.
    let cp_resp = ui.interact(cp, ui.scope_id().with("record_camera_preview"), Sense::hover());
    let cp_bg = if cp_resp.hovered() { Color32::from_gray(58) } else { Color32::from_gray(38) };
    painter.rect_filled(cp, CornerRadius::same(5), cp_bg);
    let body = cp.shrink(6.0);
    painter.rect_filled(body, CornerRadius::same(2), if rec.camera_preview { Color32::from_rgb(90, 170, 230) } else { Color32::from_gray(190) });
    painter.rect_filled(
        egui::Rect::from_min_size(pos2(body.max.x - 1.0, body.center().y - 3.0), vec2(4.0, 6.0)),
        CornerRadius::ZERO,
        if rec.camera_preview { Color32::from_rgb(90, 170, 230) } else { Color32::from_gray(190) },
    );
    cp_resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::CheckBox, false, tl!("Camera preview")));
    cp_resp.on_hover_text(tl!("The Record view's camera preview arrives with the camera section"));

    let r = layout.views;
    let resp = ui.interact(r, ui.scope_id().with("record_views"), Sense::click());
    painter.rect_filled(r, CornerRadius::same(5), if resp.hovered() { Color32::from_gray(58) } else { Color32::from_gray(38) });
    if resp.has_focus() {
        painter.rect_stroke(r, CornerRadius::same(5), egui::Stroke::new(1.5, Color32::from_rgb(120, 170, 255)), egui::StrokeKind::Inside);
    }
    let font = theme::font(12.0);
    let label_color = Color32::from_gray(220);
    let full = crate::i18n::fmt(tl!("Views: {view}"), &[("view", &rec.view.label())]);
    let measure = |text: &str| painter.layout_no_wrap(text.to_owned(), font.clone(), label_color).size().x;
    let arrow_w = measure(ARROW);
    let label = fit_label(&full, label_max_width(r, arrow_w), measure);
    painter.text(pos2(r.min.x + VIEW_INSET, r.center().y), egui::Align2::LEFT_CENTER, &label, font.clone(), label_color);
    painter.text(pos2(r.max.x - VIEW_INSET, r.center().y), egui::Align2::RIGHT_CENTER, ARROW, font, Color32::from_gray(200));
    // The accessible name keeps the whole label; only the painted text is cut to fit.
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, &full));
    let popup = egui::Popup::menu(&resp).width(190.0);
    let shown = popup.show(|ui| {
        for view in [ViewKind::Teleprompter, ViewKind::Presenter, ViewKind::Slide] {
            let picked = ui.selectable_label(rec.view == view, view.label()).clicked();
            if picked {
                rec.view = view;
                rec.notes_open = view != ViewKind::Slide;
                changed = true;
                ui.close();
            }
        }
        ui.separator();
        // The shell has no camera surface yet: the switch is offered, but reads as unavailable
        // rather than toggling a preview nothing draws.
        let camera = ui.add_enabled(false, egui::Checkbox::new(&mut rec.camera_preview, tl!("Camera preview")));
        let _ = camera.on_hover_text(tl!("The Record view's camera preview arrives with the camera section"));
        // Slide view hides the pane, so its switch has nothing to show.
        let notes = ui.add_enabled(rec.view != ViewKind::Slide, egui::Checkbox::new(&mut rec.notes_open, tl!("Notes pane")));
        let changed_notes = notes.changed();
        let _ = notes.on_hover_text(tl!("Slide view hides the script"));
        if changed_notes {
            changed = true;
        }
    });
    // The popup is another layer: its rectangle is stored so a wheel over the menu is not the
    // slide's.
    rec.views_menu_rect = shown.as_ref().map(|shown| shown.response.rect);
    let _ = (MENU_BG, changed);
}

/// The bottom-right Views dropdown background colour, shared with section agents.
pub(super) const MENU_BG: Color32 = Color32::from_rgb(38, 38, 42);
