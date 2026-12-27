//! Charts as ODF chart objects: `Object N/content.xml` holding a `chart:chart` and its data in a
//! local table, written for the chart types ODF has and read back into a [`Chart`].

use std::collections::HashMap;
use std::fmt::Write as _;

use deckcraft_color::Rgba;
use deckcraft_model::chart::{Chart, ChartType, Series};
use deckcraft_model::style::{ColorRef, Fill};

use crate::xml::El;

/// Most rows and columns read from a chart's table (hostile files).
const MAX_CELLS: usize = 200_000;

/// Most bytes of text its repeated cells may add.
const MAX_REPEATED_TEXT: usize = 16 << 20;

/// ODF chart class (without `chart:`) of a chart type, if ODF has one.
fn class(k: ChartType) -> Option<&'static str> {
    use ChartType::*;
    Some(match k {
        Column | StackedColumn | PercentColumn | Bar | StackedBar | PercentBar => "bar",
        Line | LineMarkers | StackedLine => "line",
        Area | StackedArea => "area",
        Pie => "circle",
        Doughnut => "ring",
        Scatter => "scatter",
        Bubble => "bubble",
        Radar => "radar",
        FilledRadar => "filled-radar",
        Stock => "stock",
        _ => return None,
    })
}

/// Can `c` be written as an ODF chart (a combo only of columns, lines and areas)?
pub fn writable(c: &Chart) -> bool {
    match c.kind {
        ChartType::Combo => c.series.iter().all(|s| matches!(class(c.series_kind(s)), Some("bar" | "line" | "area"))),
        k => class(k).is_some(),
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn hex(c: Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

fn cm(pt: f64) -> String {
    format!("{:.3}cm", if pt.is_finite() { pt } else { 0.0 } / 72.0 * 2.54)
}

/// Spreadsheet column letters of 0-based `i` (A, B, ... Z, AA ...).
fn col(mut i: usize) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (i % 26) as u8);
        if i < 26 {
            break;
        }
        i = i / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

fn range(c: usize, r0: usize, r1: usize) -> String {
    let c = col(c);
    format!("local-table.${c}${}:.${c}${}", r0 + 1, r1 + 1)
}

/// Automatic chart styles, de-duplicated.
#[derive(Default)]
struct Styles {
    xml: String,
    seen: HashMap<String, String>,
}

impl Styles {
    fn get(&mut self, props: String) -> String {
        if let Some(n) = self.seen.get(&props) {
            return n.clone();
        }
        let name = format!("ch{}", self.seen.len() + 1);
        let _ = write!(self.xml, "<style:style style:name=\"{name}\" style:family=\"chart\">{props}</style:style>");
        self.seen.insert(props, name.clone());
        name
    }
}

/// The columns a series takes in the table: (values, x values, sizes).
fn columns(kind: &str, next: &mut usize) -> (usize, Option<usize>, Option<usize>) {
    let at = *next;
    match kind {
        // Bubble: y and x values are domains, the sizes the values.
        "bubble" => {
            *next += 3;
            (at + 2, Some(at + 1), Some(at))
        }
        "scatter" => {
            *next += 2;
            (at + 1, Some(at), None)
        }
        _ => {
            *next += 1;
            (at, None, None)
        }
    }
}

/// A stock chart's series in ODF's order: (open,) low, high, close; the model keeps OOXML's
/// (open,) high, low, close.
fn stock_order(n: usize) -> Vec<usize> {
    match n {
        3 => vec![1, 0, 2],
        4 => vec![0, 2, 1, 3],
        _ => (0..n).collect(),
    }
}

fn number(v: Option<f64>) -> String {
    match v.filter(|v| v.is_finite()) {
        Some(v) => format!("<table:table-cell office:value-type=\"float\" office:value=\"{v}\"><text:p>{v}</text:p></table:table-cell>"),
        None => "<table:table-cell/>".into(),
    }
}

fn text_cell(s: &str) -> String {
    format!("<table:table-cell office:value-type=\"string\"><text:p>{}</text:p></table:table-cell>", esc(s))
}

fn legend_position(l: &str) -> &'static str {
    match l {
        "l" => "start",
        "t" => "top",
        "r" => "end",
        "tr" => "top-end",
        _ => "bottom",
    }
}

type Cols<'a> = Vec<(usize, &'a Series, (usize, Option<usize>, Option<usize>))>;

/// One chart object being written.
struct Writer<'a> {
    c: &'a Chart,
    colors: &'a dyn Fn(usize) -> Rgba,
    color_of: &'a dyn Fn(&ColorRef) -> Rgba,
    st: Styles,
    out: String,
    /// Rows of data (categories or points).
    n: usize,
    main: ChartType,
    main_class: &'static str,
}

impl Writer<'_> {
    fn text(size: Option<f64>) -> String {
        size.map(|s| format!("<style:text-properties fo:font-size=\"{s}pt\"/>")).unwrap_or_default()
    }

    fn fill_style(&mut self, f: Rgba) -> String {
        self.st.get(format!("<style:graphic-properties draw:fill=\"solid\" draw:fill-color=\"{}\"/>", hex(f)))
    }

    fn plot_style(&mut self) -> String {
        let c = self.c;
        let mut plot = String::new();
        if matches!(c.kind, ChartType::StackedColumn | ChartType::StackedBar | ChartType::StackedLine | ChartType::StackedArea) {
            plot.push_str(" chart:stacked=\"true\"");
        }
        if matches!(c.kind, ChartType::PercentColumn | ChartType::PercentBar) {
            plot.push_str(" chart:percentage=\"true\"");
        }
        if matches!(self.main, ChartType::Bar | ChartType::StackedBar | ChartType::PercentBar) {
            plot.push_str(" chart:vertical=\"true\"");
        }
        if self.main_class == "bar" {
            let _ = write!(plot, " chart:gap-width=\"{:.0}\" chart:overlap=\"{:.0}\"", c.gap_width, c.overlap);
        }
        self.st.get(format!("<style:chart-properties chart:series-source=\"columns\"{plot}/>"))
    }

    fn head(&mut self, w: f64, h: f64) {
        let c = self.c;
        let chart_fill = c.chart_fill.as_ref().and_then(|f| solid(f, self.color_of));
        let chart_style = self.st.get(format!(
            "<style:graphic-properties draw:stroke=\"none\" draw:fill=\"{}\"{}/>",
            if chart_fill.is_some() { "solid" } else { "none" },
            chart_fill.map(|c| format!(" draw:fill-color=\"{}\"", hex(c))).unwrap_or_default()
        ));
        let _ = write!(
            self.out,
            "<chart:chart svg:width=\"{}\" svg:height=\"{}\" xlink:href=\".\" xlink:type=\"simple\" chart:class=\"chart:{}\" chart:style-name=\"{chart_style}\">",
            cm(w),
            cm(h),
            self.main_class
        );
        if let Some(t) = c.title.as_deref().filter(|t| !t.is_empty()) {
            let ts = self.st.get(Self::text(c.title_size));
            let _ = write!(self.out, "<chart:title chart:style-name=\"{ts}\"><text:p>{}</text:p></chart:title>", esc(t));
        }
        if let Some(l) = &c.legend {
            let ls = self.st.get(Self::text(c.text_size));
            let _ = write!(self.out, "<chart:legend chart:legend-position=\"{}\" chart:style-name=\"{ls}\"/>", legend_position(l));
        }
    }

    fn axis_style(&mut self, hidden: bool, extra: &str) -> String {
        self.st.get(format!("<style:chart-properties chart:display-label=\"{}\"{extra}/>{}", !hidden, Self::text(self.c.text_size)))
    }

    /// A value axis's style: its bounds, its major unit and what `extra` adds.
    fn value_axis_style(&mut self, hidden: bool, (min, max, major): (Option<f64>, Option<f64>, Option<f64>), extra: &str) -> String {
        let mut y = String::new();
        for (k, v) in [("minimum", min), ("maximum", max), ("interval-major", major.filter(|v| *v > 0.0))] {
            if let Some(v) = v.filter(|v| v.is_finite()) {
                let _ = write!(y, " chart:{k}=\"{v}\"");
            }
        }
        self.axis_style(hidden, &(y + extra))
    }

    fn axes(&mut self) {
        let (c, n) = (self.c, self.n);
        if matches!(self.main_class, "circle" | "ring") {
            // A pie's categories still name its slices.
            if n > 0 {
                let _ = write!(
                    self.out,
                    "<chart:axis chart:dimension=\"x\" chart:name=\"primary-x\"><chart:categories table:cell-range-address=\"{}\"/></chart:axis>",
                    range(0, 1, n)
                );
            }
            return;
        }
        let xs = self.axis_style(false, if c.cat_reversed { " chart:reverse-direction=\"true\"" } else { "" });
        let _ = write!(self.out, "<chart:axis chart:dimension=\"x\" chart:name=\"primary-x\" chart:style-name=\"{xs}\">");
        if let Some(t) = c.axis_titles.0.as_deref().filter(|t| !t.is_empty()) {
            let _ = write!(self.out, "<chart:title><text:p>{}</text:p></chart:title>", esc(t));
        }
        if !matches!(self.main_class, "scatter" | "bubble") && n > 0 {
            let _ = write!(self.out, "<chart:categories table:cell-range-address=\"{}\"/>", range(0, 1, n));
        }
        self.out.push_str("</chart:axis>");
        let log = if c.y_log_base.is_some() { " chart:logarithmic=\"true\"" } else { "" };
        let ys = self.value_axis_style(c.y_hidden, (c.y_min, c.y_max, c.y_major), log);
        let _ = write!(self.out, "<chart:axis chart:dimension=\"y\" chart:name=\"primary-y\" chart:style-name=\"{ys}\">");
        if let Some(t) = c.axis_titles.1.as_deref().filter(|t| !t.is_empty()) {
            let _ = write!(self.out, "<chart:title><text:p>{}</text:p></chart:title>", esc(t));
        }
        if c.gridlines {
            self.out.push_str("<chart:grid chart:class=\"major\"/>");
        }
        if c.minor_gridlines {
            self.out.push_str("<chart:grid chart:class=\"minor\"/>");
        }
        self.out.push_str("</chart:axis>");
        if c.series.iter().any(|s| c.on_secondary(s)) {
            let ys = self.value_axis_style(c.y2_hidden, (c.y2_min, c.y2_max, c.y2_major), "");
            let _ = write!(self.out, "<chart:axis chart:dimension=\"y\" chart:name=\"secondary-y\" chart:style-name=\"{ys}\"/>");
        }
    }

    fn series_style(&mut self, i: usize, s: &Series, kind: ChartType, k: &str) -> String {
        let c = self.c;
        let color = s.fill.as_ref().and_then(|f| solid(f, self.color_of)).unwrap_or_else(|| (self.colors)(i));
        let line = s.line.as_ref().and_then(|l| l.fill.as_ref().and_then(|f| solid(f, self.color_of))).unwrap_or(color);
        let mut props = String::new();
        if matches!(k, "line" | "radar" | "scatter") {
            let symbol = if kind == ChartType::LineMarkers || (k == "scatter" && s.marker.as_deref() != Some("none")) { "automatic" } else { "none" };
            let _ = write!(props, " chart:symbol-type=\"{symbol}\"");
            if s.smooth {
                props.push_str(" chart:interpolation=\"cubic-spline\"");
            }
        }
        if c.series_data_labels(s) {
            props.push_str(" chart:data-label-number=\"value\"");
        }
        self.st.get(format!(
            "<style:chart-properties{props}/><style:graphic-properties draw:fill=\"solid\" draw:fill-color=\"{}\" svg:stroke-color=\"{}\"/>",
            hex(color),
            hex(line)
        ))
    }

    fn points(&mut self, s: &Series, every: bool) {
        let n = self.n;
        if every {
            for p in 0..n {
                let f = s.point_fills.iter().find(|(at, _)| *at == p).and_then(|(_, f)| solid(f, self.color_of)).unwrap_or_else(|| (self.colors)(p));
                let ps = self.fill_style(f);
                let _ = write!(self.out, "<chart:data-point chart:style-name=\"{ps}\"/>");
            }
            return;
        }
        let mut p = 0;
        // Points are written in sequence; the first fill of a point is the one that counts.
        let mut fills: Vec<_> = s.point_fills.iter().filter(|(at, _)| *at < n).collect();
        fills.sort_by_key(|(at, _)| *at);
        fills.dedup_by_key(|(at, _)| *at);
        for (at, f) in fills {
            let Some(f) = solid(f, self.color_of) else { continue };
            if *at > p {
                let _ = write!(self.out, "<chart:data-point chart:repeated=\"{}\"/>", at - p);
            }
            let ps = self.fill_style(f);
            let _ = write!(self.out, "<chart:data-point chart:style-name=\"{ps}\"/>");
            p = at + 1;
        }
    }

    fn series(&mut self, cols: &Cols) {
        let (c, rows) = (self.c, self.n.max(1));
        let pie = matches!(self.main_class, "circle" | "ring");
        for (i, s, (vcol, xcol, scol)) in cols {
            let kind = c.series_kind(s);
            let k = class(kind).unwrap_or(self.main_class);
            let ss = self.series_style(*i, s, kind, k);
            let attached = if c.on_secondary(s) { "secondary-y" } else { "primary-y" };
            // A doughnut's rings are pie series.
            let k = if k == "ring" { "circle" } else { k };
            let _ = write!(
                self.out,
                "<chart:series chart:style-name=\"{ss}\" chart:values-cell-range-address=\"{}\" chart:label-cell-address=\"local-table.${}$1\" chart:class=\"chart:{k}\" chart:attached-axis=\"{attached}\">",
                range(*vcol, 1, rows),
                col(*vcol)
            );
            // Bubbles: the y values, then the x values; scatter: the x values.
            let domains: Vec<usize> = match k {
                "bubble" => scol.iter().chain(xcol.iter()).copied().collect(),
                "scatter" => xcol.iter().copied().collect(),
                _ => vec![],
            };
            for d in domains {
                let _ = write!(self.out, "<chart:domain table:cell-range-address=\"{}\"/>", range(d, 1, rows));
            }
            self.points(s, pie || c.vary_colors && cols.len() == 1);
            self.out.push_str("</chart:series>");
        }
        if c.kind == ChartType::Stock {
            self.out.push_str("<chart:stock-gain-marker/><chart:stock-loss-marker/><chart:stock-range-line/>");
        }
        let ws = match c.plot_fill.as_ref().and_then(|f| solid(f, self.color_of)) {
            Some(f) => self.fill_style(f),
            None => self.st.get("<style:graphic-properties draw:stroke=\"none\" draw:fill=\"none\"/>".into()),
        };
        let _ = write!(self.out, "<chart:wall chart:style-name=\"{ws}\"/>");
    }

    /// The data, one row per category: categories, then each series' columns.
    fn table(&mut self, cols: &Cols, width: usize) {
        let n = self.n;
        let mut grid = vec![vec![String::from("<table:table-cell/>"); width]; n + 1];
        for (i, cat) in self.c.categories.iter().enumerate().take(n) {
            grid[i + 1][0] = text_cell(cat);
        }
        for (_, s, (vcol, xcol, scol)) in cols {
            grid[0][*vcol] = text_cell(&s.name);
            for (r, row) in grid.iter_mut().skip(1).enumerate() {
                let value = s.values.get(r).copied().flatten();
                // Bubbles without sizes are all one size.
                let size = if s.sizes.is_empty() { Some(1.0) } else { s.sizes.get(r).copied().flatten() };
                row[*vcol] = number(if scol.is_some() { size } else { value });
                if let Some(x) = xcol {
                    row[*x] = number(s.x_values.get(r).copied().flatten());
                }
                if let Some(y) = scol {
                    row[*y] = number(value);
                }
            }
        }
        self.out.push_str("<table:table table:name=\"local-table\"><table:table-header-columns><table:table-column/></table:table-header-columns>");
        let _ = write!(
            self.out,
            "<table:table-columns><table:table-column table:number-columns-repeated=\"{}\"/></table:table-columns>",
            width.saturating_sub(1).max(1)
        );
        for (r, row) in grid.iter().enumerate() {
            self.out.push_str(match r {
                0 => "<table:table-header-rows><table:table-row>",
                1 => "<table:table-rows><table:table-row>",
                _ => "<table:table-row>",
            });
            row.iter().for_each(|cell| self.out.push_str(cell));
            self.out.push_str(if r == 0 { "</table:table-row></table:table-header-rows>" } else { "</table:table-row>" });
        }
        if grid.len() > 1 {
            self.out.push_str("</table:table-rows>");
        }
        self.out.push_str("</table:table>");
    }
}

/// `content.xml` of a chart object `w` by `h` points; `colors` gives each series (or, for pies,
/// each point) its colour.
pub fn write(c: &Chart, colors: &dyn Fn(usize) -> Rgba, color_of: &dyn Fn(&ColorRef) -> Rgba, w: f64, h: f64) -> Option<String> {
    if !writable(c) {
        return None;
    }
    let main = match c.kind {
        ChartType::Combo => c.series.first().map(|s| c.series_kind(s)).unwrap_or(ChartType::Column),
        k => k,
    };
    let main_class = class(main)?;
    let n = c.categories.len().max(c.series.iter().map(|s| s.values.len()).max().unwrap_or(0));
    let mut wr = Writer { c, colors, color_of, st: Styles::default(), out: String::new(), n, main, main_class };
    let plot_style = wr.plot_style();
    wr.head(w, h);
    let _ = write!(wr.out, "<chart:plot-area chart:style-name=\"{plot_style}\" chart:data-source-has-labels=\"both\">");
    wr.axes();
    let order = if c.kind == ChartType::Stock { stock_order(c.series.len()) } else { (0..c.series.len()).collect() };
    let mut next = 1;
    let mut cols: Cols = Vec::new();
    for &i in &order {
        let Some(s) = c.series.get(i) else { continue };
        let k = class(c.series_kind(s)).unwrap_or(main_class);
        cols.push((i, s, columns(k, &mut next)));
    }
    wr.series(&cols);
    wr.out.push_str("</chart:plot-area>");
    wr.table(&cols, next);
    wr.out.push_str("</chart:chart>");
    Some(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><office:document-content xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" xmlns:chart=\"urn:oasis:names:tc:opendocument:xmlns:chart:1.0\" office:version=\"1.3\"><office:automatic-styles>{}</office:automatic-styles><office:body><office:chart>{}</office:chart></office:body></office:document-content>",
        wr.st.xml, wr.out
    ))
}

/// `styles.xml` of a chart object.
pub fn styles() -> String {
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?><office:document-styles xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" office:version=\"1.3\"/>".into()
}

fn solid(f: &Fill, color_of: &dyn Fn(&ColorRef) -> Rgba) -> Option<Rgba> {
    match f {
        Fill::Solid { color } => Some(color_of(color)),
        _ => None,
    }
}

/// The cells (column, row), 0-based, of a `local-table` range such as `.$B$2:.$B$4` or `.$B$2:.$D$2`.
fn parse_range(r: &str) -> Option<CellRange> {
    let r = r.split_whitespace().next()?;
    let mut parts = r.split(':').map(|p| p.rsplit('.').next().unwrap_or(p).replace('$', ""));
    let a = parts.next()?;
    let b = parts.next().unwrap_or_else(|| a.clone());
    let cell = |s: &str| -> Option<(usize, usize)> {
        let letters: String = s.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
        let row: usize = s.get(letters.len()..)?.parse().ok()?;
        let mut c = 0usize;
        for ch in letters.to_ascii_uppercase().bytes() {
            c = c.checked_mul(26)?.checked_add((ch - b'A' + 1) as usize)?;
        }
        Some((c.checked_sub(1)?, row.checked_sub(1)?))
    };
    let (c0, r0) = cell(&a)?;
    let (c1, r1) = cell(&b)?;
    // A range along one row (series in rows) runs across columns, else down a column.
    let along_row = r1 == r0 && c1 > c0;
    let all = if along_row { c1 - c0 } else { r1.saturating_sub(r0) };
    let n = all.min(MAX_RANGE);
    let cells = (0..=n).map(|i| if along_row { (c0 + i, r0) } else { (c0, r0 + i) }).collect();
    Some(CellRange { cells, along_row, rest: all - n })
}

/// The last cell read from a range, counted from its first.
const MAX_RANGE: usize = 10_000;

/// The cells (column, row) a range names, up to [`MAX_RANGE`].
struct CellRange {
    cells: Vec<(usize, usize)>,
    along_row: bool,
    /// How many more it names.
    rest: usize,
}

impl CellRange {
    /// Does `grid` hold anything in the cells past the limit?
    fn loses(&self, grid: &Grid) -> bool {
        let Some(&(c, r)) = self.cells.last().filter(|_| self.rest > 0) else { return false };
        if self.along_row {
            grid.get(r).is_some_and(|row| row.iter().skip(c + 1).take(self.rest).any(holds))
        } else {
            grid.iter().skip(r + 1).take(self.rest).filter_map(|row| row.get(c)).any(holds)
        }
    }
}

/// Is there anything in a cell?
fn holds(v: &(Option<f64>, String)) -> bool {
    v.0.is_some() || !v.1.is_empty()
}

/// An element's repeat count held to 1,000, and whether that is fewer than it asks for.
fn repeats(el: &El, attr: &str) -> (usize, bool) {
    let n = el.attr(attr).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1);
    (n.clamp(1, 1000), n > 1000)
}

/// A cell's number and text.
fn cell_value(c: &El) -> (Option<f64>, String) {
    let v = c.attr("office:value").or(c.attr("value")).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite());
    let t = c.children_named("p").map(|p| p.text()).collect::<Vec<_>>().join(" ");
    (v.or_else(|| t.trim().parse::<f64>().ok().filter(|v| v.is_finite())), t)
}

type Grid = Vec<Vec<(Option<f64>, String)>>;

/// What a point's own fill counts for in [`MAX_POINTS`].
const FILL_POINTS: usize = 8;
/// Most chart data in a file, in units of a point's 16 bytes.
const MAX_POINTS: usize = 2_000_000;

/// The chart data a file's charts may still add, and whether any was refused.
pub struct Budget {
    left: std::cell::Cell<usize>,
    cut: std::cell::Cell<bool>,
}

impl Default for Budget {
    fn default() -> Self {
        Self { left: std::cell::Cell::new(MAX_POINTS), cut: Default::default() }
    }
}

impl Budget {
    fn take(&self, points: usize) -> bool {
        let left = self.left.get().checked_sub(points);
        match left {
            Some(l) => self.left.set(l),
            None => self.cut.set(true),
        }
        left.is_some()
    }
    pub fn is_cut(&self) -> bool {
        self.cut.get()
    }
}

/// The local table as rows of cells, repeats expanded (up to [`MAX_CELLS`]).
fn table_grid(t: &El, budget: &Budget) -> Grid {
    let mut rows = Vec::new();
    let mut left = (MAX_CELLS, MAX_REPEATED_TEXT);
    if !grid_rows(t, &mut rows, &mut left, 0, &budget.cut) {
        budget.cut.set(true);
    }
    rows
}

/// Takes `cells` cells and `text` bytes from the budgets `left`, if both still hold them.
fn take(left: &mut (usize, usize), cells: usize, text: usize) -> bool {
    match (left.0.checked_sub(cells), left.1.checked_sub(text)) {
        (Some(c), Some(t)) => {
            *left = (c, t);
            true
        }
        _ => false,
    }
}

/// `left`: the cells, and the bytes of repeated text, that may still be added. False when they
/// didn't hold the whole table; `cut` is set when a repeat past the limit loses content.
fn grid_rows(el: &El, rows: &mut Grid, left: &mut (usize, usize), depth: usize, cut: &std::cell::Cell<bool>) -> bool {
    if depth > 4 {
        return false;
    }
    for c in el.elements() {
        match c.local() {
            "table-header-rows" | "table-rows" | "table-row-group" if !grid_rows(c, rows, left, depth + 1, cut) => return false,
            "table-row" => {
                let (reps, fewer) = repeats(c, "number-rows-repeated");
                let mut row = Vec::new();
                for cell in c.elements().filter(|e| e.is("table-cell") || e.is("covered-table-cell")) {
                    let (n, fewer) = repeats(cell, "number-columns-repeated");
                    let v = cell_value(cell);
                    if fewer && holds(&v) {
                        cut.set(true);
                    }
                    if !take(left, n, v.1.len().saturating_mul(n - 1)) {
                        return false;
                    }
                    row.resize(row.len() + n, v);
                }
                if fewer && row.iter().any(holds) {
                    cut.set(true);
                }
                let text = row.iter().map(|v: &(Option<f64>, String)| v.1.len()).sum::<usize>();
                if !take(left, row.len().saturating_mul(reps - 1), text.saturating_mul(reps - 1)) {
                    return false;
                }
                rows.resize(rows.len() + reps, row);
            }
            _ => {}
        }
    }
    true
}

/// Read a chart object's `content.xml` (`doc`), its data taken from `budget`.
pub fn read(doc: &El, budget: &Budget) -> Option<Chart> {
    let chart = doc.path(&["body", "chart", "chart"])?;
    let mut st: HashMap<String, HashMap<String, String>> = HashMap::new();
    if let Some(a) = doc.child("automatic-styles") {
        for s in a.children_named("style") {
            let Some(n) = s.attr("name") else { continue };
            let mut props = HashMap::new();
            for p in s.elements() {
                for (k, v) in &p.attrs {
                    props.insert(k.rsplit_once(':').map_or(k.as_str(), |x| x.1).to_string(), v.clone());
                }
            }
            st.insert(n.to_string(), props);
        }
    }
    let prop = |el: &El, k: &str| el.attr("style-name").and_then(|n| st.get(n)).and_then(|p| p.get(k)).cloned();
    let grid = chart.child("table").map(|t| table_grid(t, budget)).unwrap_or_default();
    let cell = |c: usize, r: usize| grid.get(r).and_then(|row| row.get(c));
    // A cell's text, paid for by its size.
    let text = |c: usize, r: usize| cell(c, r).filter(|v| budget.take(2 + v.1.len() / 16)).map(|v| v.1.clone());
    let range = |r: &str| {
        let range = parse_range(r)?;
        if range.loses(&grid) {
            budget.cut.set(true);
        }
        Some(range.cells)
    };
    let values = |r: &str| -> Vec<Option<f64>> {
        range(r)
            .filter(|cells| budget.take(cells.len()))
            .map(|cells| cells.into_iter().map(|(c, r)| cell(c, r).and_then(|v| v.0)).collect())
            .unwrap_or_default()
    };
    let class = chart.attr("class").unwrap_or("chart:bar");
    let class = class.rsplit(':').next().unwrap_or(class);
    let plot = chart.child("plot-area");
    let pprop = |k: &str| plot.and_then(|p| prop(p, k));
    let stacked = pprop("stacked").as_deref() == Some("true");
    let percent = pprop("percentage").as_deref() == Some("true");
    let vertical = pprop("vertical").as_deref() == Some("true");
    let kind_of = |class: &str, series: Option<&El>| -> ChartType {
        let symbols = series.and_then(|s| prop(s, "symbol-type")).or_else(|| pprop("symbol-type"));
        match class {
            "bar" => match (vertical, stacked, percent) {
                (true, _, true) => ChartType::PercentBar,
                (true, true, _) => ChartType::StackedBar,
                (true, ..) => ChartType::Bar,
                (false, _, true) => ChartType::PercentColumn,
                (false, true, _) => ChartType::StackedColumn,
                _ => ChartType::Column,
            },
            "line" if stacked => ChartType::StackedLine,
            "line" if symbols.as_deref().is_some_and(|s| s != "none") => ChartType::LineMarkers,
            "line" => ChartType::Line,
            "area" if stacked => ChartType::StackedArea,
            "area" => ChartType::Area,
            "circle" => ChartType::Pie,
            "ring" => ChartType::Doughnut,
            "scatter" => ChartType::Scatter,
            "bubble" => ChartType::Bubble,
            "radar" => ChartType::Radar,
            "filled-radar" => ChartType::FilledRadar,
            "stock" => ChartType::Stock,
            _ => ChartType::Column,
        }
    };
    let kind = kind_of(class, None);
    let mut c = Chart {
        kind,
        title: chart.child("title").map(|t| t.text()).filter(|t| !t.trim().is_empty()),
        legend: chart.child("legend").map(|l| {
            match l.attr("legend-position") {
                Some("start") => "l",
                Some("top") => "t",
                Some("end") => "r",
                Some("top-end") => "tr",
                _ => "b",
            }
            .to_string()
        }),
        gridlines: false,
        ..Default::default()
    };
    let mut cat_range = None;
    for axis in plot.iter().flat_map(|p| p.children_named("axis")) {
        let title = axis.child("title").map(|t| t.text()).filter(|t| !t.trim().is_empty());
        let num = |k: &str| prop(axis, k).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite());
        match axis.attr("dimension") {
            Some("x") => {
                c.axis_titles.0 = title;
                cat_range = axis.child("categories").and_then(|k| k.attr("cell-range-address")).map(str::to_string);
                c.cat_reversed = prop(axis, "reverse-direction").as_deref() == Some("true");
            }
            Some("y") if axis.attr("name") == Some("secondary-y") => {
                c.y2_min = num("minimum");
                c.y2_max = num("maximum");
                c.y2_major = num("interval-major").filter(|v| *v > 0.0);
                c.y2_hidden = prop(axis, "display-label").as_deref() == Some("false");
            }
            Some("y") => {
                c.axis_titles.1 = title;
                c.gridlines = axis.children_named("grid").any(|g| g.attr("class") != Some("minor"));
                c.minor_gridlines = axis.children_named("grid").any(|g| g.attr("class") == Some("minor"));
                c.y_min = num("minimum");
                c.y_max = num("maximum");
                c.y_major = num("interval-major").filter(|v| *v > 0.0);
                c.y_log_base = (prop(axis, "logarithmic").as_deref() == Some("true")).then_some(10.0);
                c.y_hidden = prop(axis, "display-label").as_deref() == Some("false");
            }
            _ => {}
        }
    }
    let mut series = Vec::new();
    let mut kinds = Vec::new();
    if plot.iter().flat_map(|p| p.children_named("series")).nth(255).is_some() {
        budget.cut.set(true);
    }
    for s in plot.iter().flat_map(|p| p.children_named("series")).take(255) {
        let own = s.attr("class").map(|k| k.rsplit(':').next().unwrap_or(k).to_string()).unwrap_or_else(|| class.to_string());
        let own = if class == "ring" && own == "circle" { "ring".to_string() } else { own };
        let vals = s.attr("values-cell-range-address").map(values).unwrap_or_default();
        let domains: Vec<Vec<Option<f64>>> = s
            .children_named("domain")
            .filter_map(|d| d.attr("cell-range-address"))
            // No chart type reads more than two.
            .take(2)
            .map(values)
            // An empty column: the points are numbered.
            .map(|v| if v.iter().all(Option::is_none) { vec![] } else { v })
            .collect();
        let name =
            s.attr("label-cell-address").and_then(parse_range).and_then(|v| v.cells.first().and_then(|&(c, r)| text(c, r))).unwrap_or_default();
        let mut se = Series { name, ..Default::default() };
        match own.as_str() {
            "bubble" => {
                se.sizes = if vals.iter().all(|v| v.is_none() || *v == Some(1.0)) { vec![] } else { vals };
                se.values = domains.first().cloned().unwrap_or_default();
                se.x_values = domains.get(1).cloned().unwrap_or_default();
            }
            "scatter" => {
                se.values = vals;
                se.x_values = domains.first().cloned().unwrap_or_default();
            }
            _ => se.values = vals,
        }
        if let Some(col) = prop(s, "fill-color").and_then(|v| Rgba::from_hex(v.trim_start_matches('#'))) {
            se.fill = Some(Fill::solid(ColorRef::rgb(col)));
        }
        if prop(s, "data-label-number").is_some_and(|v| v != "none") {
            se.data_labels = Some(true);
        }
        se.smooth = prop(s, "interpolation").is_some_and(|v| v != "none");
        se.secondary_axis = s.attr("attached-axis") == Some("secondary-y");
        let mut at = 0usize;
        for dp in s.children_named("data-point") {
            let reps = dp.attr("repeated").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).max(1);
            if let Some(col) = prop(dp, "fill-color").and_then(|v| Rgba::from_hex(v.trim_start_matches('#'))) {
                // Only points the series has.
                for k in (0..reps.min(se.values.len().saturating_sub(at))).take_while(|_| budget.take(FILL_POINTS)) {
                    se.point_fills.push((at + k, Fill::solid(ColorRef::rgb(col))));
                }
            }
            at = at.saturating_add(reps);
        }
        kinds.push(kind_of(&own, Some(s)));
        series.push(se);
    }
    if kind == ChartType::Stock {
        let order = stock_order(series.len());
        let mut back: Vec<Option<Series>> = (0..series.len()).map(|_| None).collect();
        for (written, s) in series.into_iter().enumerate() {
            if let Some(&model) = order.get(written)
                && let Some(slot) = back.get_mut(model)
            {
                *slot = Some(s);
            }
        }
        series = back.into_iter().flatten().collect();
    }
    if let Some(first) = kinds.first().filter(|f| kinds.iter().all(|k| k == *f) && class_family(**f) == class_family(kind)) {
        // Series markers tell lines with markers from plain ones.
        c.kind = *first;
    } else if kinds.iter().any(|k| class_family(*k) != class_family(kind)) {
        c.kind = ChartType::Combo;
        for (s, k) in series.iter_mut().zip(&kinds) {
            s.kind = Some(*k);
        }
    }
    c.data_labels = !series.is_empty() && series.iter().all(|s| s.data_labels == Some(true));
    if c.data_labels {
        series.iter_mut().for_each(|s| s.data_labels = None);
    }
    let rows = series.iter().map(|s| s.values.len().max(s.sizes.len())).max().unwrap_or(0);
    c.categories = match cat_range.as_deref().and_then(range) {
        // Cells the table lacks take room too.
        Some(cells) if !budget.take(cells.len()) => vec![],
        Some(cells) => cells.into_iter().map(|(c, r)| text(c, r).unwrap_or_default()).collect(),
        // The table's first column, else numbers.
        None if !matches!(kind, ChartType::Scatter | ChartType::Bubble) => {
            (1..=rows).map(|i| text(0, i).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| i.to_string())).collect()
        }
        None => vec![],
    };
    c.series = series;
    Some(c)
}

/// Chart types that share one ODF class.
fn class_family(k: ChartType) -> Option<&'static str> {
    class(k)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    #[test]
    fn reads_series_laid_out_in_rows() {
        let xml = r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:chart="urn:oasis:names:tc:opendocument:xmlns:chart:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:chart><chart:chart chart:class="chart:bar"><chart:plot-area><chart:axis chart:dimension="x"><chart:categories table:cell-range-address="local-table.$B$1:.$D$1"/></chart:axis><chart:series chart:values-cell-range-address="local-table.$B$2:.$D$2" chart:label-cell-address="local-table.$A$2"/></chart:plot-area><table:table table:name="local-table"><table:table-rows><table:table-row><table:table-cell/><table:table-cell><text:p>Oct</text:p></table:table-cell><table:table-cell><text:p>Nov</text:p></table:table-cell><table:table-cell><text:p>Dec</text:p></table:table-cell></table:table-row><table:table-row><table:table-cell><text:p>Size</text:p></table:table-cell><table:table-cell office:value-type="float" office:value="12"/><table:table-cell office:value-type="float" office:value="14"/><table:table-cell office:value-type="float" office:value="13"/></table:table-row></table:table-rows></table:table></chart:chart></office:chart></office:body></office:document-content>"#;
        let doc = crate::xml::parse(xml.as_bytes()).unwrap();
        let c = super::read(&doc.root, &Default::default()).unwrap();
        assert_eq!(c.categories, ["Oct", "Nov", "Dec"]);
        assert_eq!(c.series[0].values.len(), 3);
        assert_eq!(c.series[0].name, "Size");
    }

    fn reread(c: &super::Chart) -> super::Chart {
        let color = |_: &super::ColorRef| deckcraft_color::Rgba::rgb(9, 9, 9);
        let xml = super::write(c, &|_| deckcraft_color::Rgba::rgb(1, 2, 3), &color, 300.0, 200.0);
        let doc = crate::xml::parse(xml.unwrap().as_bytes()).expect("well-formed");
        super::read(&doc.root, &Default::default()).unwrap()
    }

    #[test]
    fn axes_and_point_fills_survive() {
        use super::*;
        let fill = |r: u8| Fill::solid(ColorRef::rgb(Rgba::rgb(r, 0, 0)));
        let series = |secondary_axis: bool, kind: ChartType| Series {
            name: "S".into(),
            values: vec![Some(1.0), Some(2.0), Some(3.0)],
            kind: Some(kind),
            secondary_axis,
            ..Default::default()
        };
        let mut c = Chart {
            kind: ChartType::Combo,
            categories: vec!["a".into(), "b".into(), "c".into()],
            series: vec![series(false, ChartType::Column), series(true, ChartType::Line)],
            y_hidden: true,
            y_max: Some(5.0),
            y2_min: Some(-1.0),
            y2_max: Some(9.0),
            y2_major: Some(2.0),
            ..Default::default()
        };
        // Out of order, and point 2 twice: its first fill counts.
        c.series[0].point_fills = vec![(2, fill(200)), (0, fill(100)), (2, fill(50))];
        let back = reread(&c);
        assert!(back.y_hidden && !back.y2_hidden);
        assert_eq!((back.y_max, back.y2_min, back.y2_max, back.y2_major), (c.y_max, c.y2_min, c.y2_max, c.y2_major));
        assert_eq!(back.series.iter().map(|s| s.secondary_axis).collect::<Vec<_>>(), [false, true]);
        assert_eq!(back.series[0].point_fills.iter().map(|p| p.0).collect::<Vec<_>>(), [0, 2]);
        c.series.pop();
        c.y2_hidden = true;
        assert!(!reread(&c).y2_hidden, "no secondary axis without a series on it");
    }

    /// A small file whose repeats ask for far more points and text than it holds.
    #[test]
    fn repeats_stay_within_the_table_budget() {
        let points = r#"<chart:data-point chart:style-name="p" chart:repeated="10000"/>"#.repeat(500);
        let series = format!(r#"<chart:series chart:values-cell-range-address="local-table.$A$1:.$A$4">{points}</chart:series>"#).repeat(20);
        let long = "x".repeat(200_000);
        let xml = format!(
            r##"<o:document-content xmlns:o="o" xmlns:chart="c" xmlns:table="t" xmlns:text="x" xmlns:style="s" xmlns:draw="d"><o:automatic-styles><style:style style:name="p"><style:graphic-properties draw:fill-color="#ff0000"/></style:style></o:automatic-styles><o:body><o:chart><chart:chart chart:class="chart:bar"><chart:plot-area>{series}</chart:plot-area><table:table><table:table-row table:number-rows-repeated="100"><table:table-cell table:number-columns-repeated="1000"><text:p>{long}</text:p></table:table-cell></table:table-row></table:table></chart:chart></o:chart></o:body></o:document-content>"##
        );
        let doc = crate::xml::parse(xml.as_bytes()).unwrap();
        let c = super::read(&doc.root, &Default::default()).unwrap();
        assert!(c.series.iter().all(|s| !s.point_fills.is_empty() && s.point_fills.len() <= s.values.len()));
        let grid = super::table_grid(doc.root.find("table").unwrap(), &Default::default());
        assert!(grid.iter().flatten().map(|v| v.1.len()).sum::<usize>() <= 2 * super::MAX_REPEATED_TEXT);
    }

    /// Ranges far longer than the table, named again and again.
    #[test]
    fn ranges_stay_within_the_file_budget() {
        let range = r#""local-table.$A$1:.$A$9999""#;
        let domains = format!("<chart:domain table:cell-range-address={range}/>").repeat(500);
        let series = format!("<chart:series chart:values-cell-range-address={range}>{domains}</chart:series>").repeat(50);
        let xml = format!(
            r#"<o:document-content xmlns:o="o" xmlns:chart="c" xmlns:table="t"><o:body><o:chart><chart:chart chart:class="chart:bubble"><chart:plot-area>{series}</chart:plot-area></chart:chart></o:chart></o:body></o:document-content>"#
        );
        let doc = crate::xml::parse(xml.as_bytes()).unwrap();
        let budget = super::Budget::default();
        // Unread domains cost nothing: one such chart fits, and many don't.
        super::read(&doc.root, &budget).unwrap();
        assert!(!budget.is_cut());
        let charts: Vec<_> = (0..5).map(|_| super::read(&doc.root, &budget).unwrap()).collect();
        assert!(budget.is_cut());
        let points = charts.iter().flat_map(|c| &c.series).map(|s| s.values.len() + s.x_values.len() + s.sizes.len()).sum::<usize>();
        assert!(points <= super::MAX_POINTS);
    }

    fn chart(categories: &str, series: &str, rows: &str) -> crate::xml::Doc {
        let xml = format!(
            r#"<o:document-content xmlns:o="o" xmlns:chart="c" xmlns:table="t" xmlns:text="x"><o:body><o:chart><chart:chart chart:class="chart:bar"><chart:plot-area><chart:axis chart:dimension="x"><chart:categories table:cell-range-address="{categories}"/></chart:axis><chart:series chart:values-cell-range-address="{series}"/></chart:plot-area><table:table>{rows}</table:table></chart:chart></o:chart></o:body></o:document-content>"#
        );
        crate::xml::parse(xml.as_bytes()).unwrap()
    }

    /// Categories cost the same whether or not the table has their cells.
    #[test]
    fn categories_without_cells_are_paid_for() {
        let doc = chart("t.$A$1:.$A$10001", "", "");
        let budget = super::Budget::default();
        let names: usize = (0..300).map(|_| super::read(&doc.root, &budget).unwrap().categories.len()).sum();
        assert!(names <= super::MAX_POINTS && budget.is_cut(), "{names}");
    }

    /// Points past a limit are reported, and empty cells past it are not.
    #[test]
    fn points_past_a_limit_are_reported() {
        let cut = |series: &str, rows: &str| {
            let budget = super::Budget::default();
            super::read(&chart("", series, rows).root, &budget).unwrap();
            budget.is_cut()
        };
        let row = |rows: usize, cols: usize, cell: &str| {
            format!(
                r#"<table:table-row table:number-rows-repeated="{rows}"><table:table-cell table:number-columns-repeated="{cols}">{cell}</table:table-cell></table:table-row>"#
            )
        };
        let one = "<text:p>1</text:p>";
        for (rows, cols) in [(5_000, 1), (1, 5_000)] {
            assert!(cut("t.$A$1:.$A$2", &row(rows, cols, one)), "{rows} by {cols}");
            assert!(!cut("t.$A$1:.$A$2", &row(rows, cols, "")), "{rows} by {cols}, empty");
        }
        let long = "t.$A$1:.$A$20000";
        assert!(cut(long, &row(1_000, 1, one).repeat(12)));
        assert!(!cut(long, &row(1_000, 1, one).repeat(3)));
        let wide = |n: usize| {
            format!(
                "<table:table-row>{}</table:table-row>",
                r#"<table:table-cell table:number-columns-repeated="1000"><text:p>1</text:p></table:table-cell>"#.repeat(n)
            )
        };
        assert!(cut("t.$A$1:.$ZZZ$1", &wide(12)));
        assert!(!cut("t.$A$1:.$ZZZ$1", &wide(3)));
    }
}
