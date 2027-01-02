//! Selection pane: every object on the slide, front-most first, groups expanded with their
//! children. Click to select (Ctrl toggles, Shift selects a run), drag to restack among
//! siblings, eye to show or hide, padlock to lock, double-click or F2 to rename, arrows to move
//! through the list. Everything it changes goes through engine commands.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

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
                [(Icon::ChevronUp, "Bring Forward", "arrange.bringForward"), (Icon::ChevronDown, "Send Backward", "arrange.sendBackward")]
            {
                if IconButton::new(icon.id()).label(label).enabled(has_selection).show(ui).clicked() {
                    trailing.push((command, json!({})));
                }
            }
        })
        .show(ui, |ui, _| {
            for (label, command) in [("Show All", "selection.showAll"), ("Hide All", "selection.hideAll")] {
                if Button::new(tl!(label)).show(ui).clicked() {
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
        // @rcmola 2026-12-03 (#2453): the drag carries the selection, so dragging one of several
        // selected rows moves them all; an unselected row still moves alone (`SelectUnselected`).
        // A selection holding a group and something inside it drags the grabbed row alone, as
        // before: the list refuses every drop inside a dragged group, so the child could not move.
        .drag_scope(if selection_nests(&rows, &selected) { DragScope::Grabbed } else { DragScope::Selection })
        .show_items(ui, &source, &mut |_, icx| {
            let row = &rows[icx.at];
            let mut line = ListRow::new(row.name.clone())
                .depth(row.depth)
                .cells(icx.cells())
                .toggle(ToggleCell::eye(EYE, !row.hidden).name(if row.hidden { "Show {row}" } else { "Hide {row}" }).always_visible())
                .toggle(ToggleCell::lock(LOCK, row.locked).name(if row.locked { "Unlock {row}" } else { "Lock {row}" }).always_visible());
            if row.group {
                line = line.group(icx.row.open);
            }
            if row.dimmed {
                line = line.ink(RowInk::Dimmed);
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
                // @rcmola 2026-12-03 (#2453): send every moved sibling, not only the grabbed row.
                if let Some(moved) = edit.value()
                    && let Some(params) = reorder_params(&rows, moved.key, &moved.keys, moved.to)
                {
                    commands.push(("arrange.reorder", params));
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

/// The `arrange.reorder` params for a drop: `keys` (the dragged rows, `key` the grabbed one) land
/// at `to`, counted in the rows left once all of `keys` are taken out (descendants of a moved
/// group stay in). Only the grabbed row's siblings move: a group's child never leaves its group,
/// so selected rows elsewhere stay put. `index` counts the siblings left, from the back.
// @rcmola 2026-12-03 (#2453): the list now reports the whole dragged selection; this turns it into
// one `ids` block so the drop is a single command and a single undo step.
fn reorder_params(rows: &[Row], key: u32, keys: &[u32], to: usize) -> Option<serde_json::Value> {
    let parent = rows.iter().find(|row| row.id == key)?.parent;
    let block: Vec<u32> = rows.iter().filter(|row| row.parent == parent && (row.id == key || keys.contains(&row.id))).map(|row| row.id).collect();
    let left: Vec<&Row> = rows.iter().filter(|row| row.id != key && !keys.contains(&row.id)).collect();
    let others: Vec<usize> = left.iter().enumerate().filter(|(_, row)| row.parent == parent).map(|(at, _)| at).collect();
    let above = others.iter().filter(|at| **at < to).count();
    Some(json!({"ids": block, "index": others.len() - above}))
}

/// Whether the selection holds a group together with something inside it (rows as shown).
// @rcmola 2026-12-03 (#2453): such a selection keeps the one-row drag, so a child can still be
// restacked inside its selected group.
// @rcmola 2026-12-06 (#2453): this runs on every paint, so the parent lookup and the selection
// test are hash lookups built once per call, not row scans per selected object (review on #2598:
// Select All on a large slide made the scans grow with the square of the row count).
fn selection_nests(rows: &[Row], selected: &[u32]) -> bool {
    // One selected object cannot hold another.
    if selected.len() < 2 {
        return false;
    }
    // The first row with an id wins, as the row scan did, should a damaged file repeat an id.
    let mut parents: HashMap<u32, Option<u32>> = HashMap::with_capacity(rows.len());
    for row in rows {
        parents.entry(row.id).or_insert(row.parent);
    }
    let chosen: HashSet<u32> = selected.iter().copied().collect();
    let parent_of = |id: u32| parents.get(&id).copied().flatten();
    selected.iter().any(|id| {
        let mut up = parent_of(*id);
        // Rows nest at most 64 deep (`rows`), so the walk ends even on a malformed list.
        for _ in 0..=64 {
            match up {
                Some(p) if chosen.contains(&p) => return true,
                Some(p) => up = parent_of(p),
                None => return false,
            }
        }
        false
    })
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
        SelectionChange::Set(ids) => {
            if let Some(id) = ids.last() {
                commands.push(("selection.select", json!({"id": id})));
                state.anchor = Some(*id);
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
        Entry::new("rename", tl!("Rename")),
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

// @rcmola 2026-12-03 (#2453): unit tests for the drop-to-command step of the multi-row drag.
#[cfg(test)]
mod tests {
    use super::*;

    // @rcmola 2026-12-03 (#2453): a mixed selection moves only the grabbed row's siblings, and the
    // index counts the siblings left, so the block lands where the list showed it.
    #[test]
    fn reorder_params_move_only_the_grabbed_rows_siblings() {
        let row = |id: u32, parent: Option<u32>| Row {
            id,
            name: String::new(),
            depth: usize::from(parent.is_some()),
            group: parent.is_none() && id == 9,
            hidden: false,
            dimmed: false,
            locked: false,
            parent,
        };
        // Shown front-most first: group 9 holding 5 and 4, then 3, 2, 1 at the top level.
        let rows = [row(9, None), row(5, Some(9)), row(4, Some(9)), row(3, None), row(2, None), row(1, None)];
        // 2, 1 and the child 4 dragged by 2 above everything: the child stays out of the block,
        // and the block goes in front of both top-level rows left (9 and 3).
        let p = reorder_params(&rows, 2, &[4, 2, 1], 0).unwrap();
        assert_eq!(p["ids"], json!([2, 1]));
        assert_eq!(p["index"], 2);
        // Dropped at the bottom: behind everything left.
        let p = reorder_params(&rows, 2, &[2, 1], 4).unwrap();
        assert_eq!(p["index"], 0);
        // An unknown grabbed row makes no command.
        assert!(reorder_params(&rows, 42, &[42], 0).is_none());
        // A group with its own child selected nests; siblings or a lone child do not.
        assert!(selection_nests(&rows, &[9, 4]));
        assert!(!selection_nests(&rows, &[9, 3, 1]));
        assert!(!selection_nests(&rows, &[5, 4]));
    }

    // @rcmola 2026-12-06 (#2453): the walk must climb past a group that is not selected, so a
    // grandchild with its outer group still nests; the one-level cases above miss a walk that
    // stops at the direct parent.
    #[test]
    fn selection_nests_climbs_past_an_unselected_inner_group() {
        let row = |id: u32, parent: Option<u32>| Row {
            id,
            name: String::new(),
            depth: 0,
            group: false,
            hidden: false,
            dimmed: false,
            locked: false,
            parent,
        };
        // Group 9 holds group 7, which holds 6; 3 is a top-level sibling of 9.
        let rows = [row(9, None), row(7, Some(9)), row(6, Some(7)), row(3, None)];
        assert!(selection_nests(&rows, &[6, 9]));
        assert!(!selection_nests(&rows, &[6, 3]));
    }
}

#[cfg(test)]
mod ui_tests;
