//! Quick Access Toolbar: the command buttons at the left of the title bar, which the user can
//! add to (right-click a ribbon button, or the toolbar's Customize menu), remove from and reset.

use craft::keymap::CommandRef;
use craft::ui::bars::{BarItem, BarItems};
use craft::ui::buttons::IconButton;
use craft::ui::contract::{Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::display::Divider;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::access::PopupKind;
use craft::ui::runtime::env::Word;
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
}

impl Default for QatItem {
    fn default() -> Self {
        QatItem { id: String::new(), params: Value::Null, label: String::new(), icon: Icon::More.name().into() }
    }
}

impl QatItem {
    /// A toolbar item without command parameters.
    pub fn new(id: &str, label: &str, icon: Icon) -> Self {
        QatItem { id: id.into(), params: Value::Null, label: label.into(), icon: icon.name().into() }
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
        if !known(id) {
            return Err(format!("unknown command `{id}`"));
        }
        if !app.ui.qat.iter().any(|q| q.same(id, &params)) {
            let base = common().into_iter().find(|q| q.id == id);
            let label = p.get("label").and_then(Value::as_str).map(String::from).or_else(|| base.as_ref().map(|b| b.label.clone()));
            let label = label.or_else(|| deckcraft_engine::find_command(id).map(|c| c.label.to_string())).unwrap_or_else(|| id.to_string());
            let icon = p.get("icon").and_then(Value::as_str).and_then(Icon::from_name).or_else(|| base.map(|b| b.icon())).unwrap_or(Icon::More);
            app.ui.qat.push(QatItem { id: id.into(), params: params.clone(), label, icon: icon.name().into() });
        }
    }
    if let Some(id) = p.get("remove").and_then(Value::as_str) {
        app.ui.qat.retain(|q| !q.same(id, &params));
    }
    serde_json::to_value(&app.ui.qat).map_err(|e| e.to_string())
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

/// Shows the saved command buttons and their customization menus.
pub(crate) fn bar(app: &mut SlideApp, ui: &mut egui::Ui) {
    let saved = app.ui.qat.clone();
    let items = saved
        .iter()
        .map(|q| {
            BarItem::new(CommandRef::with_params(q.id.clone(), q.params.clone()))
                .label(q.label.clone())
                .icon(Icon::from_name(&q.icon).unwrap_or(Icon::More).id())
        })
        .collect();
    let output = BarItems::new(items).show(ui);
    if let Some(request) = &output.menu
        && let Some(q) = saved.iter().find(|q| q.same(&request.key.id, &request.key.params))
    {
        Menu::context("Quick Access Toolbar", &output.response).show(ui, |ui, _| {
            if MenuItem::new(Word::plain("Remove from Quick Access Toolbar")).show(ui).ran {
                let _ = command(app, &json!({"remove": q.id, "params": q.params}));
            }
        });
    }

    let button = IconButton::new(Icon::ChevronDown.id()).label(Word::plain("Customize Quick Access Toolbar")).popup(PopupKind::Menu).show(ui);
    Menu::new(Word::plain("Customize Quick Access Toolbar")).opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
        MenuItem::heading("Customize Quick Access Toolbar").show(ui);
        let common = common();
        for c in &common {
            let on = app.ui.qat.iter().any(|q| q.same(&c.id, &Value::Null));
            if MenuItem::new(c.label.clone()).check(on).keep_open(true).show(ui).ran {
                let action = if on { "remove" } else { "add" };
                let _ = command(app, &json!({action: c.id}));
            }
        }
        let extras: Vec<_> = app.ui.qat.iter().filter(|q| !common.iter().any(|c| q.same(&c.id, &Value::Null))).cloned().collect();
        if !extras.is_empty() {
            Divider::horizontal().show(ui);
            for q in extras {
                if MenuItem::new(q.label.clone()).check(true).keep_open(true).show(ui).ran {
                    let _ = command(app, &json!({"remove": q.id, "params": q.params}));
                }
            }
        }
        Divider::horizontal().show(ui);
        MenuItem::heading("Right-click any ribbon button to add it.").show(ui);
        if MenuItem::new(Word::plain("Reset to Defaults")).show(ui).ran {
            let _ = command(app, &json!({"reset": true}));
        }
    });
}
