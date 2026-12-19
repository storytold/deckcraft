//! Pie chart data labels beyond `c:showVal` (#1366): what a series' `c:dLbls` asks for
//! (category name, percentage, series name, separator, text style, leader lines), each point's
//! own `c:dLbl` (text as typed, delete, style, manual offset), and the chart-level `c:dLbls` a
//! pie group carries after its series. The shared chart reader (`craft_drawingml::chart`) reads
//! `c:showVal` only, so these are read here from the chart part's raw XML on import, as
//! `apply_series_dlbls_delete` reads `c:delete`, and written back into the chart part on export.

use craft_xml::{El, Local, Node, value};
use deckcraft_model::chart::{Chart, ChartType, DataLabels, PointLabel, Series};
use deckcraft_model::style::ColorRef;

use crate::convert::{color_ref_from, color_ref_to};

/// The plot groups whose labels are read and written here.
fn pie_group(g: &El) -> bool {
    matches!(g.local(), "pieChart" | "pie3DChart" | "doughnutChart" | "ofPieChart")
}

/// A show flag (`c:showCatName`…): `true` when present without `val`, as in the schema's default.
fn flag(d: Option<&El>, name: &str) -> Option<bool> {
    d.and_then(|d| d.child(Local(name))).map(|v| v.attr_local("val").and_then(value::to_bool).unwrap_or(true))
}

/// Size (points), weight and colour of the first `a:defRPr` or `a:rPr` under `e` that sets each.
fn text_props(e: Option<&El>) -> (Option<f64>, Option<bool>, Option<ColorRef>) {
    fn rec(e: &El, depth: usize, out: &mut (Option<f64>, Option<bool>, Option<ColorRef>)) {
        if depth > 8 {
            return;
        }
        for c in e.elements() {
            if c.is(Local("defRPr")) || c.is(Local("rPr")) {
                if out.0.is_none() {
                    out.0 = c
                        .attr_local("sz")
                        .and_then(|v| v.parse::<f64>().ok())
                        .filter(|v| v.is_finite() && *v > 0.0)
                        .map(|v| (v / 100.0).clamp(1.0, 400.0));
                }
                if out.1.is_none() {
                    out.1 = c.attr_local("b").and_then(value::to_bool);
                }
                if out.2.is_none() {
                    out.2 = c.child(Local("solidFill")).and_then(craft_drawingml::read::color).map(color_ref_from);
                }
            }
            rec(c, depth + 1, out);
        }
    }
    let mut out = (None, None, None);
    if let Some(e) = e {
        rec(e, 0, &mut out);
    }
    out
}

/// The text of a label's `c:tx/c:rich` as typed: paragraphs on their own lines, `a:br` a line
/// break, and the line breaks inside `a:t` kept.
fn rich_text(tx: &El) -> Option<String> {
    let rich = tx.child(Local("rich"))?;
    let paras: Vec<String> = rich
        .children(Local("p"))
        .map(|p| {
            let mut s = String::new();
            for e in p.elements() {
                match e.local() {
                    "r" | "fld" => s.push_str(&e.children(Local("t")).map(|t| t.deep_text()).collect::<String>()),
                    "br" => s.push('\n'),
                    _ => {}
                }
            }
            s
        })
        .collect();
    Some(paras.join("\n").replace("\r\n", "\n").replace('\r', "\n"))
}

/// One `c:dLbl`.
fn point_label(d: &El) -> Option<PointLabel> {
    let idx = d.child(Local("idx")).and_then(|i| i.attr_local("val")).and_then(|v| v.trim().parse::<usize>().ok())?;
    let delete = flag(Some(d), "delete").unwrap_or(false);
    let tx = d.child(Local("tx"));
    let text = tx.and_then(rich_text);
    let (size, bold, color) = match text_props(tx) {
        (None, None, None) => text_props(d.child(Local("txPr"))),
        own => own,
    };
    let frac = |n: &str| {
        d.path(&[Local("layout"), Local("manualLayout"), Local(n)])
            .and_then(|v| v.attr_local("val"))
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
    };
    let offset = match (frac("x"), frac("y")) {
        (None, None) => None,
        (x, y) => Some((x.unwrap_or(0.0).clamp(-1.0, 1.0), y.unwrap_or(0.0).clamp(-1.0, 1.0))),
    };
    let position = d.child(Local("dLblPos")).and_then(|p| p.attr_local("val")).map(str::to_string);
    Some(PointLabel { idx, delete, text, size, bold, color, offset, position })
}

/// The series' labels from its own `c:dLbls` (its show flags, separator, number format, place
/// and text style), falling back to the group's `c:dLbls` for the parts the series gives none of;
/// `None` when neither says anything beyond `c:showVal`.
fn series_labels(ser: &El, group: &El) -> Option<DataLabels> {
    let own = ser.child(Local("dLbls"));
    let grp = group.child(Local("dLbls"));
    own.or(grp)?;
    // A series' own `c:dLbls` sets every flag (an absent one is false); a series without one
    // takes the group's.
    let flags = if own.is_some() { own } else { grp };
    let text_of = |name: &str| own.and_then(|d| d.child(Local(name))).or_else(|| grp.and_then(|d| d.child(Local(name))));
    let num_fmt =
        text_of("numFmt").filter(|n| n.attr_local("sourceLinked") != Some("1")).and_then(|n| n.attr_local("formatCode")).map(str::to_string);
    let (size, bold, color) = match text_props(own.and_then(|d| d.child(Local("txPr")))) {
        (None, None, None) => text_props(grp.and_then(|d| d.child(Local("txPr")))),
        v => v,
    };
    let labels = DataLabels {
        series_name: flag(flags, "showSerName").unwrap_or(false),
        category_name: flag(flags, "showCatName").unwrap_or(false),
        percent: flag(flags, "showPercent").unwrap_or(false),
        separator: text_of("separator").map(|s| s.deep_text()).filter(|s| !s.is_empty()),
        percent_format: num_fmt.filter(|f| !f.is_empty()),
        position: text_of("dLblPos").and_then(|p| p.attr_local("val")).map(str::to_string),
        leader_lines: flag(own, "showLeaderLines").or_else(|| flag(grp, "showLeaderLines")).unwrap_or(false),
        size,
        bold,
        color,
        points: own.into_iter().flat_map(|d| d.children(Local("dLbl"))).take(10_000).filter_map(point_label).collect(),
    };
    (labels != DataLabels::default()).then_some(labels)
}

/// Read each pie series' labels out of the chart part's XML into `series` (in file order, as
/// `apply_series_dlbls_delete` pairs them).
pub(crate) fn apply_pie_labels(raw: &str, series: &mut [Series]) {
    let Ok(root) = craft_drawingml::xmlx::parse(raw.as_bytes()) else {
        return;
    };
    let Some(pa) = root.path(&[Local("chart"), Local("plotArea")]) else {
        return;
    };
    let sers = pa.elements().flat_map(|g| g.children(Local("ser")).map(move |s| (g, s)));
    for ((group, ser_el), dst) in sers.zip(series) {
        if pie_group(group) {
            dst.labels = series_labels(ser_el, group);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Export

/// Does the chart carry labels the shared writer does not write (so its part needs patching)?
pub(crate) fn needs_patch(c: &Chart) -> bool {
    matches!(c.kind, ChartType::Pie | ChartType::Doughnut) && c.series.iter().any(|s| s.labels.is_some())
}

fn run_props(w: &mut craft_xml::Writer, name: &str, size: Option<f64>, bold: Option<bool>, color: Option<&ColorRef>) {
    let mut t = w.tag(name);
    if let Some(sz) = size.filter(|v| v.is_finite() && *v > 0.0) {
        t = t.attr("sz", (sz * 100.0).round().clamp(100.0, 40_000.0) as u32);
    }
    if let Some(b) = bold {
        t = t.attr("b", u8::from(b));
    }
    match color {
        Some(c) => {
            t.open();
            craft_drawingml::write::solid(w, &color_ref_to(c));
            w.close();
        }
        None => t.empty(),
    }
}

/// `c:txPr` with the labels' size, weight and colour, when any is set.
fn tx_pr(w: &mut craft_xml::Writer, size: Option<f64>, bold: Option<bool>, color: Option<&ColorRef>) {
    if size.is_none() && bold.is_none() && color.is_none() {
        return;
    }
    w.open("c:txPr", &[]);
    w.empty("a:bodyPr", &[]);
    w.empty("a:lstStyle", &[]);
    w.open("a:p", &[]);
    w.open("a:pPr", &[]);
    run_props(w, "a:defRPr", size, bold, color);
    w.close();
    w.tag("a:endParaRPr").attr("lang", "en-US").empty();
    w.close();
    w.close();
}

fn show_flags(w: &mut craft_xml::Writer, show_val: bool, d: &DataLabels) {
    for (n, v) in [
        ("c:showLegendKey", false),
        ("c:showVal", show_val),
        ("c:showCatName", d.category_name),
        ("c:showSerName", d.series_name),
        ("c:showPercent", d.percent),
        ("c:showBubbleSize", false),
    ] {
        w.tag(n).attr("val", u8::from(v)).empty();
    }
}

/// The `c:dLbls` element of a series with labels `d`.
fn dlbls_xml(d: &DataLabels, show_val: bool) -> Option<El> {
    let mut w = craft_xml::Writer::new();
    w.open("c:dLbls", &[]);
    for p in d.points.iter().take(10_000) {
        w.open("c:dLbl", &[]);
        w.tag("c:idx").attr("val", p.idx).empty();
        if p.delete {
            w.tag("c:delete").attr("val", 1).empty();
            w.close();
            continue;
        }
        if let Some((x, y)) = p.offset {
            w.open("c:layout", &[]);
            w.open("c:manualLayout", &[]);
            w.tag("c:x").attr("val", x).empty();
            w.tag("c:y").attr("val", y).empty();
            w.close();
            w.close();
        }
        if let Some(text) = &p.text {
            w.open("c:tx", &[]);
            w.open("c:rich", &[]);
            w.empty("a:bodyPr", &[]);
            w.empty("a:lstStyle", &[]);
            w.open("a:p", &[]);
            w.open("a:r", &[]);
            run_props(&mut w, "a:rPr", p.size, p.bold, p.color.as_ref());
            w.tag("a:t").text(text);
            w.close();
            w.close();
            w.close();
            w.close();
        } else {
            tx_pr(&mut w, p.size, p.bold, p.color.as_ref());
        }
        if let Some(pos) = p.position.as_deref().filter(|p| p.chars().all(|c| c.is_ascii_alphanumeric())) {
            w.tag("c:dLblPos").attr("val", pos).empty();
        }
        show_flags(&mut w, show_val, d);
        w.close();
    }
    if let Some(f) = &d.percent_format {
        w.tag("c:numFmt").attr("formatCode", f).attr("sourceLinked", 0).empty();
    }
    tx_pr(&mut w, d.size, d.bold, d.color.as_ref());
    if let Some(pos) = d.position.as_deref().filter(|p| p.chars().all(|c| c.is_ascii_alphanumeric())) {
        w.tag("c:dLblPos").attr("val", pos).empty();
    }
    show_flags(&mut w, show_val, d);
    if let Some(sep) = &d.separator {
        w.tag("c:separator").text(sep);
    }
    w.tag("c:showLeaderLines").attr("val", u8::from(d.leader_lines)).empty();
    w.close();
    craft_drawingml::xmlx::parse(w.finish().as_bytes()).ok()
}

/// Rewrite each pie series' `c:dLbls` in the chart part `xml` from `c`'s labels; `None` when
/// the part isn't a chart or nothing changed.
pub(crate) fn patch_chart_part(xml: &[u8], c: &Chart) -> Option<Vec<u8>> {
    let mut root = craft_drawingml::xmlx::parse(xml).ok()?;
    if !root.is(Local("chartSpace")) {
        return None;
    }
    let pa = root.child_mut(Local("chart"))?.child_mut(Local("plotArea"))?;
    let mut series = c.series.iter();
    let mut changed = false;
    for g in pa.elements_mut() {
        let pie = pie_group(g);
        // The group's own labels, for the fallback the series take when they have none.
        let group_dlbls = g.child(Local("dLbls")).cloned().map(|d| El::new("x").with_child(d)).unwrap_or_else(|| El::new("x"));
        for ser in g.elements_mut().filter(|e| e.is(Local("ser"))) {
            let Some(s) = series.next() else { break };
            let Some(d) = s.labels.as_ref().filter(|_| pie) else { continue };
            if series_labels(ser, &group_dlbls).as_ref() == Some(d) {
                // The part already says so: the original, kept as it was read.
                continue;
            }
            // `c:showVal` as the shared writer put it (the series' own setting, else the chart's).
            let show_val = flag(ser.child(Local("dLbls")), "showVal").unwrap_or_else(|| c.series_data_labels(s));
            let Some(new) = dlbls_xml(d, show_val) else { continue };
            let at = ser.children.iter().position(|n| matches!(n, Node::El(e) if e.is(Local("dLbls"))));
            match at {
                Some(i) => ser.children[i] = Node::El(new),
                None => {
                    // Before what follows the labels in a series (ECMA-376 CT_PieSer, CT_BarSer).
                    let after = ser.children.iter().position(|n| {
                        matches!(n, Node::El(e) if matches!(e.local(), "trendline" | "errBars" | "cat" | "val" | "xVal" | "yVal" | "bubbleSize" | "extLst"))
                    });
                    match after {
                        Some(i) => ser.children.insert(i, Node::El(new)),
                        None => ser.children.push(Node::El(new)),
                    }
                }
            }
            changed = true;
        }
    }
    if !changed {
        return None;
    }
    let mut w = craft_xml::Writer::document();
    w.raw(&root.to_xml());
    Some(w.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str =
        r#"xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;

    #[test]
    fn a_labels_own_rich_text_keeps_its_line_breaks() {
        let xml = format!(
            r#"<c:dLbl {NS}><c:idx val="2"/><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:rPr b="1"/><a:t>Manage&#10;2%</a:t></a:r></a:p><a:p><a:r><a:t>x</a:t></a:r><a:br/><a:r><a:t>y</a:t></a:r></a:p></c:rich></c:tx></c:dLbl>"#
        );
        let el = craft_drawingml::xmlx::parse(xml.as_bytes()).unwrap();
        let p = point_label(&el).unwrap();
        assert_eq!(p.text.as_deref(), Some("Manage\n2%\nx\ny"));
        assert_eq!(p.bold, Some(true), "the run's weight is the label's");
    }

    #[test]
    fn a_series_without_its_own_labels_takes_the_groups() {
        let xml = format!(
            r#"<c:pieChart {NS}><c:ser><c:idx val="0"/></c:ser><c:dLbls><c:showVal val="0"/><c:showCatName val="1"/><c:showPercent/><c:separator>; </c:separator></c:dLbls></c:pieChart>"#
        );
        let g = craft_drawingml::xmlx::parse(xml.as_bytes()).unwrap();
        let d = series_labels(g.child(Local("ser")).unwrap(), &g).unwrap();
        assert!(d.category_name && d.percent && !d.series_name);
        assert_eq!(d.separator.as_deref(), Some("; "));
    }
}
