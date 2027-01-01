//! Camera Format: the contextual tab of a Cameo (a picture with [`deckcraft_model::Shape::cameo`]
//! set). The shell owns the tab's sections; each section lives in its own module so the capture,
//! style, accessibility, arrange and size work can land independently.

mod accessibility;
mod arrange;
mod camera;
mod size;
mod styles;
use super::{Icon, SlideApp, Ui};
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use serde_json::{Value, json};

/// The Cameos in the selection, in selection order. The tab also shows for a mixed selection, so a
/// section that formats Cameos addresses these ids instead of every selected shape.
pub(super) fn cameo_ids(app: &SlideApp) -> Vec<u32> {
    app.session.active().map(|st| st.selected_shapes().iter().filter(|s| s.is_cameo()).map(|s| s.id.0).collect()).unwrap_or_default()
}

/// The Camera Format tab, in PowerPoint's group order. Each section is its own ribbon group so
/// the scrolling row can bring any one of them into view instead of clipping one wide group.
pub(super) fn camera_format(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("cameraFormat.camera", "Camera", Icon::Cameo.id().into()), |ui| camera::camera_section(app, ui));
    row.group(RibbonGroup::new("cameraFormat.styles", "Camera Styles", Icon::QuickStyles.id().into()), |ui| styles::styles_section(app, ui));
    row.group(RibbonGroup::new("cameraFormat.accessibility", "Accessibility", Icon::AltText.id().into()), |ui| {
        accessibility::accessibility_section(app, ui);
    });
    row.group(RibbonGroup::new("cameraFormat.arrange", "Arrange", Icon::AlignObjects.id().into()), |ui| arrange::arrange_section(app, ui));
    row.group(RibbonGroup::new("cameraFormat.size", "Size", Icon::SlideSize.id().into()), |ui| size::size_section(app, ui));
}

// The sections paint their own controls with the ribbon's original egui widgets. These helpers
// reproduce the original layouts, split arrows, accessible names and steppers.

pub(super) fn group<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    widgets::group(ui, add)
}

pub(super) fn rows<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    widgets::rows(ui, add)
}

pub(super) fn enabled(app: &SlideApp, id: &str) -> bool {
    deckcraft_engine::find_command(id).map_or_else(|| crate::app::catalog::is_ui_command(id), |command| (command.enabled)(&app.session).is_ok())
}

pub(super) fn run(app: &mut SlideApp, id: &str, p: Value) {
    let _ = app.run(id, p);
}

pub(super) fn big(app: &mut SlideApp, ui: &mut Ui, icon: Icon, label: &str, command: &str, params: Value) -> egui::Response {
    let r = widgets::big_button(ui, icon, label, enabled(app, command));
    if r.clicked() {
        run(app, command, params);
    }
    r
}

pub(super) fn big_button(ui: &mut Ui, icon: Icon, label: &str, on: bool) -> egui::Response {
    widgets::big_button(ui, icon, label, on)
}

pub(super) fn big_button_ex(ui: &mut Ui, icon: Icon, label: &str, on: bool, split: bool, selected: bool) -> (egui::Response, Option<egui::Response>) {
    widgets::big_button_ex(ui, icon, label, on, split, selected)
}

pub(super) fn small(app: &mut SlideApp, ui: &mut Ui, icon: Icon, label: &str, command: &str, params: Value) {
    let en = enabled(app, command);
    let r = widgets::small_button(ui, icon, label, en, false);
    if r.clicked() {
        run(app, command, params);
    }
}

pub(super) fn small_button_ex(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    on: bool,
    selected: bool,
    split: bool,
) -> (egui::Response, Option<egui::Response>) {
    widgets::small_button_ex(ui, icon, label, on, selected, split)
}

pub(super) fn menu_item(app: &mut SlideApp, ui: &mut Ui, icon: Icon, label: &str, id: &str, p: Value) {
    let en = enabled(app, id);
    let r = widgets::small_button(ui, icon, label, en, false);
    if r.clicked() {
        run(app, id, p);
        ui.close();
    }
}

pub(super) fn scheme(_app: &SlideApp) -> deckcraft_color::ColorScheme {
    deckcraft_model::theme::Theme::default().colors
}

pub(super) fn rotate_menu(app: &mut SlideApp, ui: &mut Ui) {
    menu_item(app, ui, Icon::RotateRight, "Rotate Right 90°", "arrange.rotateRight", json!({}));
    menu_item(app, ui, Icon::RotateLeft, "Rotate Left 90°", "arrange.rotateLeft", json!({}));
    ui.separator();
    menu_item(app, ui, Icon::FlipV, "Flip Vertical", "arrange.flipVertical", json!({}));
    menu_item(app, ui, Icon::FlipH, "Flip Horizontal", "arrange.flipHorizontal", json!({}));
    ui.separator();
    if ui.add_enabled(enabled(app, "arrange.rotateRight"), egui::Button::new("More Rotation Options…")).clicked() {
        run(app, "view.pane", json!({"pane": "format", "tab": "size"}));
        ui.close();
    }
}

pub(super) fn align_menu(app: &mut SlideApp, ui: &mut Ui) {
    let selection = app.session.active().map(|d| d.selection.shapes.clone()).unwrap_or_default();
    let to_slide = align_to_slide(app.align_to.as_ref(), &selection);
    let to = if to_slide { "slide" } else { "selection" };
    for (l, e, ic) in [
        ("Align Left", "left", Icon::AlignObjLeft),
        ("Align Center", "center", Icon::AlignObjCenter),
        ("Align Right", "right", Icon::AlignObjRight),
        ("Align Top", "top", Icon::AlignObjTop),
        ("Align Middle", "middle", Icon::AlignObjMiddle),
        ("Align Bottom", "bottom", Icon::AlignObjBottom),
    ] {
        menu_item(app, ui, ic, l, "arrange.align", json!({"edge": e, "to": to}));
    }
    ui.separator();
    menu_item(app, ui, Icon::DistributeH, "Distribute Horizontally", "arrange.distribute", json!({"dir": "horizontal", "to": to}));
    menu_item(app, ui, Icon::DistributeV, "Distribute Vertically", "arrange.distribute", json!({"dir": "vertical", "to": to}));
    ui.separator();
    let en = enabled(app, "arrange.align");
    for (l, slide) in [("Align to Slide", true), ("Align Selected Objects", false)] {
        if widgets::check_item(ui, l, en, to_slide == slide).clicked() {
            app.align_to = Some((selection.clone(), slide));
            ui.close();
        }
    }
}

/// Align to Slide or to the selected objects, as in PowerPoint: one object aligns to the slide and
/// several to each other, unless the other choice was ticked for this same selection.
fn align_to_slide(choice: Option<&(Vec<deckcraft_model::ShapeId>, bool)>, selection: &[deckcraft_model::ShapeId]) -> bool {
    match choice {
        Some((ids, to_slide)) if ids.as_slice() == selection => *to_slide,
        _ => selection.len() < 2,
    }
}

pub(super) fn arrange_group(app: &mut SlideApp, ui: &mut Ui) {
    group(ui, |ui| {
        let sel = enabled(app, "arrange.bringForward");
        let group_en = enabled(app, "arrange.group");
        let (m, a) = big_button_ex(ui, Icon::BringForward, "Bring\nForward", sel, true, false);
        if m.clicked() {
            run(app, "arrange.bringForward", json!({}));
        }
        if let Some(a) = a {
            egui::Popup::menu(&a).show(|ui| {
                menu_item(app, ui, Icon::BringForward, "Bring Forward", "arrange.bringForward", json!({}));
                menu_item(app, ui, Icon::BringToFront, "Bring to Front", "arrange.bringToFront", json!({}));
            });
        }
        let (m, a) = big_button_ex(ui, Icon::SendBackward, "Send\nBackward", sel, true, false);
        if m.clicked() {
            run(app, "arrange.sendBackward", json!({}));
        }
        if let Some(a) = a {
            egui::Popup::menu(&a).show(|ui| {
                menu_item(app, ui, Icon::SendBackward, "Send Backward", "arrange.sendBackward", json!({}));
                menu_item(app, ui, Icon::SendToBack, "Send to Back", "arrange.sendToBack", json!({}));
            });
        }
        big(app, ui, Icon::SelectionPane, "Selection\nPane", "view.pane", json!({"pane": "selection"}));
        let r = big_button(ui, Icon::AlignObjects, "Align", sel);
        egui::Popup::menu(&r).show(|ui| align_menu(app, ui));
        rows(ui, |ui| {
            let arrow_on = group_en || enabled(app, "arrange.ungroup") || enabled(app, "arrange.regroup");
            let (main, arrow) = widgets::small_button_split(ui, Icon::Group, "Group", group_en, arrow_on, false);
            if main.clicked() {
                run(app, "arrange.group", json!({}));
            }
            if let Some(arrow) = arrow {
                egui::Popup::menu(&arrow).show(|ui| {
                    menu_item(app, ui, Icon::Group, "Group", "arrange.group", json!({}));
                    menu_item(app, ui, Icon::Ungroup, "Ungroup", "arrange.ungroup", json!({}));
                    menu_item(app, ui, Icon::Group, "Regroup", "arrange.regroup", json!({}));
                });
            }
            let (main, arrow) = small_button_ex(ui, Icon::Rotate, "Rotate", sel, false, true);
            if main.clicked() {
                run(app, "arrange.rotateRight", json!({}));
            }
            if let Some(arrow) = arrow {
                egui::Popup::menu(&arrow).show(|ui| rotate_menu(app, ui));
            }
        });
    });
}

/// Old widget helpers used by the Camera Format sections.
pub(super) mod widgets {
    #[allow(clippy::wildcard_imports)]
    use super::*;
    use crate::icons;
    use crate::theme::{self, Tokens};
    use egui::{Align2, Color32, CornerRadius, Rect, Response, Sense, Stroke, pos2, vec2};

    const RIBBON_H: f32 = 66.0;
    const SPLIT_ARROW_W: f32 = 14.0;

    fn bg(ui: &Ui, r: &Response, selected: bool, t: &Tokens) -> Option<Color32> {
        if !r.sense.senses_click() && !r.sense.senses_drag() {
            return None;
        }
        if selected {
            Some(t.selected)
        } else if r.is_pointer_button_down_on() {
            Some(t.pressed)
        } else if r.hovered() && ui.is_enabled() {
            Some(t.hover)
        } else {
            None
        }
    }

    pub(super) fn big_button(ui: &mut Ui, icon: Icon, label: &str, enabled: bool) -> Response {
        big_button_ex(ui, icon, label, enabled, false, false).0
    }

    fn split_arrow_rect(rect: Rect) -> Rect {
        Rect::from_min_max(pos2(rect.max.x - SPLIT_ARROW_W, rect.min.y + 38.0), rect.max)
    }

    fn big_button_width(text_w: f32, split: bool) -> f32 {
        (text_w + 10.0 + if split { SPLIT_ARROW_W } else { 0.0 }).max(40.0)
    }

    pub(super) fn big_button_ex(ui: &mut Ui, icon: Icon, label: &str, enabled: bool, split: bool, selected: bool) -> (Response, Option<Response>) {
        let t = Tokens::get(ui.ctx());
        let font = theme::font(11.0);
        let lines: Vec<&str> = wrap_label(label);
        let text_w = lines.iter().map(|l| ui.fonts_mut(|f| f.layout_no_wrap(l.to_string(), font.clone(), t.text).size().x)).fold(0.0f32, f32::max);
        let w = big_button_width(text_w, split);
        let (rect, resp) = ui.allocate_exact_size(vec2(w, RIBBON_H - 2.0), if enabled { Sense::click() } else { Sense::hover() });
        let spoken = label.replace('\n', " ");
        resp.widget_info(|| {
            if selected {
                egui::WidgetInfo::selected(egui::Role::Button, enabled, true, &spoken)
            } else {
                egui::WidgetInfo::labeled(egui::Role::Button, enabled, &spoken)
            }
        });
        let painter = ui.painter_at(rect.expand(1.0));
        let arrow_rect = split.then(|| split_arrow_rect(rect));
        let main_resp = resp.clone();
        let arrow_resp = arrow_rect.map(|r| ui.interact(r, resp.id.with("arrow"), if enabled { Sense::click() } else { Sense::hover() }));
        if split && let Some(a) = &arrow_resp {
            a.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, format!("{spoken} options")));
        }
        if let Some(c) = bg(ui, &main_resp, selected, &t) {
            painter.rect_filled(rect, CornerRadius::same(4), c);
        }
        if let (Some(ar), Some(a)) = (arrow_rect, &arrow_resp)
            && let Some(c) = bg(ui, a, false, &t)
        {
            painter.rect_filled(ar, CornerRadius::same(4), c);
        }
        let icon_rect = Rect::from_center_size(pos2(rect.center().x, rect.min.y + 19.0), vec2(30.0, 30.0));
        icons::paint(&painter, icon_rect, icon, t.text, !enabled);
        let col = if enabled { t.text } else { t.text_faint };
        let label_rect = if split { Rect::from_min_max(rect.min, pos2(rect.max.x - SPLIT_ARROW_W, rect.max.y)) } else { rect };
        let mut y = rect.min.y + 39.0;
        for l in &lines {
            let label_w = ui.fonts_mut(|f| f.layout_no_wrap(l.to_string(), font.clone(), col).size().x);
            let x = label_rect.center().x - label_w / 2.0;
            painter.text(pos2(x, y), Align2::LEFT_TOP, l, font.clone(), col);
            y += 12.5;
        }
        if split {
            let chevron_y = rect.min.y + 39.0 + 12.5 * lines.len().saturating_sub(1) as f32 + 7.0;
            chevron(&painter, pos2(rect.max.x - 7.0, chevron_y), 3.0, col);
        }
        focus_ring(&painter, label_rect, &main_resp, &t);
        if let (Some(ar), Some(a)) = (arrow_rect, &arrow_resp) {
            focus_ring(&painter, ar, a, &t);
        }
        (if split { main_resp } else { resp }, arrow_resp)
    }

    fn wrap_label(label: &str) -> Vec<&str> {
        if let Some((a, b)) = label.split_once('\n') {
            return vec![a, b];
        }
        let words: Vec<&str> = label.split(' ').collect();
        if words.len() >= 2 && label.chars().count() > 8 {
            let mut best = 1;
            let mut best_diff = usize::MAX;
            for k in 1..words.len() {
                let a: usize = words.iter().take(k).map(|w| w.chars().count() + 1).sum();
                let b: usize = words.iter().skip(k).map(|w| w.chars().count() + 1).sum();
                let d = a.abs_diff(b);
                if d < best_diff {
                    best_diff = d;
                    best = k;
                }
            }
            let split_at: usize = words.iter().take(best).map(|w| w.len() + 1).sum::<usize>().saturating_sub(1);
            if let (Some(a), Some(b)) = (label.get(..split_at), label.get(split_at + 1..)) {
                return vec![a, b];
            }
        }
        vec![label]
    }

    fn chevron(p: &egui::Painter, c: egui::Pos2, s: f32, col: Color32) {
        p.line_segment([pos2(c.x - s, c.y - s * 0.5), pos2(c.x, c.y + s * 0.5)], Stroke::new(1.2, col));
        p.line_segment([pos2(c.x, c.y + s * 0.5), pos2(c.x + s, c.y - s * 0.5)], Stroke::new(1.2, col));
    }

    /// The custom controls paint themselves, so they must paint the keyboard-focus ring the
    /// standard egui buttons would have drawn.
    fn focus_ring(painter: &egui::Painter, rect: Rect, response: &Response, t: &Tokens) {
        if response.has_focus() {
            painter.rect_stroke(rect.shrink(1.0), CornerRadius::same(3), Stroke::new(1.5, t.accent), egui::StrokeKind::Inside);
        }
    }

    pub(super) fn small_button(ui: &mut Ui, icon: Icon, label: &str, enabled: bool, selected: bool) -> Response {
        small_button_ex(ui, icon, label, enabled, selected, false).0
    }

    pub(super) fn small_button_ex(ui: &mut Ui, icon: Icon, label: &str, enabled: bool, selected: bool, split: bool) -> (Response, Option<Response>) {
        let name = if label.is_empty() { "Options" } else { label };
        small_button_named(ui, icon, label, name, enabled, enabled, selected, split)
    }

    pub(super) fn small_button_split(
        ui: &mut Ui,
        icon: Icon,
        label: &str,
        main_enabled: bool,
        arrow_enabled: bool,
        selected: bool,
    ) -> (Response, Option<Response>) {
        let name = if label.is_empty() { "Options" } else { label };
        small_button_named(ui, icon, label, name, main_enabled, arrow_enabled, selected, true)
    }

    fn small_button_named(
        ui: &mut Ui,
        icon: Icon,
        label: &str,
        name: &str,
        enabled: bool,
        arrow_enabled: bool,
        selected: bool,
        split: bool,
    ) -> (Response, Option<Response>) {
        let t = Tokens::get(ui.ctx());
        let font = theme::font(12.0);
        let tw = if label.is_empty() { 0.0 } else { ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), t.text).size().x) + 5.0 };
        let arrow_w = if split { 18.0 } else { 0.0 };
        let w = 24.0 + tw + arrow_w;
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 26.0), if enabled && !split { Sense::click() } else { Sense::hover() });
        if !name.is_empty() && !split {
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
        }
        let painter = ui.painter_at(rect);
        let main_rect = Rect::from_min_max(rect.min, pos2(rect.max.x - arrow_w, rect.max.y));
        let main_resp =
            if split { ui.interact(main_rect, resp.id.with("m"), if enabled { Sense::click() } else { Sense::hover() }) } else { resp.clone() };
        let arrow_resp = split.then(|| {
            ui.interact(
                Rect::from_min_max(pos2(rect.max.x - arrow_w, rect.min.y), rect.max),
                resp.id.with("a"),
                if arrow_enabled { Sense::click() } else { Sense::hover() },
            )
        });
        if split {
            main_resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
            if let Some(a) = &arrow_resp {
                a.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, arrow_enabled, format!("{name} options")));
            }
        }
        if let Some(c) = bg(ui, &main_resp, selected, &t) {
            painter.rect_filled(main_rect, CornerRadius::same(4), c);
        }
        if let Some(a) = &arrow_resp
            && let Some(c) = bg(ui, a, false, &t)
        {
            painter.rect_filled(Rect::from_min_max(pos2(rect.max.x - arrow_w, rect.min.y), rect.max), CornerRadius::same(4), c);
        }
        focus_ring(&painter, main_rect, &main_resp, &t);
        if let Some(a) = &arrow_resp {
            focus_ring(&painter, Rect::from_min_max(pos2(rect.max.x - arrow_w, rect.min.y), rect.max), a, &t);
        }
        icons::paint(&painter, Rect::from_center_size(pos2(rect.min.x + 12.0, rect.center().y), vec2(17.0, 17.0)), icon, t.text, !enabled);
        if !label.is_empty() {
            painter.text(pos2(rect.min.x + 24.0, rect.center().y), Align2::LEFT_CENTER, label, font, if enabled { t.text } else { t.text_faint });
        }
        if split {
            chevron(&painter, pos2(rect.max.x - 6.0, rect.center().y), 2.8, t.text_dim);
        }
        (if split { main_resp } else { resp }, arrow_resp)
    }

    pub(super) struct PopupAnchor<'a> {
        arrow: &'a Response,
    }

    impl PopupAnchor<'_> {
        pub(super) fn show(self, add: impl FnOnce(&mut Ui)) {
            egui::Popup::menu(self.arrow).show(|ui| add(ui));
        }
    }

    pub(super) fn arrow_popup<'a>(_main: &'a Response, arrow: &'a Response) -> PopupAnchor<'a> {
        PopupAnchor { arrow }
    }

    pub(super) fn arrow_color_popup<'a>(_main: &'a Response, arrow: &'a Response) -> PopupAnchor<'a> {
        PopupAnchor { arrow }
    }

    pub(super) fn check_item(ui: &mut Ui, label: &str, enabled: bool, on: bool) -> Response {
        let t = Tokens::get(ui.ctx());
        let font = theme::font(12.0);
        let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), t.text).size().x) + 5.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(24.0 + tw, 26.0), if enabled { Sense::click() } else { Sense::hover() });
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, on, label));
        let painter = ui.painter_at(rect);
        if let Some(c) = bg(ui, &resp, false, &t) {
            painter.rect_filled(rect, CornerRadius::same(4), c);
        }
        focus_ring(&painter, rect, &resp, &t);
        if on {
            icons::paint(&painter, Rect::from_center_size(pos2(rect.min.x + 12.0, rect.center().y), vec2(17.0, 17.0)), Icon::Check, t.text, !enabled);
        }
        painter.text(pos2(rect.min.x + 24.0, rect.center().y), Align2::LEFT_CENTER, label, font, if enabled { t.text } else { t.text_faint });
        resp
    }

    pub(super) fn group<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 2.0);
            add(ui)
        })
        .inner
    }

    pub(super) fn rows<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 2.0);
            ui.add_space(0.0);
            add(ui)
        })
        .inner
    }

    #[derive(Clone)]
    struct SpinnerDraft {
        ids: Vec<u32>,
        value: f64,
        text: String,
    }

    pub(super) fn spinner(ui: &mut Ui, label: &str, value: f64, step: f64, suffix: &str, width: f32, ids: &[u32]) -> Option<f64> {
        let t = Tokens::get(ui.ctx());
        let key = ui.scope_id().with(label);
        let mut text: String = ui
            .data_mut(|d| d.get_temp::<SpinnerDraft>(key))
            .filter(|d| d.ids.as_slice() == ids && d.value == value)
            .map_or_else(|| fmt_num(value, suffix), |d| d.text);
        let mut out = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let r =
                ui.add(egui::TextEdit::singleline(&mut text).desired_width(width).font(theme::font(12.0))).accessible_name(format!("{label} value"));
            if r.has_focus() {
                ui.data_mut(|d| d.insert_temp(key, SpinnerDraft { ids: ids.to_vec(), value, text: text.clone() }));
            } else {
                ui.data_mut(|d| d.remove::<SpinnerDraft>(key));
            }
            if r.lost_focus() {
                out = changed_spinner_value(&text, value, suffix);
            }
            let (rect, _) = ui.allocate_exact_size(vec2(12.0, 22.0), Sense::hover());
            let up = ui.interact(Rect::from_min_max(rect.min, pos2(rect.max.x, rect.center().y)), key.with("up"), Sense::click());
            up.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Increase {label}")));
            let down = ui.interact(Rect::from_min_max(pos2(rect.min.x, rect.center().y), rect.max), key.with("dn"), Sense::click());
            down.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Decrease {label}")));
            let p = ui.painter();
            focus_ring(p, up.rect, &up, &t);
            focus_ring(p, down.rect, &down, &t);
            let c = rect.center();
            p.line_segment([pos2(c.x - 3.0, c.y - 3.0), pos2(c.x, c.y - 6.0)], Stroke::new(1.0, t.text_dim));
            p.line_segment([pos2(c.x, c.y - 6.0), pos2(c.x + 3.0, c.y - 3.0)], Stroke::new(1.0, t.text_dim));
            p.line_segment([pos2(c.x - 3.0, c.y + 3.0), pos2(c.x, c.y + 6.0)], Stroke::new(1.0, t.text_dim));
            p.line_segment([pos2(c.x, c.y + 6.0), pos2(c.x + 3.0, c.y + 3.0)], Stroke::new(1.0, t.text_dim));
            if up.clicked() {
                out = Some(out.unwrap_or(value) + step);
            }
            if down.clicked() {
                out = Some(out.unwrap_or(value) - step);
            }
        });
        out
    }

    /// The value a spinner draft changes to, or `None` when it was not actually edited (a focus
    /// visit or a retyped value that still formats identically). Only the shown unit suffix is
    /// removed; the rest must parse as one finite number, so exponent notation stays significant.
    fn changed_spinner_value(text: &str, current: f64, suffix: &str) -> Option<f64> {
        let trimmed = text.trim();
        let number = trimmed.strip_suffix(suffix.trim()).unwrap_or(trimmed).trim();
        let value = number.parse::<f64>().ok().filter(|value| value.is_finite())?;
        (fmt_num(value, suffix) != fmt_num(current, suffix)).then_some(value)
    }

    fn fmt_num(v: f64, suffix: &str) -> String {
        let s = format!("{v:.2}");
        let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
        format!("{s}{suffix}")
    }
}

/// Gallery helpers for the Camera Format tab. The upstream ribbon galleries need a `BodyCx`,
/// which the contextual tab's own group body does not have; these draw the small local pickers
/// the sections need and leave the shared galleries to their own tabs.
pub(super) mod galleries {
    #[allow(clippy::wildcard_imports)]
    use super::*;

    pub(super) fn shapes_gallery(ui: &mut Ui) -> Option<&'static str> {
        let mut picked = None;
        ui.vertical(|ui| {
            for (name, label) in [("rect", "Rectangle"), ("ellipse", "Ellipse"), ("roundRect", "Rounded Rectangle")] {
                if ui.button(label).clicked() {
                    picked = Some(name);
                }
            }
        });
        picked
    }

    pub(super) fn effects_menu(app: &mut SlideApp, ui: &mut Ui, ids: &[u32]) {
        for (label, params) in [
            ("No Shadow", json!({"shadow": "none", "ids": ids})),
            ("Shadow", json!({"shadow": "outer", "ids": ids})),
            ("No Reflection", json!({"reflection": "none", "ids": ids})),
            ("No Glow", json!({"glow": null, "ids": ids})),
            ("Glow", json!({"glow": 6.0, "ids": ids})),
            ("No Soft Edges", json!({"softEdges": 0.0, "ids": ids})),
            ("Bevel", json!({"bevel": "circle", "ids": ids})),
        ] {
            if ui.button(label).clicked() {
                run(app, "shape.effects", params);
            }
        }
    }

    pub(super) fn outline_menu(app: &mut SlideApp, ui: &mut Ui, _scheme: &deckcraft_color::ColorScheme, ids: &[u32]) {
        for color in ["tx1", "accent1", "accent2"] {
            if ui.button(format!("Color {color}")).clicked() {
                app.last_outline = json!(color);
                run(app, "shape.line", json!({"color": color, "ids": ids}));
            }
        }
        for (label, params) in [
            ("0.5 pt", json!({"width": 0.5, "ids": ids})),
            ("1 pt", json!({"width": 1.0, "ids": ids})),
            ("2.25 pt", json!({"width": 2.25, "ids": ids})),
            ("Dashed", json!({"dash": "dash", "ids": ids})),
        ] {
            if ui.button(label).clicked() {
                run(app, "shape.line", params);
            }
        }
    }
}
