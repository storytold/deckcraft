use std::sync::{Arc, Mutex};

use craft::i18n::Word;
use craft::table::ui::grid::{CellAt, CellGrid, GridEdit, GridModel, GridOutput, GridState, LineIndex};
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, PaintUi, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::dialog::DialogHost;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::primitives::TextRun;
use craft::ui::runtime::env::Env;
use craft::ui::style::TypeRole;
use serde::Deserialize;
use serde_json::{Value, json};

const GRID_DRAFT: &str = "gridDraft";
const GRID_REVISION: &str = "gridRevision";

fn grid_value(fields: &DialogFields) -> Result<Vec<Vec<String>>, String> {
    fields
        .get("grid")
        .and_then(|value| serde_json::to_value(value).ok())
        .and_then(|value| serde_json::from_value(value).ok())
        .ok_or_else(|| tl!("Chart data must be rows of text cells").to_owned())
}

fn replace_grid(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    if !value.as_array().is_some_and(|rows| rows.iter().all(|row| row.as_array().is_some_and(|cells| cells.iter().all(Value::is_string)))) {
        return Err("Chart data must be rows of text cells".to_owned());
    }
    let revision = fields.int(GRID_REVISION).unwrap_or_default().wrapping_add(1);
    // Confirmation can run before the next draw. Invalidate both the submitted draft
    // and the widget that owns it, even when the replacement cells are unchanged.
    fields.remove(GRID_DRAFT);
    fields.set(GRID_REVISION, FieldValue::Int(revision));
    fields.set(key, FieldValue::Json(value));
    Ok(())
}

/// The values the grid editor works over: the sheet, its live draft and its revision.
fn grid_fields(fields: &DialogFields) -> [Option<FieldValue>; 3] {
    ["grid", GRID_DRAFT, GRID_REVISION].map(|key| fields.get(key).cloned())
}

#[derive(Default)]
struct ChartGridEditor {
    grid: GridState,
    editing_cell: Option<CellAt<u32>>,
    /// The values as the last real draw left them.
    left: Option<[Option<FieldValue>; 3]>,
    /// The grid widget's identity; it only counts up, so a retired cell editor cannot come back.
    generation: u64,
}

impl ChartGridEditor {
    fn stage_draft(&mut self, lead_before: Option<CellAt<u32>>, output: &GridOutput, cells: &[Vec<String>], fields: &mut DialogFields) {
        let began = output.edits.iter().any(|edit| matches!(edit, GridEdit::BeginEdit { .. } | GridEdit::ClearAndEdit));
        if began || output.committed.is_some() || output.draft.is_none() {
            self.editing_cell = None;
        }
        fields.remove(GRID_DRAFT);
        let Some(text) = &output.draft else { return };
        // The grid reports draft text alone. Bind it when the lead is stable, then keep its
        // cell even if selection moves before the grid reports the completed edit.
        if self.editing_cell.is_none() && self.grid.selection.active().copied() == lead_before {
            self.editing_cell = lead_before;
        }
        if let Some(cell) = self.editing_cell
            && cells.get(cell.row as usize).and_then(|row| row.get(cell.column as usize)).is_some_and(|value| value != text)
        {
            fields.set(GRID_DRAFT, FieldValue::Json(json!({"row": cell.row, "column": cell.column, "text": text})));
        }
    }
}

#[derive(Deserialize)]
struct ChartCellDraft {
    row: usize,
    column: usize,
    text: String,
}

fn apply_grid_draft(fields: &DialogFields, cells: &mut [Vec<String>]) {
    if let Some(FieldValue::Json(draft)) = fields.get(GRID_DRAFT)
        && let Ok(draft) = ChartCellDraft::deserialize(draft)
        && let Some(cell) = cells.get_mut(draft.row).and_then(|row| row.get_mut(draft.column))
    {
        *cell = draft.text;
    }
}

struct ChartGrid {
    cells: Vec<Vec<String>>,
    rows: LineIndex,
    columns: LineIndex,
    pad: f32,
}

impl ChartGrid {
    fn new(cells: Vec<Vec<String>>, env: &Env) -> Self {
        let rows = cells.len() as u32;
        let columns = cells.iter().map(Vec::len).max().unwrap_or_default() as u32;
        Self {
            cells,
            rows: LineIndex::uniform(env.tokens.typography.body.line_height, rows),
            columns: LineIndex::uniform(env.tokens.size.length.number.sm, columns),
            pad: env.tokens.space.gap.inline,
        }
    }
}

impl GridModel for ChartGrid {
    fn rows(&self) -> &LineIndex {
        &self.rows
    }

    fn columns(&self) -> &LineIndex {
        &self.columns
    }

    fn last_used(&self) -> CellAt<u32> {
        CellAt::new(self.rows.count().saturating_sub(1), self.columns.count().saturating_sub(1))
    }

    fn paint_cell(&self, ui: &mut PaintUi<'_>, rect: egui::Rect, cell: CellAt<u32>, zoom: f32) {
        let text = self.cell_text(cell);
        let inner = rect.shrink2(egui::vec2(self.pad * zoom, 0.0));
        ui.draw().text(inner, &TextRun::new(text.as_str()).role(TypeRole::Body).elide());
    }

    fn cell_text(&self, cell: CellAt<u32>) -> String {
        self.cells.get(cell.row as usize).and_then(|row| row.get(cell.column as usize)).cloned().unwrap_or_default()
    }
}

/// Opens the selected chart's categories and series as an editable sheet.
pub(crate) fn open(app: &crate::SlideApp, ctx: &egui::Context, _params: &Value) -> HostedParamDialog {
    let selected = app.session.active().and_then(|doc| {
        doc.selected_shapes().into_iter().find_map(|shape| match &shape.kind {
            deckcraft_model::ShapeKind::Chart(chart) => Some((chart.as_ref(), shape.id)),
            _ => None,
        })
    });
    let Some((chart, id)) = selected else {
        return HostedParamDialog::new(ctx, "chartData", DialogFields::new(), |fields| {
            let note = Param::read_only_text("note", "", Word::plain(tl!("Select a chart first."))).full_width();
            ParamDialog::new("chartData", Word::plain(tl!("Chart Data")), vec![note])
                .values(Bind::bound(fields))
                .layout(ParamLayout::Document)
                .caption_column(true)
                .close_unchanged(true)
        });
    };
    let mut cells: Vec<Vec<String>> = vec![std::iter::once(String::new()).chain(chart.series.iter().map(|series| series.name.clone())).collect()];
    for (at, category) in chart.categories.iter().enumerate() {
        let values = chart.series.iter().map(|series| series.values.get(at).copied().flatten().map(|value| value.to_string()).unwrap_or_default());
        cells.push(std::iter::once(category.clone()).chain(values).collect());
    }
    let fields = DialogFields::from_pairs([("id", FieldValue::Int(i64::from(id.0))), ("grid", FieldValue::Json(json!(cells)))]);
    let editor = Arc::new(Mutex::new(ChartGridEditor::default()));
    let grid = Param::custom("grid", Word::plain("Chart data"), move |ui, fields, custom| {
        Stack::new()
            .show(ui, |ui, _| {
                let Ok(cells) = grid_value(fields) else {
                    fields.remove(GRID_DRAFT);
                    custom.unparsed(true);
                    return;
                };
                let mut model = ChartGrid::new(cells, &Env::of(ui));
                let mut changed = false;
                let mut editor = editor.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                // Automation and Reset write the fields between draws. Either retires the open cell editor.
                if editor.left.as_ref().is_some_and(|left| *left != grid_fields(fields)) {
                    editor.editing_cell = None;
                    editor.generation = editor.generation.wrapping_add(1);
                }
                let lead_before = editor.grid.selection.active().copied();
                let generation = editor.generation;
                // Every row shows, as the dialog's other rows do; the dialog's body scrolls a long sheet.
                let out = CellGrid::new(Word::plain("Chart data"), &model, &mut editor.grid)
                    .id_salt(("chart-data-grid", generation))
                    .headings(false)
                    .natural_height(true)
                    .show_sheet(ui);
                if let Some(edit) = &out.committed
                    && let Some(cell) = model.cells.get_mut(edit.cell.row as usize).and_then(|row| row.get_mut(edit.cell.column as usize))
                {
                    changed |= *cell != edit.text;
                    cell.clone_from(&edit.text);
                }
                if !craft::ui::runtime::measure::active(ui.ctx()) {
                    editor.stage_draft(lead_before, &out, &model.cells, fields);
                }
                Row::new().show(ui, |ui, _| {
                    if clicked(&Button::new(Word::plain(tl!("+ Row"))).show(ui)) {
                        model.cells.push(vec![String::new(); model.columns.count() as usize]);
                        changed = true;
                    }
                    if clicked(&Button::new(Word::plain(tl!("+ Series"))).show(ui)) {
                        changed |= !model.cells.is_empty();
                        for row in &mut model.cells {
                            row.push(String::new());
                        }
                    }
                });
                if changed {
                    fields.set("grid", FieldValue::Json(json!(model.cells)));
                }
                if !craft::ui::runtime::measure::active(ui.ctx()) {
                    editor.left = Some(grid_fields(fields));
                }
            })
            .output
    })
    .on_set(replace_grid)
    .full_width();
    // The rows are built on each pass, so their translated labels follow a language switch.
    HostedParamDialog::new(ctx, "chartData", fields, move |fields| {
        let rows = vec![
            Param::new("id", "", ParamKind::int(None, None, i64::from(id.0))).shown(false),
            Param::read_only_text("hint", "", Word::plain(tl!("Edit the data: first row = series names, first column = categories."))).full_width(),
            grid.clone(),
        ];
        ParamDialog::new("chartData", Word::plain(tl!("Chart Data")), rows)
            .values(Bind::bound(fields))
            .layout(ParamLayout::Document)
            .caption_column(true)
    })
}

/// Applies the confirmed sheet to its chart, returning any command refusal to the held form.
pub(crate) fn finish(app: &mut crate::SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let Some(id) = result.fields.int("id") else { return Ok(()) };
    let mut cells = grid_value(&result.fields)?;
    apply_grid_draft(&result.fields, &mut cells);
    let categories: Vec<_> = cells.iter().skip(1).map(|row| row.first().cloned().unwrap_or_default()).collect();
    let series: Vec<_> = cells
        .first()
        .into_iter()
        .flatten()
        .skip(1)
        .enumerate()
        .map(|(at, name)| {
            let values: Vec<_> = cells.iter().skip(1).map(|row| row.get(at + 1).and_then(|cell| cell.trim().parse::<f64>().ok())).collect();
            json!({"name": name, "values": values})
        })
        .collect();
    app.run("chart.data", json!({"id": id, "categories": categories, "series": series})).map(|_| ())
}

#[cfg(test)]
mod tests;
