//! Quick Access Toolbar: the command buttons at the left of the title bar, which the user can
//! add to (right-click a ribbon button, or the toolbar's Customize menu), remove from and reset.

use craft::behavior::fit::FitKeep;
use craft::keymap::CommandRef;
use craft::ui::bars::{BarItem, BarItems};
use craft::ui::buttons::IconButton;
use craft::ui::contract::{BodyCx, Gap, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::display::Divider;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::access::PopupKind;
use craft::ui::runtime::env::Env;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::SlideApp;
use crate::icons::Icon;

/// One toolbar button: a command, its parameters, and how it looks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QatItem {
    /// The registered command id.
    pub id: String,
    /// The command's saved arguments; null means no arguments.
    #[serde(skip_serializing_if = "Value::is_null")]
    pub params: Value,
    /// The saved accessible name of the icon button.
    pub label: String,
    /// An [`Icon::name`].
    pub icon: String,
    /// Whether `label` is a caller's own text (`app.qat`'s `label`), shown as given, or an English
    /// interface string (a built-in or ribbon caption) shown in the interface language. `None` in
    /// a toolbar saved before this was recorded: see [`QatItem::shown_label`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub literal: Option<bool>,
}

impl Default for QatItem {
    fn default() -> Self {
        QatItem { id: String::new(), params: Value::Null, label: String::new(), icon: Icon::More.name().into(), literal: None }
    }
}

impl QatItem {
    /// A toolbar item without command parameters.
    pub fn new(id: &str, label: &str, icon: Icon) -> Self {
        QatItem { id: id.into(), params: Value::Null, label: label.into(), icon: icon.name().into(), literal: Some(false) }
    }
    /// The label as drawn: a caller's own text as given, an interface string in the current language.
    /// A legacy item translates only when its command, label, icon and parameters all match a
    /// built-in item. Otherwise the caption may be a caller's own text and stays as saved.
    pub(crate) fn shown_label(&self) -> String {
        let literal = self
            .literal
            .unwrap_or_else(|| !common().iter().any(|c| c.id == self.id && c.label == self.label && c.icon == self.icon && c.params == self.params));
        if literal { self.label.clone() } else { crate::i18n::t_flat(&self.label) }
    }
    fn icon(&self) -> Icon {
        Icon::from_name(&self.icon).unwrap_or(Icon::More)
    }
    /// Whether this item represents the command with these arguments.
    pub(super) fn same(&self, id: &str, params: &Value) -> bool {
        self.id == id && (self.params == *params || (self.params.is_null() && params.as_object().is_some_and(|o| o.is_empty())))
    }
}

/// The commands the Customize menu offers as checkboxes, in PowerPoint's order.
pub fn common() -> Vec<QatItem> {
    vec![
        QatItem::new("app.home", "Home", Icon::Home),
        QatItem::new("file.new", "New", Icon::File),
        QatItem::new("app.openDialog", "Open", Icon::Folder),
        QatItem::new("file.save", "Save", Icon::Save),
        QatItem::new("app.print", "Print", Icon::Print),
        QatItem::new("edit.undo", "Undo", Icon::Undo),
        QatItem::new("edit.redo", "Redo", Icon::Redo),
        QatItem::new("show.fromStart", "Start from Beginning", Icon::PlayFromStart),
        QatItem::new("app.find", "Find", Icon::Search),
        QatItem::new("review.spelling", "Spelling", Icon::Spelling),
        QatItem::new("app.exportDialog", "Export", Icon::Export),
    ]
}

/// The toolbar a new install starts with.
pub fn defaults() -> Vec<QatItem> {
    // Home, Save, Export, Undo, Redo, Start from Beginning: the title bar's buttons before it was customizable.
    let all = common();
    ["app.home", "file.save", "app.exportDialog", "edit.undo", "edit.redo", "show.fromStart"]
        .iter()
        .filter_map(|id| all.iter().find(|q| q.id == *id).cloned())
        .collect()
}

/// `app.qat`: `{add: id, params?, label?, icon?} | {remove: id, params?} | {reset: true}` → the toolbar.
pub fn command(app: &mut SlideApp, p: &Value) -> Result<Value, String> {
    let params = p.get("params").cloned().unwrap_or(Value::Null);
    if p.get("reset").and_then(Value::as_bool) == Some(true) {
        app.ui.qat = defaults();
    }
    if let Some(id) = p.get("add").and_then(Value::as_str) {
        // A caller's `label` is its own text, not an interface string: it is never translated.
        let label = p.get("label").and_then(Value::as_str).map(|l| (l.to_string(), true));
        add(app, id, &params, label, p.get("icon").and_then(Value::as_str).and_then(Icon::from_name))?;
    }
    if let Some(id) = p.get("remove").and_then(Value::as_str) {
        app.ui.qat.retain(|q| !q.same(id, &params));
    }
    serde_json::to_value(&app.ui.qat).map_err(|e| e.to_string())
}

/// Adds `id` with `params` unless the toolbar has it. `label` is the text and whether it is literal
/// (a caller's own) rather than an English interface string; without one, the built-in or command
/// label is used, which follows the interface language.
pub(crate) fn add(app: &mut SlideApp, id: &str, params: &Value, label: Option<(String, bool)>, icon: Option<Icon>) -> Result<(), String> {
    if !known(id) {
        return Err(format!("unknown command `{id}`"));
    }
    if app.ui.qat.iter().any(|q| q.same(id, params)) {
        return Ok(());
    }
    let base = common().into_iter().find(|q| q.id == id);
    let (label, literal) = label
        .or_else(|| base.as_ref().map(|b| (b.label.clone(), false)))
        .or_else(|| deckcraft_engine::find_command(id).map(|c| (c.label.to_string(), false)))
        .unwrap_or_else(|| (id.to_string(), true));
    let icon = icon.or_else(|| base.map(|b| b.icon())).unwrap_or(Icon::More);
    app.ui.qat.push(QatItem { id: id.into(), params: params.clone(), label, icon: icon.name().into(), literal: Some(literal) });
    Ok(())
}

fn known(id: &str) -> bool {
    deckcraft_engine::find_command(id).is_some() || crate::app::catalog::is_ui_command(id)
}

fn enabled(app: &SlideApp, id: &str) -> bool {
    deckcraft_engine::find_command(id).map_or_else(|| crate::app::catalog::is_ui_command(id), |command| (command.enabled)(&app.session).is_ok())
}

/// Whether a Quick Access Toolbar item can be run right now.
pub fn is_enabled(app: &SlideApp, id: &str) -> bool {
    match id {
        "app.home" => true,
        "file.save" | "show.fromStart" | "review.spelling" | "app.find" => app.session.active().is_some(),
        id => enabled(app, id),
    }
}

/// Runs the Quick Access Toolbar item at `index` (0-based) if it exists and is enabled. Returns `true` if run.
pub fn run_index(app: &mut SlideApp, index: usize) -> bool {
    let Some(q) = app.ui.qat.get(index).cloned() else { return false };
    if !is_enabled(app, &q.id) {
        return false;
    }
    let params = if q.params.is_null() { json!({}) } else { q.params };
    let _ = app.run(&q.id, params);
    true
}

/// How many buttons of width `button` (spaced by `item_gap`) fit on the Quick Access Toolbar strip
/// inside `budget`. When all `count` buttons fit, returns `count` (no overflow button needed);
/// otherwise reserves one button slot for `BarItems`'s "More" overflow trigger and returns the
/// largest prefix that fits beside it.
fn visible_count(count: usize, budget: f32, button: f32, item_gap: f32) -> usize {
    if count <= 1 || !budget.is_finite() || button <= 0.0 {
        return count;
    }
    let span = |buttons: usize| -> f32 { if buttons == 0 { 0.0 } else { buttons as f32 * button + (buttons - 1) as f32 * item_gap } };
    if span(count) <= budget + 0.01 {
        return count;
    }
    // Moving 1 item into "More" still takes `count` button slots; only <= count - 2 items plus
    // "More" can be narrower than showing every item directly.
    (0..=count - 2).rev().find(|&kept| span(kept + 1) <= budget + 0.01).unwrap_or(0)
}

/// Shows the saved command buttons and their customization menus.
pub(crate) fn bar(app: &mut SlideApp, ui: &mut egui::Ui, cx: &BodyCx<'_>) {
    let saved = app.ui.qat.clone();
    let button_key = ui.scope_id().with("qat_button_width");
    let button_width =
        ui.ctx().data(|d| d.get_temp::<f32>(button_key)).filter(|w| w.is_finite() && *w > 0.0).unwrap_or_else(|| Env::of(ui).tokens.size.control.md);
    let item_gap = Gap::Inline.points(ui);
    let body_gap = cx.gap().unwrap_or_else(|| Gap::Item.points(ui));
    // All QAT items share section 0 (no section dividers), so `BarItems` treats them as one group
    // and cannot reserve space for the Customize button after it. Spill trailing items into
    // `BarItems`'s own "More" overflow menu (`FitKeep::Menu`) so the strip fits before Customize.
    // `BarItems` resolves app-scoped entries even for stale/unknown saved ids, so count every
    // saved item against the budget.
    let shown = visible_count(saved.len(), cx.rect.width() - button_width - body_gap, button_width, item_gap);
    let items = saved
        .iter()
        .enumerate()
        .map(|(index, q)| {
            let item = BarItem::new(CommandRef::with_params(q.id.clone(), q.params.clone()))
                .label(q.shown_label())
                .icon(Icon::from_name(&q.icon).unwrap_or(Icon::More).id());
            if index < shown { item } else { item.keep(FitKeep::Menu) }
        })
        .collect();
    let output = BarItems::new(items).show(ui);
    if let Some(request) = &output.menu
        && let Some(q) = saved.iter().find(|q| q.same(&request.key.id, &request.key.params))
    {
        Menu::context(tl!("Quick Access Toolbar"), &output.response).show(ui, |ui, _| {
            if MenuItem::new(tl!("Remove from Quick Access Toolbar")).show(ui).ran {
                let _ = command(app, &json!({"remove": q.id, "params": q.params}));
            }
        });
    }

    let button = IconButton::new(Icon::ChevronDown.id()).label(tl!("Customize Quick Access Toolbar")).popup(PopupKind::Menu).show(ui);
    let measured_button = button.response.rect.width();
    if !craft::ui::runtime::measure::active(ui.ctx())
        && !ui.is_sizing_pass()
        && measured_button.is_finite()
        && measured_button > 0.0
        && (measured_button - button_width).abs() > 0.5
    {
        ui.ctx().data_mut(|d| d.insert_temp(button_key, measured_button));
        ui.ctx().request_repaint();
    }
    Menu::new(tl!("Customize Quick Access Toolbar")).opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
        MenuItem::heading(tl!("Customize Quick Access Toolbar")).show(ui);
        let common = common();
        for c in &common {
            let on = app.ui.qat.iter().any(|q| q.same(&c.id, &Value::Null));
            if MenuItem::new(crate::i18n::t_flat(&c.label)).check(on).keep_open(true).show(ui).ran {
                let action = if on { "remove" } else { "add" };
                let _ = command(app, &json!({action: c.id}));
            }
        }
        let extras: Vec<_> = app.ui.qat.iter().filter(|q| !common.iter().any(|c| q.same(&c.id, &Value::Null))).cloned().collect();
        if !extras.is_empty() {
            Divider::horizontal().show(ui);
            for q in extras {
                if MenuItem::new(q.shown_label()).check(true).keep_open(true).show(ui).ran {
                    let _ = command(app, &json!({"remove": q.id, "params": q.params}));
                }
            }
        }
        Divider::horizontal().show(ui);
        MenuItem::heading(tl!("Right-click any ribbon button to add it.")).show(ui);
        if MenuItem::new(tl!("Reset to Defaults")).show(ui).ran {
            let _ = command(app, &json!({"reset": true}));
        }
    });
}

#[cfg(test)]
mod tests {
    use craft::ui::shell::{Caption, CaptionFamily, Captions, Frame, MacInset};
    use egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use serde_json::json;

    use crate::{Services, Session, SlideApp};

    fn title_bar_harness(width: f32, frame: Frame, extra_qat: usize) -> Harness<'static, SlideApp> {
        let mut session = Session::with_new();
        if let Some(doc) = session.active_mut() {
            doc.path = Some("/tmp/Q4 Fleet Dispatch Briefing.pptx".into());
        }
        let mut h = crate::test_harness::harness_with(
            session,
            Services::default(),
            Harness::builder().with_size(egui::vec2(width, 600.0)).with_step_dt(1.0 / 60.0),
            |platform| {
                let desktop =
                    craft::window::policy::Desktop { kind: craft::window::policy::DesktopKind::Other, ssd: None, gtk_theme: None, icon_theme: None };
                platform.install = std::mem::replace(
                    &mut platform.install,
                    craft::ui::runtime::InstallSpec::new(Default::default(), std::sync::Arc::new(craft::window::system::SystemWindows)),
                )
                .frame(craft::window::policy::Decision { frame: frame.clone(), overridden: None, desktop });
                platform.frame = frame;
            },
        );
        for id in ["file.new", "app.openDialog", "app.print", "app.find"].into_iter().take(extra_qat) {
            assert!(h.state_mut().run("app.qat", json!({"add": id})).is_ok());
        }
        // A build without the craft-fonts input lacks shortcut symbol glyphs (such as macOS "⌘")
        // shown on menu rows; font coverage has its own tests.
        h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
        h.run_steps(4);
        h
    }

    fn in_title_bar(node: &egui_kittest::Node<'_>) -> bool {
        node.accesskit_node().bounding_box().is_some_and(|b| b.y0 >= 0.0 && b.y1 <= 44.0)
    }

    fn title_bar_leaf_controls(h: &Harness<'_, SlideApp>) -> Vec<(Role, String, f64, f64)> {
        let mut controls: Vec<(Role, String, f64, f64)> = h
            .query_all_by(|node| {
                matches!(node.role(), Role::Button | Role::Label) && node.bounding_box().is_some_and(|b| b.y0 >= 0.0 && b.y1 <= 44.0)
            })
            .filter_map(|node| {
                let ak = node.accesskit_node();
                let b = ak.bounding_box()?;
                if b.x1 - b.x0 <= 0.5 {
                    return None;
                }
                Some((ak.role(), ak.label().unwrap_or_default(), b.x0, b.x1))
            })
            .collect();
        controls.sort_by(|a, b| a.2.total_cmp(&b.2));
        controls
    }

    fn assert_title_bar_clear(h: &Harness<'_, SlideApp>, width: f32, context: &str) {
        let controls = title_bar_leaf_controls(h);
        for (role, label, x0, x1) in &controls {
            assert!(*x0 >= -0.5 && *x1 <= f64::from(width) + 0.5, "{context}: {role:?} {label:?} [{x0:.1}..{x1:.1}] lies outside [0..{width:.1}]");
        }
        for i in 0..controls.len() {
            for j in (i + 1)..controls.len() {
                let (r1, l1, a0, a1) = &controls[i];
                let (r2, l2, b0, b1) = &controls[j];
                let overlap = a1.min(*b1) - a0.max(*b0);
                assert!(overlap <= 0.5, "{context}: {r1:?} {l1:?} [{a0:.1}..{a1:.1}] overlaps {r2:?} {l2:?} [{b0:.1}..{b1:.1}] by {overlap:.1}pt");
            }
        }
        let customize = controls.iter().find(|(_, l, _, _)| l == "Customize Quick Access Toolbar");
        let appearance = controls.iter().find(|(_, l, _, _)| l == "Light/Dark appearance");
        assert!(customize.is_some(), "{context}: Customize Quick Access Toolbar button is missing");
        assert!(appearance.is_some(), "{context}: Light/Dark appearance button is missing");
        if let (Some((_, _, _, cust_end)), Some((_, _, app_start, _))) = (customize, appearance) {
            assert!(*cust_end <= *app_start + 0.5, "{context}: Customize ends at {cust_end:.1}, past Light/Dark appearance at {app_start:.1}");
        }
    }

    fn windows_frame() -> Frame {
        Frame::Integrated(Captions {
            family: CaptionFamily::Windows,
            layout: craft::window::Layout { left: vec![], right: vec![Caption::Minimize, Caption::Maximize, Caption::Close] },
        })
    }

    #[test]
    fn narrow_title_bar_overflows_qat_without_overlapping_trailing_controls() {
        let narrow_cases = [
            ("native-320", 320.0, Frame::Native, 0),
            ("native-360", 360.0, Frame::Native, 0),
            ("native-375", 375.0, Frame::Native, 0),
            ("native-480-extra-qat", 480.0, Frame::Native, 4),
            ("mac-inset-402", 402.0, Frame::Inset(MacInset::default()), 0),
            ("mac-inset-450", 450.0, Frame::Inset(MacInset::default()), 0),
            ("win-integrated-480", 480.0, windows_frame(), 0),
            ("win-integrated-520", 520.0, windows_frame(), 0),
            ("win-integrated-600-extra-qat", 600.0, windows_frame(), 4),
        ];
        for (name, width, frame, extra_qat) in narrow_cases {
            let h = title_bar_harness(width, frame, extra_qat);
            assert_title_bar_clear(&h, width, name);
            let has_more = h.query_all_by_role_and_label(Role::Button, "More").any(|n| in_title_bar(&n));
            let has_home = h.query_all_by_role_and_label(Role::Button, "Home").any(|n| in_title_bar(&n));
            assert!(has_more, "{name}: overflowing QAT must expose its More button");
            assert!(has_home, "{name}: leading QAT button Home stays visible alongside More");
        }

        let wide = title_bar_harness(900.0, Frame::Native, 0);
        assert_title_bar_clear(&wide, 900.0, "native-900");
        assert!(!wide.query_all_by_role_and_label(Role::Button, "More").any(|n| in_title_bar(&n)), "a wide title bar shows no QAT More button");
        for label in ["Home", "Save", "Export", "Undo", "Redo", "Start from Beginning"] {
            assert!(
                wide.query_all_by_role_and_label(Role::Button, label).any(|n| in_title_bar(&n)),
                "wide title bar keeps QAT button {label:?} directly on the strip"
            );
        }
    }

    #[test]
    fn overflowed_qat_commands_run_from_more_menu_and_escape_closes_it() {
        let mut h = title_bar_harness(375.0, Frame::Native, 0);
        assert_title_bar_clear(&h, 375.0, "native-375");
        assert!(
            !h.query_all_by_role_and_label(Role::Button, "Start from Beginning").any(|n| in_title_bar(&n)),
            "Start from Beginning overflows off the 375pt strip"
        );

        let more = h.query_all_by_role_and_label(Role::Button, "More").find(|n| in_title_bar(n));
        assert!(more.is_some(), "title bar exposes the QAT More overflow button");
        if let Some(more) = more {
            more.click();
        }
        h.run_steps(4);

        assert!(h.query_by_role_and_label(Role::MenuItem, "Redo").is_some(), "overflowed Redo is in the More menu");
        assert!(h.query_by_role_and_label(Role::MenuItem, "Start from Beginning").is_some(), "overflowed Start from Beginning is in the More menu");
        assert!(h.query_by_role_and_label(Role::MenuItem, "Home").is_none(), "visible QAT button Home is not duplicated in the More menu");

        // Escape closes the overflow menu cleanly.
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        assert!(h.query_by_role_and_label(Role::MenuItem, "Start from Beginning").is_none(), "Escape closes the QAT overflow menu");

        // Re-open More and invoke an overflowed command.
        if let Some(more) = h.query_all_by_role_and_label(Role::Button, "More").find(|n| in_title_bar(n)) {
            more.click();
        }
        h.run_steps(4);
        let play = h.query_by_role_and_label(Role::MenuItem, "Start from Beginning");
        assert!(play.is_some(), "re-opened More menu shows Start from Beginning");
        if let Some(play) = play {
            play.click();
        }
        h.run_steps(4);
        assert!(h.state().show.is_some(), "activating Start from Beginning from More starts the slide show");
    }

    #[test]
    fn resizing_title_bar_updates_qat_overflow_and_restores_all_items() {
        let mut h = title_bar_harness(900.0, Frame::Native, 0);
        assert_title_bar_clear(&h, 900.0, "wide-initial");
        assert!(!h.query_all_by_role_and_label(Role::Button, "More").any(|n| in_title_bar(&n)));

        h.set_size(egui::vec2(360.0, 600.0));
        h.run_steps(4);
        assert_title_bar_clear(&h, 360.0, "narrow-after-resize");
        assert!(
            h.query_all_by_role_and_label(Role::Button, "More").any(|n| in_title_bar(&n)),
            "shrinking the window moves tail QAT buttons into More"
        );

        h.set_size(egui::vec2(900.0, 600.0));
        h.run_steps(4);
        assert_title_bar_clear(&h, 900.0, "wide-after-restore");
        assert!(
            !h.query_all_by_role_and_label(Role::Button, "More").any(|n| in_title_bar(&n)),
            "widening the window back removes More and restores all QAT buttons"
        );
        assert!(
            h.query_all_by_role_and_label(Role::Button, "Start from Beginning").any(|n| in_title_bar(&n)),
            "Start from Beginning returns directly to the strip when room returns"
        );
    }

    #[test]
    fn unknown_saved_qat_entry_still_counts_against_overflow_budget() {
        let mut h = title_bar_harness(375.0, Frame::Native, 0);
        h.state_mut().ui.qat.push(super::QatItem::new("legacy.removed", "Legacy Action", crate::icons::Icon::More));
        h.run_steps(4);
        assert_title_bar_clear(&h, 375.0, "native-375-unknown-qat");
        assert!(h.query_all_by_role_and_label(Role::Button, "Home").any(|n| in_title_bar(&n)), "known prefix stays inline");
        assert!(h.query_all_by_role_and_label(Role::Button, "More").any(|n| in_title_bar(&n)), "tail items still spill into More");
    }
}
