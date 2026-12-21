//! Camera Format: the contextual tab of a Cameo (a picture with [`deckcraft_model::Shape::cameo`]
//! set). The shell owns the tab's sections; each section lives in its own module so the capture,
//! style, accessibility, arrange and size work can land independently.

mod accessibility;
mod arrange;
mod camera;
mod size;
mod styles;
use super::{Icon, SlideApp, Ui};
use serde_json::{Value, json};

/// The Cameos in the selection, in selection order. The tab also shows for a mixed selection, so a
/// section that formats Cameos addresses these ids instead of every selected shape.
pub(super) fn cameo_ids(app: &SlideApp) -> Vec<u32> {
    app.session.active().map(|st| st.selected_shapes().iter().filter(|s| s.is_cameo()).map(|s| s.id.0).collect()).unwrap_or_default()
}

/// The Camera Format tab, in PowerPoint's group order.
pub(super) fn camera_format(app: &mut SlideApp, ui: &mut Ui) {
    camera::camera_section(app, ui);
    styles::styles_section(app, ui);
    accessibility::accessibility_section(app, ui);
    arrange::arrange_section(app, ui);
    size::size_section(app, ui);
}

// The Camera Format sections paint their own groups with the ribbon's original egui widgets. The
// upstream shell wraps the tab's body in one `RibbonGroup`; these helpers reproduce the original
// group layout, split arrows, accessible names and steppers the section tests exercise.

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

pub(super) fn small_button_split(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    main_on: bool,
    arrow_on: bool,
    selected: bool,
) -> (egui::Response, Option<egui::Response>) {
    widgets::small_button_split(ui, icon, label, main_on, arrow_on, selected)
}

pub(super) fn menu_item(app: &mut SlideApp, ui: &mut Ui, icon: Icon, label: &str, id: &str, p: Value) {
    let en = enabled(app, id);
    let label = tl!(label);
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
    if ui.add_enabled(enabled(app, "arrange.rotateRight"), egui::Button::new(tl!("More Rotation Options…"))).clicked() {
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
            let (main, arrow) = small_button_split(ui, Icon::Group, "Group", enabled(app, "arrange.group"), true, false);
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

    fn focus_ring(painter: &egui::Painter, rect: Rect, t: &Tokens) {
        painter.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.5, t.accent), egui::StrokeKind::Inside);
    }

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
        let label = tl!(label);
        let font = theme::font(11.0);
        let lines: Vec<&str> = wrap_label(label);
        let text_w = lines.iter().map(|l| ui.fonts_mut(|f| f.layout_no_wrap(l.to_string(), font.clone(), t.text).size().x)).fold(0.0f32, f32::max);
        let w = big_button_width(text_w, split);
        let (rect, resp) = ui.allocate_exact_size(vec2(w, RIBBON_H - 2.0), if enabled { Sense::click() } else { Sense::hover() });
        let spoken = label.replace('\n', " ");
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, spoken.as_str()));
        let painter = ui.painter_at(rect.expand(1.0));
        let arrow_rect = split.then(|| split_arrow_rect(rect));
        let main_resp = resp.clone();
        let arrow_resp = arrow_rect.map(|r| ui.interact(r, resp.id.with("arrow"), if enabled { Sense::click() } else { Sense::hover() }));
        if split && let Some(a) = &arrow_resp {
            let arrow_name = crate::i18n::fmt(tl!("{name} options"), &[("name", spoken.as_str())]);
            a.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, arrow_name.as_str()));
        }
        if let Some(c) = bg(ui, &main_resp, selected, &t) {
            painter.rect_filled(rect, CornerRadius::same(4), c);
        }
        if main_resp.has_focus() {
            focus_ring(&painter, rect, &t);
        }
        if let (Some(ar), Some(a)) = (arrow_rect, &arrow_resp) {
            if let Some(c) = bg(ui, a, false, &t) {
                painter.rect_filled(ar, CornerRadius::same(4), c);
            }
            if a.has_focus() {
                focus_ring(&painter, ar, &t);
            }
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

    pub(super) fn small_button(ui: &mut Ui, icon: Icon, label: &str, enabled: bool, selected: bool) -> Response {
        small_button_ex(ui, icon, label, enabled, selected, false).0
    }

    pub(super) fn small_button_ex(ui: &mut Ui, icon: Icon, label: &str, enabled: bool, selected: bool, split: bool) -> (Response, Option<Response>) {
        small_button_named(ui, icon, label, if label.is_empty() { "Options" } else { label }, enabled, enabled, selected, split)
    }

    pub(super) fn small_button_split(
        ui: &mut Ui,
        icon: Icon,
        label: &str,
        main_enabled: bool,
        arrow_enabled: bool,
        selected: bool,
    ) -> (Response, Option<Response>) {
        small_button_named(ui, icon, label, if label.is_empty() { "Options" } else { label }, main_enabled, arrow_enabled, selected, true)
    }

    #[allow(clippy::too_many_arguments)]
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
        let label = tl!(label);
        let name = tl!(name);
        let font = theme::font(12.0);
        let tw = if label.is_empty() { 0.0 } else { ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), t.text).size().x) + 5.0 };
        let arrow_w = if split { 12.0 } else { 0.0 };
        let w = 24.0 + tw + arrow_w;
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 22.0), if enabled && !split { Sense::click() } else { Sense::hover() });
        if !name.is_empty() && !split {
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, name));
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
            main_resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, name));
            if let Some(a) = &arrow_resp {
                let arrow_name = crate::i18n::fmt(tl!("{name} options"), &[("name", name)]);
                a.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, arrow_enabled, arrow_name.as_str()));
            }
        }
        if let Some(c) = bg(ui, &main_resp, selected, &t) {
            painter.rect_filled(main_rect, CornerRadius::same(4), c);
        }
        if main_resp.has_focus() {
            focus_ring(&painter, main_rect, &t);
        }
        if let Some(a) = &arrow_resp {
            if let Some(c) = bg(ui, a, false, &t) {
                painter.rect_filled(Rect::from_min_max(pos2(rect.max.x - arrow_w, rect.min.y), rect.max), CornerRadius::same(4), c);
            }
            if a.has_focus() {
                focus_ring(&painter, Rect::from_min_max(pos2(rect.max.x - arrow_w, rect.min.y), rect.max), &t);
            }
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
        let label = tl!(label);
        let font = theme::font(12.0);
        let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), t.text).size().x) + 5.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(24.0 + tw, 22.0), if enabled { Sense::click() } else { Sense::hover() });
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, on, label));
        let painter = ui.painter_at(rect);
        if let Some(c) = bg(ui, &resp, false, &t) {
            painter.rect_filled(rect, CornerRadius::same(4), c);
        }
        if resp.has_focus() {
            focus_ring(&painter, rect, &t);
        }
        if on {
            icons::paint(&painter, Rect::from_center_size(pos2(rect.min.x + 12.0, rect.center().y), vec2(17.0, 17.0)), Icon::Check, t.text, !enabled);
        }
        painter.text(pos2(rect.min.x + 24.0, rect.center().y), Align2::LEFT_CENTER, label, font, if enabled { t.text } else { t.text_faint });
        resp
    }

    pub(super) fn group<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
        let r = ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            add(ui)
        });
        separator(ui);
        r.inner
    }

    fn separator(ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        let (rect, _) = ui.allocate_exact_size(vec2(4.0, RIBBON_H - 6.0), Sense::hover());
        ui.painter().line_segment([pos2(rect.center().x, rect.min.y + 6.0), pos2(rect.center().x, rect.max.y - 4.0)], Stroke::new(1.0, t.separator));
    }

    pub(super) fn rows<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(1.0, 0.0);
            ui.add_space(0.0);
            add(ui)
        })
        .inner
    }

    pub(super) fn spinner(ui: &mut Ui, id: &str, label: &str, value: f64, step: f64, suffix: &str, width: f32) -> Option<f64> {
        let t = Tokens::get(ui.ctx());
        let label = tl!(label);
        let key = ui.scope_id().with(id);
        let start_key = key.with("start");
        let mut text: String = ui.data_mut(|d| d.get_temp::<String>(key)).unwrap_or_else(|| fmt_num(value, suffix));
        let mut out = None;
        // The value a spinner arrow steps from: the pending typed edit when it committed in this
        // same frame, else the shape's current value.
        let mut base = value;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let value_name = crate::i18n::fmt(tl!("{label} value"), &[("label", label)]);
            // The baseline is the field's text before this pass edits it: a middle-click paste into
            // an unfocused field inserts and requests focus in the same pass, and the paste is a
            // change from the old value that focus loss must commit.
            let before_edit = text.clone();
            let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(width).font(theme::font(12.0))).accessible_name(value_name);
            if r.has_focus() {
                ui.data_mut(|d| {
                    if d.get_temp::<String>(start_key).is_none() {
                        d.insert_temp(start_key, before_edit);
                    }
                    d.insert_temp(key, text.clone());
                });
            } else if r.lost_focus() {
                ui.data_mut(|d| d.remove::<String>(key));
            } else {
                ui.data_mut(|d| {
                    d.remove::<String>(key);
                    d.remove::<String>(start_key);
                });
            }
            if r.lost_focus() {
                // Commit only an edited value: merely focusing a field (or tabbing through it)
                // must not submit the rounded display value and change the shape's size.
                let start = ui.data_mut(|d| {
                    let start = d.get_temp::<String>(start_key);
                    d.remove::<String>(start_key);
                    start
                });
                if start.as_deref() != Some(text.as_str()) {
                    let trimmed = text.trim();
                    let unit = suffix.trim();
                    let num = if unit.is_empty() { trimmed } else { trimmed.strip_suffix(unit).map(str::trim_end).unwrap_or(trimmed).trim() };
                    if let Ok(v) = num.parse::<f64>()
                        && v.is_finite()
                    {
                        out = Some(v);
                        base = v;
                    }
                }
            }
            let (rect, _) = ui.allocate_exact_size(vec2(12.0, 22.0), Sense::hover());
            let up_rect = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.center().y));
            let up = ui.interact(up_rect, key.with("up"), Sense::click());
            let up_name = crate::i18n::fmt(tl!("Increase {label}"), &[("label", label)]);
            up.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, up_name.as_str()));
            if up.has_focus() {
                focus_ring(ui.painter(), up_rect, &t);
            }
            let down_rect = Rect::from_min_max(pos2(rect.min.x, rect.center().y), rect.max);
            let down = ui.interact(down_rect, key.with("dn"), Sense::click());
            let down_name = crate::i18n::fmt(tl!("Decrease {label}"), &[("label", label)]);
            down.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, down_name.as_str()));
            if down.has_focus() {
                focus_ring(ui.painter(), down_rect, &t);
            }
            let p = ui.painter();
            let c = rect.center();
            p.line_segment([pos2(c.x - 3.0, c.y - 3.0), pos2(c.x, c.y - 6.0)], Stroke::new(1.0, t.text_dim));
            p.line_segment([pos2(c.x, c.y - 6.0), pos2(c.x + 3.0, c.y - 3.0)], Stroke::new(1.0, t.text_dim));
            p.line_segment([pos2(c.x - 3.0, c.y + 3.0), pos2(c.x, c.y + 6.0)], Stroke::new(1.0, t.text_dim));
            p.line_segment([pos2(c.x, c.y + 6.0), pos2(c.x + 3.0, c.y + 3.0)], Stroke::new(1.0, t.text_dim));
            if up.clicked() {
                out = Some(base + step);
            }
            if down.clicked() {
                out = Some(base - step);
            }
        });
        out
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
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            ui.vertical(|ui| {
                // The shared preset catalog (the freeform drawing tools are not presets and are
                // not part of it): every shape a Cameo can take, not only three.
                for preset in deckcraft_geom::preset::CATALOG {
                    if ui.button(tl!(preset.label)).clicked() {
                        picked = Some(preset.name);
                    }
                }
            });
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
            if ui.button(tl!(label)).clicked() {
                run(app, "shape.effects", params);
            }
        }
    }

    pub(super) fn outline_menu(app: &mut SlideApp, ui: &mut Ui, _scheme: &deckcraft_color::ColorScheme, ids: &[u32]) {
        for color in ["tx1", "accent1", "accent2"] {
            let label = crate::i18n::fmt(tl!("Color {color}"), &[("color", color)]);
            if ui.button(label).clicked() {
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
            if ui.button(tl!(label)).clicked() {
                run(app, "shape.line", params);
            }
        }
    }
}
