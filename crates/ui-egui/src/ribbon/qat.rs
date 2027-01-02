//! Quick Access Toolbar: the command buttons at the left of the title bar, which the user can
//! add to (right-click a ribbon button, or the toolbar's Customize menu), remove from and reset.

use craft::keymap::CommandRef;
use craft::ui::bars::{BarItem, BarItems};
use craft::ui::buttons::IconButton;
use craft::ui::contract::{Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::display::Divider;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::access::PopupKind;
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
    deckcraft_engine::find_command(id).map_or_else(|| crate::app::catalog::is_ui_command(id), |command| command.check_enabled(&app.session).is_ok())
}

/// Commands that remain available in the Quick Access Toolbar while Backstage (the File view) is open.
const BACKSTAGE_ALLOWED: &[&str] = &["app.home", "file.new", "app.openDialog", "app.palette", "app.preferences", "app.backstage"];

/// Whether a Quick Access Toolbar item can be run right now.
pub fn is_enabled(app: &SlideApp, id: &str) -> bool {
    if app.backstage_open() && !BACKSTAGE_ALLOWED.contains(&id) {
        return false;
    }
    match id {
        "app.home" => true,
        "file.save" => !app.session.read_only && app.session.active().is_some(),
        "show.fromStart" | "review.spelling" | "app.find" => app.session.active().is_some(),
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

/// Shows the saved command buttons and their customization menus.
pub(crate) fn bar(app: &mut SlideApp, ui: &mut egui::Ui) {
    let saved = app.ui.qat.clone();
    let in_backstage = app.backstage_open();
    let items = saved
        .iter()
        .filter(|q| !in_backstage || is_enabled(app, &q.id))
        .map(|q| {
            BarItem::new(CommandRef::with_params(q.id.clone(), q.params.clone()))
                .label(q.shown_label())
                .icon(Icon::from_name(&q.icon).unwrap_or(Icon::More).id())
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
