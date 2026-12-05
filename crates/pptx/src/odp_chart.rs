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
    let mut st = Styles::default();
    let text = |size: Option<f64>| size.map(|s| format!("<style:text-properties fo:font-size=\"{s}pt\"/>")).unwrap_or_default();
    let mut plot = String::new();
    if matches!(c.kind, ChartType::StackedColumn | ChartType::StackedBar | ChartType::StackedLine | ChartType::StackedArea) {
        plot.push_str(" chart:stacked=\"true\"");
    }
    if matches!(c.kind, ChartType::PercentColumn | ChartType::PercentBar) {
        plot.push_str(" chart:percentage=\"true\"");
    }
    if matches!(main, ChartType::Bar | ChartType::StackedBar | ChartType::PercentBar) {
        plot.push_str(" chart:vertical=\"true\"");
    }
    if main_class == "bar" {
        let _ = write!(plot, " chart:gap-width=\"{:.0}\" chart:overlap=\"{:.0}\"", c.gap_width, c.overlap);
    }
    let plot_style = st.get(format!("<style:chart-properties chart:series-source=\"columns\"{plot}/>"));
    let mut out = String::new();
    let chart_fill = c.chart_fill.as_ref().and_then(|f| solid(f, color_of));
    let chart_style = st.get(format!(
        "<style:graphic-properties draw:stroke=\"none\" draw:fill=\"{}\"{}/>",
        if chart_fill.is_some() { "solid" } else { "none" },
        chart_fill.map(|c| format!(" draw:fill-color=\"{}\"", hex(c))).unwrap_or_default()
    ));
    let _ = write!(
        out,
        "<chart:chart svg:width=\"{}\" svg:height=\"{}\" xlink:href=\".\" xlink:type=\"simple\" chart:class=\"chart:{main_class}\" chart:style-name=\"{chart_style}\">",
        cm(w),
        cm(h)
    );
    if let Some(t) = c.title.as_deref().filter(|t| !t.is_empty()) {
        let ts = st.get(text(c.title_size));
        let _ = write!(out, "<chart:title chart:style-name=\"{ts}\"><text:p>{}</text:p></chart:title>", esc(t));
    }
    if let Some(l) = &c.legend {
        let ls = st.get(text(c.text_size));
        let _ = write!(out, "<chart:legend chart:legend-position=\"{}\" chart:style-name=\"{ls}\"/>", legend_position(l));
    }
    let _ = write!(out, "<chart:plot-area chart:style-name=\"{plot_style}\" chart:data-source-has-labels=\"both\">");
    let n = c.categories.len().max(c.series.iter().map(|s| s.values.len()).max().unwrap_or(0));
    let pie = matches!(main_class, "circle" | "ring");
    if pie && n > 0 {
        let _ = write!(
            out,
            "<chart:axis chart:dimension=\"x\" chart:name=\"primary-x\"><chart:categories table:cell-range-address=\"{}\"/></chart:axis>",
            range(0, 1, n)
        );
    }
    if !pie {
        let axis =
            |st: &mut Styles, extra: String| st.get(format!("<style:chart-properties chart:display-label=\"true\"{extra}/>{}", text(c.text_size)));
        let xs = axis(&mut st, if c.cat_reversed { " chart:reverse-direction=\"true\"".into() } else { String::new() });
        let _ = write!(out, "<chart:axis chart:dimension=\"x\" chart:name=\"primary-x\" chart:style-name=\"{xs}\">");
        if let Some(t) = c.axis_titles.0.as_deref().filter(|t| !t.is_empty()) {
            let _ = write!(out, "<chart:title><text:p>{}</text:p></chart:title>", esc(t));
        }
        if !matches!(main_class, "scatter" | "bubble") && n > 0 {
            let _ = write!(out, "<chart:categories table:cell-range-address=\"{}\"/>", range(0, 1, n));
        }
        out.push_str("</chart:axis>");
        let mut y = String::new();
        if let Some(v) = c.y_min.filter(|v| v.is_finite()) {
            let _ = write!(y, " chart:minimum=\"{v}\"");
        }
        if let Some(v) = c.y_max.filter(|v| v.is_finite()) {
            let _ = write!(y, " chart:maximum=\"{v}\"");
        }
        if let Some(v) = c.y_major.filter(|v| v.is_finite() && *v > 0.0) {
            let _ = write!(y, " chart:interval-major=\"{v}\"");
        }
        if c.y_log_base.is_some() {
            y.push_str(" chart:logarithmic=\"true\"");
        }
        if c.y_hidden {
            y.push_str(" chart:display-label=\"false\"");
        }
        let ys = axis(&mut st, y);
        let _ = write!(out, "<chart:axis chart:dimension=\"y\" chart:name=\"primary-y\" chart:style-name=\"{ys}\">");
        if let Some(t) = c.axis_titles.1.as_deref().filter(|t| !t.is_empty()) {
            let _ = write!(out, "<chart:title><text:p>{}</text:p></chart:title>", esc(t));
        }
        if c.gridlines {
            out.push_str("<chart:grid chart:class=\"major\"/>");
        }
        if c.minor_gridlines {
            out.push_str("<chart:grid chart:class=\"minor\"/>");
        }
        out.push_str("</chart:axis>");
    }
    // Table columns: categories, then each series' own.
    let order = if c.kind == ChartType::Stock { stock_order(c.series.len()) } else { (0..c.series.len()).collect() };
    let mut next = 1;
    let mut cols: Vec<(usize, &Series, (usize, Option<usize>, Option<usize>))> = Vec::new();
    for &i in &order {
        let Some(s) = c.series.get(i) else { continue };
        let k = class(c.series_kind(s)).unwrap_or(main_class);
        cols.push((i, s, columns(k, &mut next)));
    }
    for (i, s, (vcol, xcol, scol)) in &cols {
        let kind = c.series_kind(s);
        let k = class(kind).unwrap_or(main_class);
        let color = match s.fill.as_ref().and_then(|f| solid(f, color_of)) {
            Some(col) => col,
            None => colors(*i),
        };
        let line = s.line.as_ref().and_then(|l| l.fill.as_ref().and_then(|f| solid(f, color_of))).unwrap_or(color);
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
        let ss = st.get(format!(
            "<style:chart-properties{props}/><style:graphic-properties draw:fill=\"solid\" draw:fill-color=\"{}\" svg:stroke-color=\"{}\"/>",
            hex(color),
            hex(line)
        ));
        let attached = if c.on_secondary(s) { "secondary-y" } else { "primary-y" };
        // A doughnut's rings are pie series.
        let k = if k == "ring" { "circle" } else { k };
        let _ = write!(
            out,
            "<chart:series chart:style-name=\"{ss}\" chart:values-cell-range-address=\"{}\" chart:label-cell-address=\"local-table.${}$1\" chart:class=\"chart:{k}\" chart:attached-axis=\"{attached}\">",
            range(*vcol, 1, n.max(1)),
            col(*vcol)
        );
        match k {
            "bubble" => {
                if let (Some(x), Some(y)) = (xcol, scol) {
                    // The y values, then the x values.
                    let _ = write!(
                        out,
                        "<chart:domain table:cell-range-address=\"{}\"/><chart:domain table:cell-range-address=\"{}\"/>",
                        range(*y, 1, n.max(1)),
                        range(*x, 1, n.max(1))
                    );
                }
            }
            "scatter" => {
                if let Some(x) = xcol {
                    let _ = write!(out, "<chart:domain table:cell-range-address=\"{}\"/>", range(*x, 1, n.max(1)));
                }
            }
            _ => {}
        }
        if pie || c.vary_colors && cols.len() == 1 {
            for p in 0..n {
                let f = s.point_fills.iter().find(|(at, _)| *at == p).and_then(|(_, f)| solid(f, color_of)).unwrap_or_else(|| colors(p));
                let ps = st.get(format!("<style:graphic-properties draw:fill=\"solid\" draw:fill-color=\"{}\"/>", hex(f)));
                let _ = write!(out, "<chart:data-point chart:style-name=\"{ps}\"/>");
            }
        } else {
            let mut p = 0;
            for (at, f) in s.point_fills.iter().filter(|(at, _)| *at < n) {
                let Some(f) = solid(f, color_of) else { continue };
                if *at > p {
                    let _ = write!(out, "<chart:data-point chart:repeated=\"{}\"/>", at - p);
                }
                let ps = st.get(format!("<style:graphic-properties draw:fill=\"solid\" draw:fill-color=\"{}\"/>", hex(f)));
                let _ = write!(out, "<chart:data-point chart:style-name=\"{ps}\"/>");
                p = at + 1;
            }
        }
        out.push_str("</chart:series>");
    }
    if c.kind == ChartType::Stock {
        out.push_str("<chart:stock-gain-marker/><chart:stock-loss-marker/><chart:stock-range-line/>");
    }
    if let Some(f) = c.plot_fill.as_ref().and_then(|f| solid(f, color_of)) {
        let ws = st.get(format!("<style:graphic-properties draw:fill=\"solid\" draw:fill-color=\"{}\"/>", hex(f)));
        let _ = write!(out, "<chart:wall chart:style-name=\"{ws}\"/>");
    } else {
        let ws = st.get("<style:graphic-properties draw:stroke=\"none\" draw:fill=\"none\"/>".into());
        let _ = write!(out, "<chart:wall chart:style-name=\"{ws}\"/>");
    }
    out.push_str("</chart:plot-area>");
    // The data, one row per category.
    let width = next;
    let mut grid = vec![vec![String::from("<table:table-cell/>"); width]; n + 1];
    for (i, cat) in c.categories.iter().enumerate().take(n) {
        if let Some(row) = grid.get_mut(i + 1) {
            row[0] = text_cell(cat);
        }
    }
    for (_, s, (vcol, xcol, scol)) in &cols {
        grid[0][*vcol] = text_cell(&s.name);
        for r in 0..n {
            let row = &mut grid[r + 1];
            // Bubbles without sizes are all one size.
            let size = if s.sizes.is_empty() { Some(1.0) } else { s.sizes.get(r).copied().flatten() };
            row[*vcol] = number(if scol.is_some() { size } else { s.values.get(r).copied().flatten() });
            if let Some(x) = xcol {
                row[*x] = number(s.x_values.get(r).copied().flatten());
            }
            if let Some(y) = scol {
                row[*y] = number(s.values.get(r).copied().flatten());
            }
        }
    }
    out.push_str("<table:table table:name=\"local-table\"><table:table-header-columns><table:table-column/></table:table-header-columns>");
    let _ = write!(
        out,
        "<table:table-columns><table:table-column table:number-columns-repeated=\"{}\"/></table:table-columns>",
        width.saturating_sub(1).max(1)
    );
    for (r, row) in grid.iter().enumerate() {
        if r == 0 {
            out.push_str("<table:table-header-rows>");
        } else if r == 1 {
            out.push_str("<table:table-rows>");
        }
        out.push_str("<table:table-row>");
        for cell in row {
            out.push_str(cell);
        }
        out.push_str("</table:table-row>");
        if r == 0 {
            out.push_str("</table:table-header-rows>");
        }
    }
    if grid.len() > 1 {
        out.push_str("</table:table-rows>");
    }
    out.push_str("</table:table></chart:chart>");
    Some(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><office:document-content xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" xmlns:chart=\"urn:oasis:names:tc:opendocument:xmlns:chart:1.0\" office:version=\"1.3\"><office:automatic-styles>{}</office:automatic-styles><office:body><office:chart>{out}</office:chart></office:body></office:document-content>",
        st.xml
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

/// A `local-table` range `.$B$2:.$B$4` as (column, first row, last row), 0-based.
fn parse_range(r: &str) -> Option<(usize, usize, usize)> {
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
    let (_, r1) = cell(&b)?;
    Some((c0, r0, r1.max(r0)))
}

/// A cell's number and text.
fn cell_value(c: &El) -> (Option<f64>, String) {
    let v = c.attr("office:value").or(c.attr("value")).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite());
    let t = c.children_named("p").map(|p| p.text()).collect::<Vec<_>>().join(" ");
    (v.or_else(|| t.trim().parse::<f64>().ok().filter(|v| v.is_finite())), t)
}

type Grid = Vec<Vec<(Option<f64>, String)>>;

/// The local table as rows of cells, repeats expanded (up to [`MAX_CELLS`]).
fn table_grid(t: &El) -> Grid {
    let mut rows = Vec::new();
    let mut cells = 0usize;
    grid_rows(t, &mut rows, &mut cells, 0);
    rows
}

fn grid_rows(el: &El, rows: &mut Grid, cells: &mut usize, depth: usize) {
    if depth > 4 {
        return;
    }
    for c in el.elements() {
        match c.local() {
            "table-header-rows" | "table-rows" | "table-row-group" => grid_rows(c, rows, cells, depth + 1),
            "table-row" => {
                let reps = c.attr("number-rows-repeated").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 1000);
                let mut row = Vec::new();
                for cell in c.elements().filter(|e| e.is("table-cell") || e.is("covered-table-cell")) {
                    let n = cell.attr("number-columns-repeated").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 1000);
                    let v = cell_value(cell);
                    for _ in 0..n {
                        *cells += 1;
                        if *cells > MAX_CELLS {
                            return;
                        }
                        row.push(v.clone());
                    }
                }
                for _ in 0..reps {
                    *cells += row.len();
                    if *cells > MAX_CELLS {
                        return;
                    }
                    rows.push(row.clone());
                }
            }
            _ => {}
        }
    }
}

/// Read a chart object's `content.xml` (`doc`).
pub fn read(doc: &El) -> Option<Chart> {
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
    let grid = chart.child("table").map(table_grid).unwrap_or_default();
    let cell = |c: usize, r: usize| grid.get(r).and_then(|row| row.get(c));
    let values = |r: &str| -> Vec<Option<f64>> {
        parse_range(r).map(|(c, r0, r1)| (r0..=r1.min(r0 + 10_000)).map(|r| cell(c, r).and_then(|v| v.0)).collect()).unwrap_or_default()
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
        match axis.attr("dimension") {
            Some("x") => {
                c.axis_titles.0 = title;
                cat_range = axis.child("categories").and_then(|k| k.attr("cell-range-address")).map(str::to_string);
                c.cat_reversed = prop(axis, "reverse-direction").as_deref() == Some("true");
            }
            Some("y") if axis.attr("name") != Some("secondary-y") => {
                c.axis_titles.1 = title;
                c.gridlines = axis.children_named("grid").any(|g| g.attr("class") != Some("minor"));
                c.minor_gridlines = axis.children_named("grid").any(|g| g.attr("class") == Some("minor"));
                let num = |k: &str| prop(axis, k).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite());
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
    for s in plot.iter().flat_map(|p| p.children_named("series")).take(255) {
        let own = s.attr("class").map(|k| k.rsplit(':').next().unwrap_or(k).to_string()).unwrap_or_else(|| class.to_string());
        let own = if class == "ring" && own == "circle" { "ring".to_string() } else { own };
        let vals = s.attr("values-cell-range-address").map(values).unwrap_or_default();
        let domains: Vec<Vec<Option<f64>>> = s
            .children_named("domain")
            .filter_map(|d| d.attr("cell-range-address"))
            .map(values)
            // An empty column: the points are numbered.
            .map(|v| if v.iter().all(Option::is_none) { vec![] } else { v })
            .collect();
        let name = s.attr("label-cell-address").and_then(parse_range).and_then(|(c, r, _)| cell(c, r)).map(|v| v.1.clone()).unwrap_or_default();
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
            let reps = dp.attr("repeated").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 10_000);
            if let Some(col) = prop(dp, "fill-color").and_then(|v| Rgba::from_hex(v.trim_start_matches('#'))) {
                for k in 0..reps {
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
    c.categories = match cat_range.as_deref().and_then(parse_range) {
        Some((col, r0, r1)) => (r0..=r1.min(r0 + 10_000)).map(|r| cell(col, r).map(|v| v.1.clone()).unwrap_or_default()).collect(),
        // The table's first column, else numbers.
        None if !matches!(kind, ChartType::Scatter | ChartType::Bubble) => {
            (1..=rows).map(|i| cell(0, i).map(|v| v.1.clone()).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| i.to_string())).collect()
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
