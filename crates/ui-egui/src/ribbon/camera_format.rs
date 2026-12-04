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

// Compatibility widgets: upstream replaced the ribbon's old egui helpers with the framework's
// `RibbonRow` controls. The Camera Format sections still paint their own groups, so these small
// shims keep their original layout and commands without disturbing the new ribbon shell.

pub(super) fn group(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.vertical(add);
}

pub(super) fn rows(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(add);
}

pub(super) fn enabled(_app: &SlideApp, _command: &str) -> bool {
    true
}

pub(super) fn run(app: &mut SlideApp, command: &str, params: Value) {
    let _ = app.run(command, params);
}

pub(super) fn big(app: &mut SlideApp, ui: &mut Ui, icon: Icon, label: &str, command: &str, params: Value) -> egui::Response {
    let r = ui.button(format!("{icon:?}\n{label}"));
    if r.clicked() {
        run(app, command, params);
    }
    r
}

pub(super) fn big_button(ui: &mut Ui, icon: Icon, label: &str, on: bool) -> egui::Response {
    ui.add_enabled(on, egui::Button::new(format!("{icon:?}\n{label}")))
}

pub(super) fn big_button_ex(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    on: bool,
    _split: bool,
    selected: bool,
) -> (egui::Response, Option<egui::Response>) {
    let main = ui.add_enabled(on, egui::Button::new(format!("{icon:?}\n{label}")).selected(selected));
    let arrow = ui.button("▾");
    (main, Some(arrow))
}

pub(super) fn small_button_ex(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    on: bool,
    _toggle: bool,
    split: bool,
) -> (egui::Response, Option<egui::Response>) {
    let main = ui.add_enabled(on, egui::Button::new(format!("{icon:?} {label}")));
    (main, split.then(|| ui.button("▾")))
}

pub(super) fn small(app: &mut SlideApp, ui: &mut Ui, icon: Icon, label: &str, command: &str, params: Value) {
    let r = ui.button(format!("{icon:?} {label}"));
    if r.clicked() {
        run(app, command, params);
    }
}

pub(super) fn scheme(_app: &SlideApp) -> deckcraft_color::ColorScheme {
    deckcraft_model::theme::Theme::default().colors
}

pub(super) fn arrange_group(app: &mut SlideApp, ui: &mut Ui) {
    for (label, command) in [
        ("Bring to Front", "arrange.bringToFront"),
        ("Send to Back", "arrange.sendToBack"),
        ("Group", "arrange.group"),
        ("Ungroup", "arrange.ungroup"),
        ("Rotate", "arrange.rotateRight"),
    ] {
        small(app, ui, Icon::Arrange, label, command, json!({}));
    }
}

/// Old widget helpers used by the Camera Format sections.
pub(super) mod widgets {
    #[allow(clippy::wildcard_imports)]
    use super::*;

    pub(super) struct PopupAnchor {
        arrow: egui::Response,
    }

    impl PopupAnchor {
        pub(super) fn show(self, add: impl FnOnce(&mut Ui)) {
            egui::Popup::menu(&self.arrow).show(add);
        }
    }

    pub(super) fn arrow_popup(_main: &egui::Response, arrow: &egui::Response) -> PopupAnchor {
        PopupAnchor { arrow: arrow.clone() }
    }

    pub(super) fn arrow_color_popup(_main: &egui::Response, arrow: &egui::Response) -> PopupAnchor {
        PopupAnchor { arrow: arrow.clone() }
    }

    pub(super) fn small_button(ui: &mut Ui, icon: Icon, label: &str, on: bool, selected: bool) -> egui::Response {
        ui.add_enabled(on, egui::Button::new(format!("{icon:?} {label}")).selected(selected))
    }

    pub(super) fn spinner(ui: &mut Ui, _id: &str, label: &str, value: f64, step: f64, suffix: &str, _width: f32) -> Option<f64> {
        let mut v = value;
        let r = ui.add(egui::DragValue::new(&mut v).speed(step).prefix(label).suffix(suffix));
        (r.changed() && v.is_finite()).then_some(v)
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
            for (name, label) in [("rectangle", "Rectangle"), ("ellipse", "Ellipse"), ("roundRect", "Rounded Rectangle")] {
                if ui.button(label).clicked() {
                    picked = Some(name);
                }
            }
        });
        picked
    }

    pub(super) fn effects_menu(_app: &mut SlideApp, ui: &mut Ui, _ids: &[u32]) {
        ui.label("Camera effects");
    }

    pub(super) fn outline_menu(_app: &mut SlideApp, ui: &mut Ui, _scheme: &deckcraft_color::ColorScheme, _ids: &[u32]) {
        ui.label("Camera outline");
    }
}
