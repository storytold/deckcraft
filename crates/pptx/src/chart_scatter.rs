//! Scatter charts' lines, markers and horizontal value axis (#2829): the group's
//! `c:scatterStyle`, each series' `c:marker` (a `c:symbol` of `none`, its `c:size`) and the
//! horizontal `c:valAx` bounds, major unit and number format. The shared chart reader
//! (`craft_drawingml::chart`) reads a `none` symbol as no symbol and treats the horizontal value
//! axis as the category axis, so these are read here from the chart part's raw XML on import,
//! as `apply_series_dlbls_delete` reads `c:delete`, and written back into the chart part on
//! export, where the shared writer puts `lineMarker`, no marker size and no bounds.

use craft_xml::{El, Local, Node};
use deckcraft_model::chart::{Chart, ChartType, ScatterStyle};

/// A `val` attribute as a finite number.
fn num(e: Option<&El>) -> Option<f64> {
    e.and_then(|e| e.attr_local("val")).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite())
}

/// The element `local` with the chart namespace prefix `like` uses (`c:` in PowerPoint's files).
fn qn(like: &El, local: &str) -> String {
    let p = like.prefix();
    if p.is_empty() { local.to_string() } else { format!("{p}:{local}") }
}

/// Where the horizontal value axis of the scatter group `g` sits among `pa`'s children: among
/// the axes the group's `c:axId`s name, the one at the bottom or top (`c:axPos`), else the one
/// the first id names; else any value axis at the bottom or top.
fn x_axis_index(pa: &El, g: &El) -> Option<usize> {
    fn id_of(a: &El) -> Option<&str> {
        a.child(Local("axId")).and_then(|c| c.attr_local("val"))
    }
    let ids: Vec<&str> = g.children(Local("axId")).filter_map(|a| a.attr_local("val")).collect();
    let horizontal = |a: &El| matches!(a.child(Local("axPos")).and_then(|p| p.attr_local("val")), Some("b" | "t"));
    let axes: Vec<(usize, &El)> = pa
        .children
        .iter()
        .enumerate()
        .filter_map(|(i, n)| match n {
            Node::El(e) if e.is(Local("valAx")) => Some((i, e)),
            _ => None,
        })
        .collect();
    let listed = |(_, a): &&(usize, &El)| id_of(a).is_some_and(|id| ids.contains(&id));
    axes.iter()
        .filter(listed)
        .find(|(_, a)| horizontal(a))
        .or_else(|| ids.first().and_then(|id| axes.iter().find(|(_, a)| id_of(a) == Some(id))))
        .or_else(|| axes.iter().find(|(_, a)| horizontal(a)))
        .map(|(i, _)| *i)
}

/// What a horizontal value axis fixes: bounds, major unit and its own number format.
#[derive(Default, PartialEq)]
struct AxisFacts {
    min: Option<f64>,
    max: Option<f64>,
    major: Option<f64>,
    format: Option<String>,
}

fn axis_facts(ax: &El) -> AxisFacts {
    let sc = ax.child(Local("scaling"));
    AxisFacts {
        min: num(sc.and_then(|s| s.child(Local("min")))),
        max: num(sc.and_then(|s| s.child(Local("max")))),
        major: num(ax.child(Local("majorUnit"))).filter(|v| *v > 0.0),
        format: ax
            .child(Local("numFmt"))
            .filter(|n| n.attr_local("sourceLinked") != Some("1"))
            .and_then(|n| n.attr_local("formatCode"))
            .filter(|f| !f.is_empty() && *f != "General")
            .map(str::to_string),
    }
}

/// Read a scatter chart's style, its series' markers and its horizontal axis out of the chart
/// part's XML into `c` (series in file order, as `apply_series_dlbls_delete` pairs them).
pub(crate) fn apply_scatter(raw: &str, c: &mut Chart) {
    if c.kind != ChartType::Scatter {
        return;
    }
    let Ok(root) = craft_drawingml::xmlx::parse(raw.as_bytes()) else {
        return;
    };
    let Some(pa) = root.path(&[Local("chart"), Local("plotArea")]) else {
        return;
    };
    let Some(g) = pa.child(Local("scatterChart")) else {
        return;
    };
    // The schema's default when the element is missing.
    c.scatter_style =
        g.child(Local("scatterStyle")).and_then(|s| s.attr_local("val")).and_then(ScatterStyle::parse).unwrap_or(ScatterStyle::LineMarker);
    let sers = pa.elements().flat_map(|g| g.children(Local("ser")).map(move |s| (g, s)));
    for ((group, ser), dst) in sers.zip(&mut c.series) {
        if !group.is(Local("scatterChart")) {
            continue;
        }
        let marker = ser.child(Local("marker"));
        if marker.and_then(|m| m.child(Local("symbol"))).and_then(|s| s.attr_local("val")) == Some("none") {
            dst.marker = Some("none".into());
        }
        dst.marker_size = num(marker.and_then(|m| m.child(Local("size")))).filter(|v| *v > 0.0);
    }
    if let Some(ax) = x_axis_index(pa, g).and_then(|i| pa.children.get(i)).and_then(|n| match n {
        Node::El(e) => Some(e),
        _ => None,
    }) {
        let f = axis_facts(ax);
        c.x_min = f.min;
        c.x_max = f.max;
        c.x_major = f.major;
        c.x_format = f.format;
    }
}

// ---------------------------------------------------------------------------------------------
// Export

/// Does the chart carry scatter settings the shared writer does not write (so its part needs
/// patching)?
pub(crate) fn needs_patch(c: &Chart) -> bool {
    c.kind == ChartType::Scatter
        && !c.verbatim
        && (c.scatter_style != ScatterStyle::LineMarker
            || c.x_min.is_some()
            || c.x_max.is_some()
            || c.x_major.is_some()
            || c.x_format.is_some()
            || c.series.iter().any(|s| s.marker_size.is_some()))
}

/// The schema's child order of `c:valAx` (CT_ValAx), `c:scaling`, a scatter series and `c:marker`.
const AXIS_ORDER: &[&str] = &[
    "axId",
    "scaling",
    "delete",
    "axPos",
    "majorGridlines",
    "minorGridlines",
    "title",
    "numFmt",
    "majorTickMark",
    "minorTickMark",
    "tickLblPos",
    "spPr",
    "txPr",
    "crossAx",
    "crosses",
    "crossesAt",
    "crossBetween",
    "majorUnit",
    "minorUnit",
    "dispUnits",
    "extLst",
];
const SCALING_ORDER: &[&str] = &["logBase", "orientation", "max", "min", "extLst"];
const SERIES_ORDER: &[&str] = &["idx", "order", "tx", "spPr", "marker", "dPt", "dLbls", "trendline", "errBars", "xVal", "yVal", "smooth", "extLst"];
const MARKER_ORDER: &[&str] = &["symbol", "size", "spPr", "extLst"];

/// Put `new` among `el`'s children: in place of the child of the same name, else where `order`
/// (the schema's sequence) places it, so PowerPoint opens the part without repair.
fn put(el: &mut El, new: El, order: &[&str]) {
    let local = new.local().to_string();
    if let Some(slot) = el.children.iter_mut().find(|n| matches!(n, Node::El(e) if e.is(Local(local.as_str())))) {
        *slot = Node::El(new);
        return;
    }
    let rank = |n: &str| order.iter().position(|o| *o == n).unwrap_or(usize::MAX);
    let mine = rank(&local);
    match el.children.iter().position(|n| matches!(n, Node::El(e) if rank(e.local()) > mine)) {
        Some(i) => el.children.insert(i, Node::El(new)),
        None => el.children.push(Node::El(new)),
    }
}

/// Drop every child element named `local`; whether there was one.
fn remove(el: &mut El, local: &str) -> bool {
    let before = el.children.len();
    el.children.retain(|n| !matches!(n, Node::El(e) if e.is(Local(local))));
    el.children.len() != before
}

/// Set child `local`'s `val` to `value` (removed when `None`); whether the part changed.
fn set_val(el: &mut El, local: &str, value: Option<f64>, order: &[&str]) -> bool {
    match value.filter(|v| v.is_finite()) {
        Some(v) => {
            if num(el.child(Local(local))) == Some(v) {
                return false;
            }
            let new = El::new(qn(el, local)).with_attr("val", v);
            put(el, new, order);
            true
        }
        None => remove(el, local),
    }
}

/// The series' `c:marker/c:size`, when the model gives one.
fn set_marker_size(ser: &mut El, size: Option<f64>) -> bool {
    let Some(size) = size.filter(|v| v.is_finite() && *v > 0.0) else {
        return false;
    };
    if ser.child(Local("marker")).is_none() {
        let m = El::new(qn(ser, "marker"));
        put(ser, m, SERIES_ORDER);
    }
    let Some(m) = ser.child_mut(Local("marker")) else {
        return false;
    };
    set_val(m, "size", Some(size), MARKER_ORDER)
}

/// The horizontal value axis' bounds, major unit and number format from `c`.
fn patch_axis(ax: &mut El, c: &Chart) -> bool {
    let mut changed = false;
    if ax.child(Local("scaling")).is_none() {
        let sc = El::new(qn(ax, "scaling"));
        put(ax, sc, AXIS_ORDER);
    }
    if let Some(sc) = ax.child_mut(Local("scaling")) {
        changed |= set_val(sc, "max", c.x_max, SCALING_ORDER);
        changed |= set_val(sc, "min", c.x_min, SCALING_ORDER);
    }
    changed |= set_val(ax, "majorUnit", c.x_major.filter(|v| *v > 0.0), AXIS_ORDER);
    if let Some(f) = c.x_format.as_deref().filter(|f| !f.is_empty()) {
        let same = ax.child(Local("numFmt")).is_some_and(|n| n.attr_local("formatCode") == Some(f) && n.attr_local("sourceLinked") != Some("1"));
        if !same {
            let new = El::new(qn(ax, "numFmt")).with_attr("formatCode", f).with_attr("sourceLinked", 0);
            put(ax, new, AXIS_ORDER);
            changed = true;
        }
    }
    changed
}

/// Rewrite the scatter settings of the chart part `xml` from `c`; `None` when the part isn't a
/// chart or nothing changed.
pub(crate) fn patch_chart_part(xml: &[u8], c: &Chart) -> Option<Vec<u8>> {
    let mut root = craft_drawingml::xmlx::parse(xml).ok()?;
    if !root.is(Local("chartSpace")) {
        return None;
    }
    let pa = root.child_mut(Local("chart"))?.child_mut(Local("plotArea"))?;
    let ax_at = pa.child(Local("scatterChart")).and_then(|g| x_axis_index(pa, g));
    let mut changed = false;
    let mut series = c.series.iter();
    for g in pa.elements_mut() {
        let scatter = g.is(Local("scatterChart"));
        if scatter {
            let want = c.scatter_style.as_str();
            let name = qn(g, "scatterStyle");
            match g.child_mut(Local("scatterStyle")) {
                Some(st) => {
                    if st.attr_local("val") != Some(want) {
                        st.set_attr("val", want);
                        changed = true;
                    }
                }
                None => {
                    g.children.insert(0, Node::El(El::new(name).with_attr("val", want)));
                    changed = true;
                }
            }
        }
        for ser in g.elements_mut().filter(|e| e.is(Local("ser"))) {
            let Some(s) = series.next() else { break };
            if scatter {
                changed |= set_marker_size(ser, s.marker_size);
            }
        }
    }
    if let Some(Node::El(ax)) = ax_at.and_then(|i| pa.children.get_mut(i)) {
        changed |= patch_axis(ax, c);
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

    const NS: &str = r#"xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart""#;

    /// New axis children land where the schema's sequence puts them: `c:max` before `c:min`
    /// inside `c:scaling`, `c:majorUnit` after `c:crossBetween`, `c:numFmt` before the tick
    /// marks. PowerPoint repairs a part that orders them otherwise.
    #[test]
    fn patched_axis_children_keep_the_schemas_order() {
        let xml = format!(
            r#"<c:chartSpace {NS}><c:chart><c:plotArea><c:scatterChart><c:scatterStyle val="lineMarker"/><c:axId val="1"/><c:axId val="2"/></c:scatterChart><c:valAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:axPos val="b"/><c:majorTickMark val="out"/><c:crossAx val="2"/><c:crossBetween val="midCat"/></c:valAx><c:valAx><c:axId val="2"/><c:axPos val="l"/></c:valAx></c:plotArea></c:chart></c:chartSpace>"#
        );
        let c = Chart {
            kind: ChartType::Scatter,
            x_min: Some(250.0),
            x_max: Some(550.0),
            x_major: Some(50.0),
            x_format: Some("0.0".into()),
            ..Default::default()
        };
        let out = String::from_utf8(patch_chart_part(xml.as_bytes(), &c).expect("patched")).expect("utf8");
        let at = |s: &str| out.find(s).unwrap_or_else(|| panic!("{s} in {out}"));
        assert!(at(r#"<c:orientation val="minMax"/>"#) < at(r#"<c:max val="550"/>"#) && at(r#"<c:max val="550"/>"#) < at(r#"<c:min val="250"/>"#));
        assert!(at(r#"<c:crossBetween val="midCat"/>"#) < at(r#"<c:majorUnit val="50"/>"#));
        assert!(at(r#"<c:axPos val="b"/>"#) < at(r#"<c:numFmt formatCode="0.0" sourceLinked="0"/>"#) && at("<c:numFmt") < at("<c:majorTickMark"));
        assert!(out.contains(r#"<c:scatterStyle val="marker"/>"#), "the model's style replaces the writer's: {out}");
        // The vertical axis is left alone.
        assert_eq!(out.matches("<c:min ").count(), 1);
        // A part that already says so is kept as it was.
        assert!(patch_chart_part(out.as_bytes(), &c).is_none());
    }
}
