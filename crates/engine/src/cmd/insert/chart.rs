use super::{
    Chart, ChartType, Result, RunKind, Session, Shape, ShapeKind, Value, Xfrm, add_shape, bad, bool_param, color_value, edit_shapes, json,
    rect_param, str_param,
};

pub fn chart_type(name: &str) -> ChartType {
    match name.to_ascii_lowercase().replace(['-', '_', ' '], "").as_str() {
        "bar" | "clusteredbar" => ChartType::Bar,
        "stackedbar" => ChartType::StackedBar,
        "percentbar" => ChartType::PercentBar,
        "line" => ChartType::Line,
        "linemarkers" | "linewithmarkers" => ChartType::LineMarkers,
        "stackedline" => ChartType::StackedLine,
        "area" => ChartType::Area,
        "stackedarea" => ChartType::StackedArea,
        "pie" => ChartType::Pie,
        "doughnut" | "donut" => ChartType::Doughnut,
        "scatter" | "xy" => ChartType::Scatter,
        "bubble" => ChartType::Bubble,
        "radar" => ChartType::Radar,
        "filledradar" => ChartType::FilledRadar,
        "stackedcolumn" => ChartType::StackedColumn,
        "percentcolumn" => ChartType::PercentColumn,
        "waterfall" => ChartType::Waterfall,
        "funnel" => ChartType::Funnel,
        "histogram" => ChartType::Histogram,
        "pareto" => ChartType::Pareto,
        "treemap" => ChartType::Treemap,
        "sunburst" => ChartType::Sunburst,
        "boxwhisker" | "box" => ChartType::BoxWhisker,
        "stock" => ChartType::Stock,
        "surface" => ChartType::Surface,
        "regionmap" => ChartType::RegionMap,
        "combo" => ChartType::Combo,
        _ => ChartType::Column,
    }
}

pub(super) fn chart(s: &mut Session, p: &Value) -> Result<Value> {
    let kind = chart_type(str_param(p, "type").unwrap_or("column"));
    let mut c = Chart::sample(kind);
    if let Some(cats) = p.get("categories").and_then(Value::as_array) {
        c.categories = cats.iter().map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).collect();
    }
    if let Some(series) = p.get("series").and_then(Value::as_array) {
        c.series = series
            .iter()
            .map(|sv| deckcraft_model::chart::Series {
                name: sv.get("name").and_then(Value::as_str).unwrap_or("Series").to_string(),
                values: sv.get("values").and_then(Value::as_array).map(|a| a.iter().map(Value::as_f64).collect()).unwrap_or_default(),
                ..Default::default()
            })
            .collect();
    }
    if let Some(t) = p.get("title") {
        c.title = t.as_str().map(String::from);
    }
    let size = s.doc()?.doc.slide_size;
    let rect = rect_param(p, "rect").unwrap_or(Xfrm::new(size.width * 0.15, size.height * 0.15, size.width * 0.7, size.height * 0.7));
    let id = add_shape(s, "insert.chart", Shape { xfrm: Some(rect), kind: ShapeKind::Chart(Box::new(c)), ..Default::default() }, true)?;
    Ok(json!({"id": id}))
}

#[allow(dead_code)]
fn _kinds() -> RunKind {
    RunKind::Text
}

fn with_chart(s: &mut Session, p: &Value, cmd: &str, f: impl Fn(&mut Chart) -> Result<()>) -> Result<Value> {
    edit_shapes(s, p, cmd, |sh| match &mut sh.kind {
        ShapeKind::Chart(c) => f(c),
        _ => Err(bad(cmd, "not a chart")),
    })
}

pub(super) fn chart_type_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let k = chart_type(str_param(p, "type").unwrap_or("column"));
    with_chart(s, p, "chart.type", |c| {
        c.set_type(k);
        Ok(())
    })
}

pub(super) fn chart_data(s: &mut Session, p: &Value) -> Result<Value> {
    let cats: Option<Vec<String>> = p
        .get("categories")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).collect());
    let series: Option<Vec<deckcraft_model::chart::Series>> = p.get("series").and_then(Value::as_array).map(|a| {
        a.iter()
            .map(|sv| deckcraft_model::chart::Series {
                name: sv.get("name").and_then(Value::as_str).unwrap_or("Series").to_string(),
                values: sv.get("values").and_then(Value::as_array).map(|v| v.iter().map(Value::as_f64).collect()).unwrap_or_default(),
                ..Default::default()
            })
            .collect()
    });
    let levels: Option<Vec<Vec<String>>> = p.get("levels").and_then(Value::as_array).map(|a| {
        a.iter()
            .take(deckcraft_model::chart::MAX_LEVELS)
            .map(|l| {
                l.as_array().map(|v| v.iter().map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).collect()).unwrap_or_default()
            })
            .collect()
    });
    with_chart(s, p, "chart.data", |c| {
        if let Some(cs) = &cats {
            c.categories = cs.clone();
        }
        if let Some(l) = &levels {
            c.category_levels = l.clone();
        }
        if let Some(se) = &series {
            // Keep series formatting by position.
            let old = std::mem::take(&mut c.series);
            c.series = se
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    let mut x = old.get(i).cloned().unwrap_or_default();
                    x.name = n.name.clone();
                    x.values = n.values.clone();
                    x
                })
                .collect();
        }
        c.raw = None;
        Ok(())
    })
}

fn apply_bin_options(c: &mut deckcraft_model::chart::Chart, bin_count: Option<Option<u32>>, bin_size: Option<Option<f64>>) {
    if let Some(n) = bin_count {
        c.bin_count = n;
        if n.is_some() {
            c.bin_size = None;
        }
    }
    if let Some(w) = bin_size {
        c.bin_size = w;
        if w.is_some() {
            c.bin_count = None;
        }
    }
}

fn apply_subtotals_and_bars(c: &mut deckcraft_model::chart::Chart, p: &Value, subtotals: Option<&[usize]>) {
    if let Some(t) = subtotals {
        let n = c.series.first().map_or(0, |s| s.values.len());
        let mut t: Vec<usize> = t.iter().copied().filter(|i| *i < n).collect();
        t.sort_unstable();
        t.dedup();
        c.subtotals = t;
    }
    if let Some(b) = p.get("upDownBars").and_then(Value::as_bool) {
        c.up_down_bars = b;
        c.raw = None;
    }
    if let Some(q) = p.get("quartiles").and_then(Value::as_str) {
        c.inclusive_quartiles = q.eq_ignore_ascii_case("inclusive");
        c.raw = None;
    }
}

pub(super) fn chart_options(s: &mut Session, p: &Value) -> Result<Value> {
    // Histogram bins: a count or a width (setting one clears the other; null for automatic).
    let bin_count = p.get("binCount").map(|v| v.as_u64().map(|n| n.clamp(1, deckcraft_model::chart::MAX_BINS as u64) as u32));
    let bin_size = p.get("binSize").map(|v| v.as_f64().filter(|w| w.is_finite() && *w > 0.0));
    if p.get("binSize").is_some_and(|v| !v.is_null()) && bin_size.flatten().is_none() {
        return Err(bad("chart.options", "binSize must be a positive number"));
    }
    // Waterfall total points.
    let subtotals: Option<Vec<usize>> =
        p.get("subtotals").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(|i| i as usize).collect());
    // Colour of the chart's text (title, axes, legend, data labels); null goes back to PowerPoint's
    // default (tx1 at lumMod 65 % / lumOff 35 %).
    let text_color = match p.get("textColor") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => {
            Some(Some(color_value(v).ok_or_else(|| bad("chart.options", "`textColor` is a colour: #RRGGBB, accent1…accent6, tx1…, or null"))?))
        }
    };
    with_chart(s, p, "chart.options", |c| {
        if let Some(t) = &text_color {
            c.text_color = t.clone();
            c.legend_entries.iter_mut().for_each(|e| e.color = None);
        }
        apply_bin_options(c, bin_count, bin_size);
        apply_subtotals_and_bars(c, p, subtotals.as_deref());
        if bin_count.is_some() || bin_size.is_some() || subtotals.is_some() {
            c.raw = None;
        }
        if let Some(t) = p.get("title") {
            c.title = t.as_str().map(String::from);
        }
        if let Some(l) = p.get("legend") {
            c.legend = l.as_str().map(String::from);
        }
        if let Some(v) = bool_param(p, "dataLabels") {
            c.data_labels = v;
            // A series' own setting would otherwise keep overriding the chart-wide switch.
            for series in &mut c.series {
                series.data_labels = None;
            }
        }
        if let Some(v) = bool_param(p, "gridlines") {
            c.gridlines = v;
        }
        if let Some(v) = str_param(p, "palette") {
            c.palette = v.to_string();
        }
        c.raw = None;
        Ok(())
    })
}

/// Write a chart's type, whole data grid and/or exact option values in one edit: the shared
/// replica path. A type step changes the chart type through [`Chart::set_type`], which explicitly
/// resets the options the new type cannot carry (histogram bins, waterfall subtotals, treemap/
/// sunburst category levels, box-and-whisker quartiles, stock up/down bars, combo series kinds)
/// and clears `raw`. A data step sets categories, outer levels and each series' name/values while
/// keeping the series' formatting by position (the same rule as `chart.data`); an options step
/// writes every exposed option field as it stands, including the per-series data labels and
/// legend entries the ordinary `chart.options` command clears as side effects. All clear `raw`
/// like the ordinary commands, so an edited chart is rebuilt rather than saved as an unchanged
/// sidecar. An unknown type, an unknown key, a non-finite or zero bin size, an empty/oversized bin
/// count, an exceeded point/level cap, an out-of-range subtotal or a mismatched series label list
/// are refused before the document moves.
pub(super) fn chart_exact(s: &mut Session, p: &Value) -> Result<Value> {
    use deckcraft_model::chart::{ChartDataValue, ChartOptionsValue, MAX_BINS, MAX_CHART_POINTS, MAX_LEVELS};

    let kind = match p.get("type") {
        None => None,
        Some(value) => Some(serde_json::from_value::<ChartType>(value.clone()).map_err(|e| bad("chart.exact", format!("invalid `type`: {e}")))?),
    };
    let data = match p.get("data") {
        None => None,
        Some(value) => Some(serde_json::from_value::<ChartDataValue>(value.clone()).map_err(|e| bad("chart.exact", format!("invalid `data`: {e}")))?),
    };
    let options = match p.get("options") {
        None => None,
        Some(value) => {
            Some(serde_json::from_value::<ChartOptionsValue>(value.clone()).map_err(|e| bad("chart.exact", format!("invalid `options`: {e}")))?)
        }
    };
    if kind.is_none() && data.is_none() && options.is_none() {
        return Err(bad("chart.exact", "give `type`, `data` or `options`"));
    }
    if let Some(data) = &data {
        if data.levels.len() > MAX_LEVELS {
            return Err(bad("chart.exact", format!("{} category levels exceed the cap of {MAX_LEVELS}", data.levels.len())));
        }
        let points = data.categories.len().saturating_add(data.series.iter().map(|s| s.values.len()).sum::<usize>());
        if points > MAX_CHART_POINTS {
            return Err(bad("chart.exact", format!("{points} chart data points exceed the cap of {MAX_CHART_POINTS}")));
        }
    }
    if let Some(options) = &options {
        if let Some(count) = options.bin_count
            && (count == 0 || count as usize > MAX_BINS)
        {
            return Err(bad("chart.exact", format!("`binCount` must be between 1 and {MAX_BINS}")));
        }
        if let Some(size) = options.bin_size
            && (!size.is_finite() || size <= 0.0)
        {
            return Err(bad("chart.exact", "`binSize` must be a positive finite number"));
        }
    }
    with_chart(s, p, "chart.exact", |c| {
        if let Some(kind) = kind {
            c.set_type(kind);
        }
        if let Some(data) = &data {
            let old = std::mem::take(&mut c.series);
            c.categories = data.categories.clone();
            c.category_levels = data.levels.clone();
            c.series = data
                .series
                .iter()
                .enumerate()
                .map(|(index, series)| {
                    // Keep the series' own formatting (fill, line, trendlines, data labels…)
                    // at the same position, as `chart.data` does.
                    let mut target = old.get(index).cloned().unwrap_or_default();
                    target.name = series.name.clone();
                    target.values = series.values.clone();
                    target
                })
                .collect();
            c.raw = None;
        }
        if let Some(options) = &options {
            let points = c.series.first().map_or(0, |series| series.values.len());
            if options.subtotals.iter().any(|at| *at >= points) {
                return Err(bad("chart.exact", format!("a subtotal point is outside the chart's {points} points")));
            }
            if let Some(labels) = &options.series_data_labels
                && labels.len() != c.series.len()
            {
                return Err(bad("chart.exact", "`seriesDataLabels` must name one value per series"));
            }
            c.title = options.title.clone();
            c.legend = options.legend.clone();
            c.data_labels = options.data_labels;
            c.gridlines = options.gridlines;
            c.palette = options.palette.clone();
            c.bin_count = options.bin_count;
            c.bin_size = options.bin_size;
            c.subtotals = options.subtotals.clone();
            c.inclusive_quartiles = options.inclusive_quartiles;
            c.up_down_bars = options.up_down_bars;
            c.text_color = options.text_color.clone();
            if let Some(labels) = &options.series_data_labels {
                for (series, label) in c.series.iter_mut().zip(labels) {
                    series.data_labels = *label;
                }
            }
            if let Some(entries) = &options.legend_entries {
                c.legend_entries.clone_from(entries);
            }
            c.raw = None;
        }
        Ok(())
    })
}
