//! Selection pane: every object on the slide, front-most first, groups expanded with their
//! children. Click to select (Ctrl toggles, Shift selects a run), drag to restack among
//! siblings, eye to show or hide, padlock to lock, double-click or F2 to rename, arrows to move
//! through the list. Everything it changes goes through engine commands.

use std::borrow::Cow;
use std::collections::HashSet;

use craft::behavior::{ColumnKey, DisplayOrder, ItemSource, Selection, SelectionChange};
use craft::ui::bars::{Bar, BarKind};
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::{
    Bind, CollectionEvent, ColumnSpec, DragScope, DragSelection, Entry, Props as _, ReorderRule, Show as _, ShowCollection as _, ShowContainer as _,
    ToggleColumn,
};
use craft::ui::list::{List, ListRow, RowInk, ToggleCell};
use craft::ui::menu::Menu;
use deckcraft_model::Shape;
use egui::Ui;
use serde_json::json;

use crate::SlideApp;
use crate::icons::Icon;

/// Pane-only state (nothing here is part of the document).
#[derive(Debug, Default)]
pub struct State {
    /// Groups folded shut.
    pub collapsed: HashSet<u32>,
    /// Last row clicked without Shift (the start of a Shift+click run).
    pub anchor: Option<u32>,
    /// Document (by uid) the state above belongs to.
    owner: Option<u64>,
}

impl State {
    /// Ties folds and the selection anchor to a document because shape ids repeat between documents.
    pub fn bind(&mut self, uid: u64) {
        if self.owner != Some(uid) {
            *self = State { owner: Some(uid), ..State::default() };
        }
    }
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: u32,
    pub name: String,
    pub depth: usize,
    pub group: bool,
    pub hidden: bool,
    /// Inside a hidden group: drawn dimmed.
    pub dimmed: bool,
    pub locked: bool,
    pub parent: Option<u32>,
}

/// The rows as listed: front-most first, children under their group unless it's folded.
pub fn rows(shapes: &[Shape], collapsed: &HashSet<u32>) -> Vec<Row> {
    fn rec(v: &[Shape], depth: usize, parent: Option<u32>, dim: bool, collapsed: &HashSet<u32>, out: &mut Vec<Row>) {
        if depth > 64 {
            return;
        }
        for sh in v.iter().rev() {
            out.push(Row {
                id: sh.id.0,
                name: sh.name.clone(),
                depth,
                group: sh.is_group(),
                hidden: sh.hidden,
                dimmed: dim,
                locked: sh.locked,
                parent,
            });
            if sh.is_group() && !collapsed.contains(&sh.id.0) {
                rec(sh.children(), depth + 1, Some(sh.id.0), dim || sh.hidden, collapsed, out);
            }
        }
    }
    let mut out = vec![];
    rec(shapes, 0, None, false, collapsed, &mut out);
    out
}

fn run(app: &mut SlideApp, id: &str, p: serde_json::Value) {
    let _ = app.run(id, p);
}

/// The selection list identity for a document.
pub fn list_id(uid: u64) -> egui::Id {
    egui::Id::unique(("selection_pane", uid))
}

const EYE: ColumnKey = ColumnKey::new("eye");
const LOCK: ColumnKey = ColumnKey::new("lock");
const NAME: ColumnKey = ColumnKey::new("name");

struct Shown<'a> {
    rows: &'a [Row],
    collapsed: &'a HashSet<u32>,
}

impl DisplayOrder<u32> for Shown<'_> {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, at: usize) -> u32 {
        self.rows[at].id
    }

    fn index_of(&self, key: &u32) -> Option<usize> {
        self.rows.iter().position(|row| row.id == *key)
    }

    fn depth(&self, at: usize) -> usize {
        self.rows[at].depth
    }

    fn has_children(&self, at: usize) -> bool {
        self.rows[at].group
    }

    fn open(&self, at: usize) -> bool {
        !self.collapsed.contains(&self.rows[at].id)
    }

    fn text(&self, at: usize) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed(&self.rows[at].name))
    }
}

impl ItemSource<u32> for Shown<'_> {
    fn toggled(&self, at: usize, column: &ColumnKey) -> bool {
        if *column == EYE { !self.rows[at].hidden } else { *column == LOCK && self.rows[at].locked }
    }
}

type Command = (&'static str, serde_json::Value);

fn toolbar(ui: &mut Ui, has_selection: bool, commands: &mut Vec<Command>) {
    let mut trailing = Vec::new();
    Bar::new("Selection actions", BarKind::Tool)
        .trailing(|ui, _| {
            for (icon, label, command) in
                [(Icon::ChevronDown, "Send Backward", "arrange.sendBackward"), (Icon::ChevronUp, "Bring Forward", "arrange.bringForward")]
            {
                if IconButton::new(icon.id()).label(label).enabled(has_selection).show(ui).clicked() {
                    trailing.push((command, json!({})));
                }
            }
        })
        .show(ui, |ui, _| {
            for (label, command) in [("Show All", "selection.showAll"), ("Hide All", "selection.hideAll")] {
                if Button::new(label).show(ui).clicked() {
                    commands.push((command, json!({})));
                }
            }
        });
    commands.extend(trailing);
}

/// Render the Selection Pane and route visibility, order, rename, and selection actions through
/// engine commands.
pub fn show(app: &mut SlideApp, ui: &mut Ui) {
    let Some(st) = app.session.active() else { return };
    let uid = st.uid;
    app.selpane.bind(uid);
    let rows = rows(st.shapes(), &app.selpane.collapsed);
    let selected: Vec<u32> = st.selection.shapes.iter().map(|id| id.0).collect();
    let selection = Selection::new(selected.clone(), selected.last().copied(), app.selpane.anchor);
    let mut commands = Vec::new();
    toolbar(ui, !selected.is_empty(), &mut commands);
    let source = Shown { rows: &rows, collapsed: &app.selpane.collapsed };
    let out = List::new("Selection")
        .id(list_id(uid))
        .tree(true)
        .selection(Bind::given(selection))
        .rename(true)
        .rename_column(NAME)
        .header(false)
        .natural_height(true)
        .columns(vec![
            ColumnSpec::new(NAME, "", craft::behavior::ColumnWidth::fill(1.0)),
            ColumnSpec::toggle(EYE, "", ToggleColumn::default()).icon(Icon::Eye.id()),
            ColumnSpec::toggle(LOCK, "", ToggleColumn::default()).icon(Icon::Lock.id()),
        ])
        .can_rename(|_| true)
        .can_drag(|_| true)
        .reorder(ReorderRule::new().siblings_only())
        .drag_selection(DragSelection::SelectUnselected)
        .drag_scope(DragScope::Grabbed)
        .show_items(ui, &source, &mut |_, icx| {
            let row = &rows[icx.at];
            let mut line = ListRow::new(row.name.clone())
                .depth(row.depth)
                .cells(icx.cells())
                .toggle(ToggleCell::eye(EYE, !row.hidden).name(if row.hidden { "Show {row}" } else { "Hide {row}" }))
                .toggle(ToggleCell::lock(LOCK, row.locked).name(if row.locked { "Unlock {row}" } else { "Lock {row}" }));
            if row.group {
                line = line.group(icx.row.open);
            }
<<<<<<< HEAD
            if row.dimmed {
                line = line.ink(RowInk::Dimmed);
=======
            let (enter, esc) = (ui.input(|i| i.key_pressed(egui::Key::Enter)), crate::framework::escape_pressed(ui.ctx()));
            if out.lost_focus() || enter || esc {
                app.selpane.renaming = None;
                app.selpane.rename_started = false;
                if !esc && buf.trim() != row.name && !buf.trim().is_empty() {
                    run(app, "shape.rename", json!({"id": row.id, "name": buf.trim()}));
                }
                ui.memory_mut(|m| m.request_focus(row_id(row.id)));
            } else if let Some((_, s)) = app.selpane.renaming.as_mut() {
                *s = buf;
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
            }
            line
        });
    for event in &out.events {
        match event {
            CollectionEvent::Selection { change, mods, .. } => click(&mut app.selpane, &rows, change, mods.shift, mods.cmd, &mut commands),
            CollectionEvent::Picked { key, mods, .. } => {
                click(&mut app.selpane, &rows, &SelectionChange::Set(vec![*key]), mods.shift, mods.cmd, &mut commands);
            }
            CollectionEvent::Open(change) => {
                for row in rows.iter().filter(|row| row.group && (change.all || row.id == change.key)) {
                    if change.open {
                        app.selpane.collapsed.remove(&row.id);
                    } else {
                        app.selpane.collapsed.insert(row.id);
                    }
                }
            }
            CollectionEvent::Toggle(edit) => {
                if let Some(cell) = edit.landed() {
                    if cell.column == EYE {
                        commands.push(("shape.visible", json!({"id": cell.key, "visible": cell.on})));
                    } else if cell.column == LOCK {
                        commands.push(("shape.lock", json!({"id": cell.key})));
                    }
                }
            }
            CollectionEvent::Rename(edit) => {
                if let Some(rename) = edit.value()
                    && let Some(row) = rows.iter().find(|row| row.id == rename.key)
                    && !rename.name.trim().is_empty()
                    && rename.name.trim() != row.name
                {
                    commands.push(("shape.rename", json!({"id": rename.key, "name": rename.name.trim()})));
                }
            }
            CollectionEvent::Reorder(edit) => {
                if let Some(moved) = edit.value()
                    && let Some(from) = rows.iter().position(|row| row.id == moved.key)
                {
                    let parent = rows[from].parent;
                    let others: Vec<_> = rows.iter().enumerate().filter(|(_, row)| row.parent == parent && row.id != moved.key).collect();
                    // `to` excludes the grabbed row, but includes descendants. Count only sibling subtree heads.
                    let above = others.iter().filter(|(at, _)| *at - usize::from(*at > from) < moved.to).count();
                    commands.push(("arrange.reorder", json!({"id": moved.key, "index": others.len() - above})));
                }
            }
            _ => {}
        }
    }
    if let Some(request) = &out.menu
        && let Some(row) = rows.iter().find(|row| row.id == request.key)
    {
        context_menu(ui, &out.response, uid, row, &mut commands);
    }
    for (id, params) in commands {
        run(app, id, params);
    }
}

fn click(state: &mut State, rows: &[Row], change: &SelectionChange<u32>, shift: bool, cmd: bool, commands: &mut Vec<Command>) {
    match change {
        SelectionChange::Set(ids) if shift => {
            if let Some(end) = ids.last().and_then(|id| rows.iter().find(|row| row.id == *id)) {
                let ids: Vec<u32> =
                    ids.iter().copied().filter(|id| rows.iter().any(|row| row.id == *id && row.parent.is_none() == end.parent.is_none())).collect();
                commands.push(("selection.select", json!({"ids": ids, "add": cmd})));
            }
        }
<<<<<<< HEAD
        SelectionChange::Set(ids) => {
            if let Some(id) = ids.last() {
                commands.push(("selection.select", json!({"id": id})));
                state.anchor = Some(*id);
=======
    }

    // Keys while the list has focus.
    if let Some(f) = focused_row
        && app.selpane.renaming.is_none()
    {
        keys(app, ui, &rows, &selected, f);
    }
    // Clicking the empty part of the list doesn't change anything; keep the pane's height.
    let rest = ui.available_size();
    if rest.y > 0.0 {
        ui.allocate_exact_size(vec2(width, rest.y.min(400.0)), Sense::hover());
    }
}

/// Each sibling of `parent`'s block (its row plus its shown children), top to bottom.
fn sibling_blocks(rows: &[Row], rects: &[Rect], parent: Option<u32>) -> Vec<(u32, Rect)> {
    let mut out: Vec<(u32, Rect)> = vec![];
    let depth_of = |id: Option<u32>| id.and_then(|p| rows.iter().find(|r| r.id == p)).map(|r| r.depth + 1).unwrap_or(0);
    let depth = depth_of(parent);
    let mut current: Option<(u32, Rect)> = None;
    for (row, rect) in rows.iter().zip(rects) {
        if row.parent == parent {
            if let Some(c) = current.take() {
                out.push(c);
            }
            current = Some((row.id, *rect));
        } else if row.depth > depth
            && let Some((_, r)) = current.as_mut()
        {
            *r = r.union(*rect);
        } else if let Some(c) = current.take() {
            out.push(c);
        }
    }
    if let Some(c) = current {
        out.push(c);
    }
    out
}

fn click(app: &mut SlideApp, rows: &[Row], k: usize, ctrl: bool, shift: bool) {
    let Some(row) = rows.get(k) else { return };
    if shift && let Some(a) = app.selpane.anchor.and_then(|a| rows.iter().position(|r| r.id == a)) {
        // A run of rows of the same kind (top level, or inside groups) between the anchor and here.
        let (lo, hi) = if a <= k { (a, k) } else { (k, a) };
        let top = row.parent.is_none();
        let ids: Vec<u32> = rows.get(lo..=hi).unwrap_or(&[]).iter().filter(|r| r.parent.is_none() == top).map(|r| r.id).collect();
        run(app, "selection.select", json!({"ids": ids, "add": ctrl}));
        return;
    }
    run(app, "selection.select", json!({"id": row.id, "toggle": ctrl}));
    app.selpane.anchor = Some(row.id);
}

fn keys(app: &mut SlideApp, ui: &Ui, rows: &[Row], selected: &[u32], focused: u32) {
    let (up, down, home, end, f2) = ui.input(|i| {
        (
            i.key_pressed(egui::Key::ArrowUp),
            i.key_pressed(egui::Key::ArrowDown),
            i.key_pressed(egui::Key::Home),
            i.key_pressed(egui::Key::End),
            i.key_pressed(egui::Key::F2),
        )
    });
    let esc = crate::framework::escape_pressed(ui.ctx());
    let cur = selected.last().and_then(|id| rows.iter().position(|r| r.id == *id));
    let to = if up {
        Some(cur.map(|c| c.saturating_sub(1)).unwrap_or(0))
    } else if down {
        Some(cur.map(|c| (c + 1).min(rows.len().saturating_sub(1))).unwrap_or(0))
    } else if home {
        Some(0)
    } else if end {
        Some(rows.len().saturating_sub(1))
    } else {
        None
    };
    if let Some(k) = to
        && let Some(r) = rows.get(k)
        && Some(k) != cur
    {
        run(app, "selection.select", json!({"id": r.id}));
        app.selpane.anchor = Some(r.id);
        ui.memory_mut(|m| m.request_focus(row_id(r.id)));
    }
    if f2
        && let [one] = selected
        && let Some(r) = rows.iter().find(|r| r.id == *one)
    {
        app.selpane.renaming = Some((r.id, r.name.clone()));
        app.selpane.rename_started = false;
    }
    if esc {
        ui.memory_mut(|m| m.surrender_focus(row_id(focused)));
    }
}

fn context_menu(app: &mut SlideApp, resp: &egui::Response, row: &Row) {
    resp.context_menu(|ui| {
        for (label, cmd) in [
            ("Bring to Front", "arrange.bringToFront"),
            ("Bring Forward", "arrange.bringForward"),
            ("Send Backward", "arrange.sendBackward"),
            ("Send to Back", "arrange.sendToBack"),
        ] {
            if ui.button(label).clicked() {
                run(app, cmd, json!({"ids": [row.id]}));
                ui.close();
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
            }
        }
        SelectionChange::Toggle(id) => {
            commands.push(("selection.select", json!({"id": id, "toggle": true})));
            state.anchor = Some(*id);
        }
        SelectionChange::Clear => commands.push(("selection.select", json!({"ids": []}))),
        _ => {}
    }
}

fn context_menu(ui: &mut Ui, response: &egui::Response, uid: u64, row: &Row, commands: &mut Vec<Command>) {
    let entries = [
        Entry::new("arrange.bringToFront", "Bring to Front"),
        Entry::new("arrange.bringForward", "Bring Forward"),
        Entry::new("arrange.sendBackward", "Send Backward"),
        Entry::new("arrange.sendToBack", "Send to Back"),
        Entry::separator(),
        Entry::new("rename", "Rename"),
        Entry::new("shape.visible", if row.hidden { "Show" } else { "Hide" }),
        Entry::new("shape.lock", if row.locked { "Unlock" } else { "Lock" }),
    ];
    if let Some(command) = Menu::context("Selection object", response).pick(ui, &entries).picked {
        match command {
            "rename" => craft::ui::contract::request_rename(ui.ctx(), list_id(uid), &row.id),
            "shape.visible" => commands.push((command, json!({"id": row.id, "visible": row.hidden}))),
            "shape.lock" => commands.push((command, json!({"id": row.id}))),
            _ => commands.push((command, json!({"ids": [row.id]}))),
        }
    }
}

#[cfg(test)]
mod ui_tests;
