//! A table, which a `.ppt` keeps as a group: a rectangle for each cell, and a line for each border.

use deckcraft_model::table::Row;
use deckcraft_model::{Cell, Fill, Line, Shape, ShapeKind, Table};

/// Edges closer than this, in points, are one.
const SAME: f64 = 0.05;
/// Most cells; PowerPoint 2003 made tables of up to 25 by 25, and later ones are of 75 by 75.
const MAX_CELLS: usize = 10_000;

/// The table that the converted `shapes` of the group draw, or `None` if they are not the cells and
/// borders of one: then it stays a group.
pub fn table(shapes: &[Shape]) -> Option<Table> {
    let (lines, cells): (Vec<_>, Vec<_>) = shapes.iter().partition(|s| s.is_line());
    let plain = |s: &&Shape| matches!(s.kind, ShapeKind::Shape) && s.geom.preset_name() == Some("rect");
    if cells.is_empty() || !cells.iter().all(plain) || shapes.iter().any(|s| s.xfrm.is_none_or(|x| x.rot != 0.0)) {
        return None;
    }
    // Left, top, right and bottom.
    let sides = |s: &Shape| s.xfrm.map(|x| [x.x, x.y, x.x + x.w, x.y + x.h]);
    let edges = |low: usize, high: usize| {
        let mut all: Vec<f64> = cells.iter().filter_map(|s| sides(s)).flat_map(|b| [b.get(low).copied(), b.get(high).copied()]).flatten().collect();
        all.sort_by(f64::total_cmp);
        all.dedup_by(|a, b| *a - *b < SAME);
        all
    };
    let (xs, ys) = (edges(0, 2), edges(1, 3));
    let at = |edges: &[f64], v: f64| {
        let i = edges.partition_point(|&e| e < v - SAME);
        edges.get(i).is_some_and(|&e| (e - v).abs() <= SAME).then_some(i)
    };
    let (columns, rows) = (xs.len().checked_sub(1)?, ys.len().checked_sub(1)?);
    if columns == 0 || rows == 0 || columns.checked_mul(rows)? > MAX_CELLS {
        return None;
    }
    // Every cell has one place, and every place a cell.
    let mut grid: Vec<Vec<Option<Cell>>> = vec![vec![None; columns]; rows];
    for s in &cells {
        let [left, top, right, bottom] = sides(s)?;
        let (c0, r0, c1, r1) = (at(&xs, left)?, at(&ys, top)?, at(&xs, right)?, at(&ys, bottom)?);
        if c1 <= c0 || r1 <= r0 {
            return None;
        }
        for (r, row) in grid.iter_mut().enumerate().take(r1).skip(r0) {
            for (c, place) in row.iter_mut().enumerate().take(c1).skip(c0) {
                if place.is_some() {
                    return None;
                }
                *place = Some(if (r, c) == (r0, c0) {
                    Cell { grid_span: u32::try_from(c1 - c0).ok()?, row_span: u32::try_from(r1 - r0).ok()?, ..cell(s) }
                } else {
                    Cell { h_merge: c > c0, v_merge: r > r0, grid_span: 1, row_span: 1, ..Default::default() }
                });
            }
        }
    }
    let cells: Vec<Vec<Cell>> = grid.into_iter().map(|row| row.into_iter().collect::<Option<_>>()).collect::<Option<_>>()?;
    let sizes = |edges: &[f64]| edges.windows(2).map(|w| w.iter().rev().copied().reduce(|high, low| high - low).unwrap_or(0.0)).collect::<Vec<_>>();
    let mut table = Table {
        cols: sizes(&xs),
        rows: sizes(&ys).into_iter().zip(cells).map(|(height, cells)| Row { height, cells }).collect(),
        // Everything it shows is in its cells.
        style: "none".into(),
        first_row: false,
        band_row: false,
        ..Default::default()
    };
    for s in lines {
        let Some(line) = s.line.as_ref().filter(|l| l.fill != Some(Fill::None)) else { continue };
        let [left, top, right, bottom] = sides(s)?;
        let (x0, y0, x1, y1) = (at(&xs, left)?, at(&ys, top)?, at(&xs, right)?, at(&ys, bottom)?);
        if y0 == y1 {
            for c in x0..x1 {
                border(&mut table, y0.checked_sub(1), Some(c), BOTTOM, line);
                border(&mut table, Some(y0), Some(c), TOP, line);
            }
        } else if x0 == x1 {
            for r in y0..y1 {
                border(&mut table, Some(r), x0.checked_sub(1), RIGHT, line);
                border(&mut table, Some(r), Some(x0), LEFT, line);
            }
        } else {
            return None;
        }
    }
    join_borders(&mut table);
    Some(table)
}

const LEFT: usize = 0;
const RIGHT: usize = 1;
const TOP: usize = 2;
const BOTTOM: usize = 3;

fn border(t: &mut Table, row: Option<usize>, column: Option<usize>, side: usize, line: &Line) {
    let cell = row.and_then(|r| t.rows.get_mut(r)).and_then(|r| r.cells.get_mut(column?));
    if let Some(slot) = cell.and_then(|c| c.borders.get_mut(side)) {
        *slot = Some(line.clone());
    }
}

/// A merged cell has the right border of its last column and the bottom one of its last row.
fn join_borders(t: &mut Table) {
    for r in 0..t.rows.len() {
        for c in 0..t.cols.len() {
            let Some(cell) = t.rows.get(r).and_then(|row| row.cells.get(c)).filter(|cell| !cell.is_covered()) else { continue };
            let (last_row, last_column) = (r + cell.row_span as usize - 1, c + cell.grid_span as usize - 1);
            for (row, column, side) in [(r, last_column, RIGHT), (last_row, c, BOTTOM)] {
                let from = t.rows.get(row).and_then(|row| row.cells.get(column)).and_then(|cell| cell.borders.get(side)).cloned().flatten();
                if let (Some(line), true) = (from, (row, column) != (r, c)) {
                    border(t, Some(r), Some(c), side, &line);
                }
            }
        }
    }
}

/// The cell a rectangle draws. Its margins and the place of its text are the cell's, not the text's.
fn cell(s: &Shape) -> Cell {
    let mut text = s.text.clone().unwrap_or_default();
    let body = std::mem::take(&mut text.body);
    let margins = || Some([body.inset_l?, body.inset_r?, body.inset_t?, body.inset_b?]);
    Cell {
        fill: s.fill.clone(),
        margins: margins(),
        anchor: body.anchor,
        anchor_ctr: body.anchor_ctr,
        vertical: body.vert,
        text,
        ..Default::default()
    }
}
