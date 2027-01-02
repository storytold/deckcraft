//! SmartArt: a diagram's outline (the Text Pane) and the shapes generated from it.
//!
//! A SmartArt graphic is a group whose `diagram` holds its layout and its nodes (text + outline
//! level). Every edit changes the nodes and regenerates the group's children inside the group's
//! child rectangle, so the diagram keeps its size and place. Text typed straight into a diagram
//! shape is read back into the nodes before each regeneration. Links, language and proofing set on
//! part of a node's text live on its runs, not in the outline: a regeneration puts them back on
//! the same node's text (see `marks`).

use deckcraft_color::SchemeSlot;
use deckcraft_geom::Xfrm;
use deckcraft_model::style::{Gradient, GradientShape, GradientStop, Shadow};
use deckcraft_model::text::{Align, AutoFit, Paragraph, TextBody};
use deckcraft_model::{
    ColorRef, ColorTransform, Diagram, DiagramNode, Effects, Fill, Geom, Line, NodeMarks, Presentation, Shape, ShapeId, ShapeKind, ShapeStyle,
};
use serde_json::{Value, json};

use super::{
    CommandSpec, NO_ID_SPACE, NOTHING_SELECTED, bad, bool_or, cmd, current_shapes, has_doc, has_selection, shape_of, str_param, targets, xfrm_of,
};
use crate::{EngineError, Result, Session};

mod diagrams;
mod edit;
mod layout;
mod marks;
mod nodes;
mod paint;

use edit::{
    add_node, change_colors, change_layout, change_style, demote, from_text, nodes, promote, remove_node, set_nodes, set_picture, to_shapes, to_text,
};
pub use edit::{insert, selected};
pub use nodes::{add, demote_node, nodes_from_lines, normalize, promote_node, remove};
pub use paint::{BRICK_CAMERA, is_3d, layout};
#[cfg(test)]
use paint::{MIN_SCALE, accent, layout_items, shade};

/// Deepest outline level the Text Pane allows.
pub const MAX_LEVEL: u8 = 8;
/// Most top-level shapes a layout draws.
const MAX_SHAPES: usize = 40;

/// DeckCraft's layouts, with the names PowerPoint's gallery gives them.
pub const LAYOUTS: [(&str, &str); 45] = [
    ("list", "Vertical Bullet List"),
    ("blockList", "Basic Block List"),
    ("hBulletList", "Horizontal Bullet List"),
    ("process", "Basic Process"),
    ("chevron", "Basic Chevron Process"),
    ("verticalProcess", "Vertical Process"),
    ("stepUp", "Step Up Process"),
    ("cycle", "Basic Cycle"),
    ("blockCycle", "Block Cycle"),
    ("radial", "Basic Radial"),
    ("hierarchy", "Hierarchy"),
    ("pyramid", "Basic Pyramid"),
    ("invertedPyramid", "Inverted Pyramid"),
    ("matrix", "Basic Matrix"),
    ("titledMatrix", "Titled Matrix"),
    ("pictureList", "Vertical Picture List"),
    ("pictureCaption", "Picture Caption List"),
    ("pictureProcess", "Picture Accent Process"),
    ("pictureHList", "Horizontal Picture List"),
    ("timeline", "Basic Timeline"),
    ("venn", "Basic Venn"),
    ("target", "Basic Target"),
    ("textCycle", "Text Cycle"),
    ("continuousCycle", "Continuous Cycle"),
    ("horizontalHierarchy", "Horizontal Hierarchy"),
    ("gridMatrix", "Grid Matrix"),
    ("gear", "Gear"),
    ("funnel", "Funnel"),
    ("segmentedCycle", "Segmented Cycle"),
    ("multidirectionalCycle", "Multidirectional Cycle"),
    ("orgChart", "Organization Chart"),
    ("halfCircleOrgChart", "Half Circle Organization Chart"),
    ("cycleMatrix", "Cycle Matrix"),
    ("segmentedPyramid", "Segmented Pyramid"),
    ("pie", "Basic Pie"),
    ("nameTitleOrgChart", "Name and Title Organization Chart"),
    ("verticalBoxList", "Vertical Box List"),
    ("trapezoidList", "Trapezoid List"),
    ("tableList", "Table List"),
    ("accentProcess", "Accent Process"),
    ("continuousBlockProcess", "Continuous Block Process"),
    ("bendingProcess", "Basic Bending Process"),
    ("linearVenn", "Linear Venn"),
    ("stackedVenn", "Stacked Venn"),
    ("nestedTarget", "Nested Target"),
];
/// SmartArt Styles.
pub const STYLES: [(&str, &str); 9] = [
    ("flat", "Simple Fill"),
    ("subtle", "Subtle Effect"),
    ("intense", "Intense Effect"),
    ("outline", "White Outline"),
    ("polished", "Polished"),
    ("inset", "Inset"),
    ("cartoon", "Cartoon"),
    ("powder", "Powder"),
    ("brick", "Brick Scene"),
];
/// Change Colors.
pub const COLORS: [(&str, &str); 17] = [
    ("colorful", "Colorful"),
    ("range23", "Colorful Range - Accent Colors 2 to 3"),
    ("range34", "Colorful Range - Accent Colors 3 to 4"),
    ("range45", "Colorful Range - Accent Colors 4 to 5"),
    ("range56", "Colorful Range - Accent Colors 5 to 6"),
    ("accent1", "Accent 1"),
    ("accent2", "Accent 2"),
    ("accent3", "Accent 3"),
    ("accent4", "Accent 4"),
    ("accent5", "Accent 5"),
    ("accent6", "Accent 6"),
    ("accent1Grad", "Gradient Range - Accent 1"),
    ("accent2Grad", "Gradient Range - Accent 2"),
    ("accent3Grad", "Gradient Range - Accent 3"),
    ("accent4Grad", "Gradient Range - Accent 4"),
    ("accent5Grad", "Gradient Range - Accent 5"),
    ("accent6Grad", "Gradient Range - Accent 6"),
];

/// The gallery category a layout is shown under in Convert to SmartArt and Change Layout.
pub fn category(kind: &str) -> &'static str {
    match kind {
        "pictureList" | "pictureCaption" | "pictureProcess" | "pictureHList" => "picture",
        "process"
        | "chevron"
        | "verticalProcess"
        | "stepUp"
        | "timeline"
        | "gear"
        | "funnel"
        | "accentProcess"
        | "continuousBlockProcess"
        | "bendingProcess" => "process",
        "cycle" | "blockCycle" | "textCycle" | "continuousCycle" | "segmentedCycle" | "multidirectionalCycle" | "pie" => "cycle",
        "hierarchy" | "horizontalHierarchy" | "orgChart" | "halfCircleOrgChart" | "nameTitleOrgChart" => "hierarchy",
        "radial" | "venn" | "target" | "linearVenn" | "stackedVenn" | "nestedTarget" => "relationship",
        "matrix" | "titledMatrix" | "gridMatrix" | "cycleMatrix" => "matrix",
        "pyramid" | "invertedPyramid" | "segmentedPyramid" => "pyramid",
        _ => "list",
    }
}

/// A layout's gallery picture: the graphic drawn with sample nodes (or `nodes`) in a 320 × 200 pt
/// group at the origin, in the style and colours given, with no text in the samples.
pub fn preview(kind: &str, style: &str, colors: &str, nodes: Option<&[DiagramNode]>) -> Shape {
    let sample = |levels: &[u8]| -> Vec<DiagramNode> { levels.iter().map(|l| DiagramNode { level: *l, ..Default::default() }).collect() };
    let nodes = match nodes {
        Some(n) if !n.is_empty() => n.to_vec(),
        _ => match category(kind) {
            "hierarchy" => sample(&[0, 1, 2, 2, 1]),
            "matrix" => sample(&[0, 0, 0, 0, 0]),
            "list" if kind != "blockList" && kind != "tableList" => sample(&[0, 1, 0, 1, 0, 1]),
            _ => sample(&[0, 0, 0, 0]),
        },
    };
    let d = Diagram { kind: kind.into(), nodes, style: style.into(), colors: colors.into(), ..Default::default() };
    let area = Xfrm::new(0.0, 0.0, 320.0, 200.0);
    let mut children = layout(&d, area);
    for (k, c) in children.iter_mut().enumerate() {
        c.id = ShapeId(10_000 + k as u32);
    }
    Shape {
        id: ShapeId(9_999),
        name: "Diagram preview".into(),
        xfrm: Some(area),
        kind: ShapeKind::Group { children, child: area },
        ..Default::default()
    }
}

pub fn is_kind(k: &str) -> bool {
    LAYOUTS.iter().any(|(id, _)| *id == k)
}

// Session::execute_unguarded defers explicit ids to the handlers only for selection errors.
fn selected_diagram(s: &Session) -> std::result::Result<Diagram, String> {
    has_doc(s)?;
    s.active().and_then(selected).map(|(_, diagram)| diagram).ok_or_else(|| NOTHING_SELECTED.into())
}

fn has_diagram(s: &Session) -> std::result::Result<(), String> {
    selected_diagram(s).map(|_| ())
}

fn has_diagram_node(s: &Session) -> std::result::Result<(), String> {
    selected_diagram(s).and_then(|diagram| if diagram.nodes.is_empty() { Err(NOTHING_SELECTED.into()) } else { Ok(()) })
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "smartArt.nodes",
            "Text Pane",
            ["Diagram Design", "Create Graphic"],
            None,
            "{id?} → {id, kind, nodes: [{text, level}]} (id: the Diagram group or one of its shapes; default the selection)",
            has_diagram,
            nodes
        ),
        cmd!(
            "smartArt.setNodes",
            "Edit Diagram Text",
            ["Diagram Design", "Create Graphic"],
            None,
            "{id?, nodes?: [{text, level}], lines?: [string] (leading tabs set the level), index?, text?, title?} (index + text edits one node; title: its Name and Title box)",
            has_diagram,
            set_nodes
        ),
        cmd!(
            "smartArt.addNode",
            "Add Shape",
            ["Diagram Design", "Create Graphic"],
            None,
            "{id?, index?, position?: after|before|below|above|assistant, text?} → {index} (default: after the last node)",
            has_diagram,
            add_node
        ),
        cmd!(
            "smartArt.removeNode",
            "Remove Shape",
            ["Diagram Design", "Create Graphic"],
            None,
            "{id?, index} (its sub-points move up one level)",
            has_diagram,
            remove_node
        ),
        cmd!("smartArt.promote", "Promote", ["Diagram Design", "Create Graphic"], None, "{id?, index}", has_diagram_node, promote),
        cmd!("smartArt.demote", "Demote", ["Diagram Design", "Create Graphic"], None, "{id?, index}", has_diagram_node, demote),
        cmd!(
            "smartArt.layout",
            "Change Layout",
            ["Diagram Design", "Layouts"],
            None,
            "{id?, kind: list|blockList|hBulletList|process|chevron|verticalProcess|stepUp|cycle|blockCycle|radial|hierarchy|pyramid|invertedPyramid|matrix|titledMatrix|pictureList|pictureCaption|pictureProcess|pictureHList|timeline|venn|target|textCycle|continuousCycle|horizontalHierarchy|gridMatrix|gear|funnel|segmentedCycle|multidirectionalCycle|orgChart|halfCircleOrgChart|cycleMatrix|segmentedPyramid|pie|nameTitleOrgChart|verticalBoxList|trapezoidList|tableList|accentProcess|continuousBlockProcess|bendingProcess|linearVenn|stackedVenn|nestedTarget} → {id, ids: the regenerated shapes}",
            has_diagram,
            change_layout
        ),
        cmd!(
            "smartArt.fromText",
            "Convert to Diagram",
            ["Home", "Paragraph"],
            None,
            "{id?, kind?} → {id} (a text box or placeholder becomes a Diagram graphic in its place: one node per paragraph, indent levels kept)",
            has_selection,
            from_text
        ),
        cmd!(
            "smartArt.toText",
            "Convert to Text",
            ["Diagram Design", "Reset"],
            None,
            "{id?} → {id} (the graphic becomes a text box of its outline, bulleted by level)",
            has_diagram,
            to_text
        ),
        cmd!(
            "smartArt.toShapes",
            "Convert to Shapes",
            ["Diagram Design", "Reset"],
            None,
            "{id?} (the graphic becomes a plain group of its shapes; the outline is dropped)",
            has_diagram,
            to_shapes
        ),
        cmd!(
            "smartArt.picture",
            "Insert Picture in Diagram",
            ["Diagram Design", "Create Graphic"],
            None,
            "{id?, index, data?: base64 | path?: string | reset?: bool} (the node's picture placeholder in picture layouts)",
            has_diagram,
            set_picture
        ),
        cmd!(
            "smartArt.style",
            "Diagram Styles",
            ["Diagram Design", "Diagram Styles"],
            None,
            "{id?, style: flat|subtle|intense|outline|polished|inset|cartoon|powder|brick} → {id, ids: the regenerated shapes}",
            has_diagram,
            change_style
        ),
        cmd!(
            "smartArt.colors",
            "Change Colors",
            ["Diagram Design", "Diagram Styles"],
            None,
            "{id?, colors: colorful|range23|range34|range45|range56|accent1|…|accent6|accent1Grad|…|accent6Grad} → {id, ids: the regenerated shapes}",
            has_diagram,
            change_colors
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lv(n: &[DiagramNode]) -> Vec<u8> {
        n.iter().map(|x| x.level).collect()
    }
    fn mk(levels: &[u8]) -> Vec<DiagramNode> {
        levels
            .iter()
            .enumerate()
            .map(|(i, l)| DiagramNode { text: format!("n{i}"), level: *l, picture: None, assistant: false, ..Default::default() })
            .collect()
    }

    #[test]
    fn command_eligibility_follows_the_selected_diagram_and_its_nodes() -> Result<()> {
        let edits = [
            "smartArt.nodes",
            "smartArt.setNodes",
            "smartArt.addNode",
            "smartArt.removeNode",
            "smartArt.layout",
            "smartArt.toText",
            "smartArt.toShapes",
            "smartArt.picture",
            "smartArt.style",
            "smartArt.colors",
        ];
        let node_edits = ["smartArt.promote", "smartArt.demote"];
        let enabled = |s: &Session, id: &str| crate::find_command(id).is_some_and(|spec| spec.info(s).enabled);
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"}))?;
        assert!(edits.iter().chain(&node_edits).all(|id| !enabled(&s, id)));
        assert!(enabled(&s, "insert.smartArt"));

        s.execute("insert.textBox", &json!({"text": "Plan\nBuild"}))?;
        assert!(edits.iter().chain(&node_edits).all(|id| !enabled(&s, id)));
        assert!(enabled(&s, "smartArt.fromText"));
        let graphic = s.execute("smartArt.fromText", &json!({"kind": "process"}))?["id"].clone();
        assert!(edits.iter().chain(&node_edits).all(|id| enabled(&s, id)));

        let child = s
            .doc()?
            .selected_shapes()
            .into_iter()
            .find_map(|shape| match &shape.kind {
                ShapeKind::Group { children, .. } => children.first().map(|child| child.id.0),
                _ => None,
            })
            .ok_or_else(|| EngineError::Other("diagram has no child".into()))?;
        s.execute("selection.select", &json!({"id": child}))?;
        assert!(edits.iter().chain(&node_edits).all(|id| enabled(&s, id)));
        assert_eq!(s.execute("smartArt.nodes", &json!({}))?["id"], graphic);

        s.execute("smartArt.setNodes", &json!({"nodes": []}))?;
        assert!(edits.iter().all(|id| enabled(&s, id)));
        assert!(node_edits.iter().all(|id| !enabled(&s, id)));
        assert!(s.execute("smartArt.promote", &json!({"index": 0})).is_err());
        assert!(s.execute("smartArt.demote", &json!({"index": 0})).is_err());
        s.execute("selection.select", &json!({"id": graphic, "toggle": true}))?;
        assert!(edits.iter().chain(&node_edits).all(|id| !enabled(&s, id)));
        assert_eq!(s.execute("smartArt.nodes", &json!({"id": graphic}))?["id"], graphic);
        assert!(s.execute("smartArt.promote", &json!({"id": graphic, "index": 0})).is_err());
        assert!(s.execute("smartArt.demote", &json!({"id": graphic, "index": 0})).is_err());
        s.execute("smartArt.addNode", &json!({"id": graphic, "index": null, "text": "Ship"}))?;
        assert!(node_edits.iter().all(|id| enabled(&s, id)));

        let text = s.execute("insert.textBox", &json!({"text": "Notes"}))?["id"].clone();
        assert!(edits.iter().chain(&node_edits).all(|id| !enabled(&s, id)));
        assert!(s.execute("smartArt.style", &json!({"id": text, "style": "outline"})).is_err());
        s.execute("smartArt.style", &json!({"id": graphic, "style": "outline"}))?;
        assert!(selected(s.doc()?).is_some_and(|(_, diagram)| diagram.style == "outline"));
        assert!(s.execute("smartArt.promote", &json!({"id": graphic, "index": 100})).is_err());
        s.execute("selection.select", &json!({"id": graphic, "toggle": true}))?;
        assert!(edits.iter().chain(&node_edits).all(|id| !enabled(&s, id)));
        s.execute("smartArt.nodes", &json!({"id": graphic}))?;
        assert!(enabled(&s, "insert.smartArt"));
        s.execute("insert.smartArt", &json!({"kind": "cycle", "items": ["A", "B"]}))?;
        assert!(edits.iter().chain(&node_edits).all(|id| enabled(&s, id)));
        Ok(())
    }

    #[test]
    fn regenerating_keeps_links_and_languages_on_node_text() -> Result<()> {
        use deckcraft_model::text::{Hyperlink, Run};
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"}))?;
        let id = s.execute("insert.smartArt", &json!({"kind": "process", "items": ["Read the guide", "Plan"]}))?["id"].as_u64();
        let gid = ShapeId(id.and_then(|v| u32::try_from(v).ok()).ok_or_else(|| EngineError::Other("no id".into()))?);
        let link: Hyperlink = serde_json::from_value(json!({"action": {"kind": "url", "url": "https://example.com/guide"}}))
            .map_err(|e| EngineError::Other(e.to_string()))?;
        // Part of the first node's text gets a link and a language, as typed on the slide.
        s.edit(|doc, sel| {
            let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| EngineError::Other("no slide".into()))?;
            let g = deckcraft_model::find_shape_mut(shapes, gid).ok_or_else(|| EngineError::Other("no graphic".into()))?;
            let ShapeKind::Group { children, .. } = &mut g.kind else { return Err(EngineError::Other("not a group".into())) };
            let p = children.iter_mut().filter_map(|c| c.text.as_mut()).flat_map(|b| &mut b.paragraphs).find(|p| p.text() == "Read the guide");
            let p = p.ok_or_else(|| EngineError::Other("no node text".into()))?;
            let base = p.runs[0].clone();
            let mut marked = Run { text: "the guide".into(), ..base.clone() };
            marked.props.link = Some(link.clone());
            marked.props.lang = Some("en-GB".into());
            p.runs = vec![Run { text: "Read ".into(), ..base }, marked];
            Ok(())
        })?;
        s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
        s.execute("smartArt.addNode", &json!({"id": gid.0, "index": null, "text": "Ship"}))?;
        let g = shape_of(&s, gid)?;
        let paragraphs: Vec<Paragraph> = g.children().iter().filter_map(|c| c.text.as_ref()).flat_map(|b| b.paragraphs.clone()).collect();
        let first = paragraphs.iter().find(|p| p.text() == "Read the guide").ok_or_else(|| EngineError::Other("node text lost".into()))?;
        let marked: Vec<_> = first.runs.iter().filter(|r| r.props.link.is_some()).collect();
        assert_eq!(marked.len(), 1);
        assert_eq!(marked[0].text, "the guide");
        assert_eq!(marked[0].props.link.as_ref(), Some(&link));
        assert_eq!(marked[0].props.lang.as_deref(), Some("en-GB"));
        // The layout still sizes every part, and the other nodes stay plain.
        assert!(first.runs.iter().all(|r| r.props.size.is_some()));
        assert!(
            paragraphs
                .iter()
                .filter(|p| p.text() != "Read the guide")
                .all(|p| p.runs.iter().all(|r| r.props.link.is_none() && r.props.lang.is_none()))
        );
        Ok(())
    }

    /// A new slide with a graphic of `kind` showing `items`.
    fn graphic(kind: &str, items: &[&str]) -> Result<(Session, ShapeId)> {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"}))?;
        let id = s.execute("insert.smartArt", &json!({"kind": kind, "items": items}))?["id"].as_u64();
        let id = id.and_then(|v| u32::try_from(v).ok()).ok_or_else(|| EngineError::Other("no id".into()))?;
        Ok((s, ShapeId(id)))
    }

    /// Give the `nth` paragraph reading `text` a link and a language, as typed on the slide.
    fn mark(s: &mut Session, gid: ShapeId, text: &str, nth: usize) -> Result<()> {
        let link: deckcraft_model::text::Hyperlink = serde_json::from_value(json!({"action": {"kind": "url", "url": "https://example.com"}}))
            .map_err(|e| EngineError::Other(e.to_string()))?;
        s.edit(|doc, sel| {
            let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| EngineError::Other("no slide".into()))?;
            let g = deckcraft_model::find_shape_mut(shapes, gid).ok_or_else(|| EngineError::Other("no graphic".into()))?;
            let ShapeKind::Group { children, .. } = &mut g.kind else { return Err(EngineError::Other("not a group".into())) };
            let p = children.iter_mut().filter_map(|c| c.text.as_mut()).flat_map(|b| &mut b.paragraphs).filter(|p| p.text() == text).nth(nth);
            let r = p.and_then(|p| p.runs.first_mut()).ok_or_else(|| EngineError::Other("no node text".into()))?;
            r.props.link = Some(link.clone());
            r.props.hover = Some(link.clone());
            r.props.lang = Some("en-GB".into());
            Ok(())
        })
    }

    /// Every paragraph's runs as (text, has a link, language).
    fn runs(s: &Session, gid: ShapeId) -> Result<Vec<Vec<(String, bool, Option<String>)>>> {
        let g = shape_of(s, gid)?;
        let paragraphs = g.children().iter().filter_map(|c| c.text.as_ref()).flat_map(|b| &b.paragraphs);
        Ok(paragraphs.map(|p| p.runs.iter().map(|r| (r.text.clone(), r.props.link.is_some(), r.props.lang.clone())).collect()).collect())
    }

    /// Which paragraphs carry a link.
    fn linked(s: &Session, gid: ShapeId) -> Result<Vec<bool>> {
        Ok(runs(s, gid)?.iter().map(|p| p.iter().any(|r| r.1)).collect())
    }

    #[test]
    fn marks_follow_their_node_among_equal_texts() -> Result<()> {
        let (mut s, gid) = graphic("process", &["Test", "Test", "Test"])?;
        mark(&mut s, gid, "Test", 1)?;
        s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
        assert_eq!(linked(&s, gid)?, [false, true, false]);
        s.execute("smartArt.addNode", &json!({"id": gid.0, "text": "Test"}))?;
        assert_eq!(linked(&s, gid)?, [false, true, false, false]);
        s.execute("smartArt.addNode", &json!({"id": gid.0, "index": 0, "position": "before", "text": "Test"}))?;
        assert_eq!(linked(&s, gid)?, [false, false, true, false, false]);
        s.execute("smartArt.demote", &json!({"id": gid.0, "index": 2}))?;
        assert_eq!(linked(&s, gid)?, [false, false, true, false, false]);
        s.execute("smartArt.promote", &json!({"id": gid.0, "index": 2}))?;
        assert_eq!(linked(&s, gid)?, [false, false, true, false, false]);
        s.execute("smartArt.removeNode", &json!({"id": gid.0, "index": 0}))?;
        assert_eq!(linked(&s, gid)?, [false, true, false, false]);
        s.execute("smartArt.setNodes", &json!({"id": gid.0, "lines": ["New", "Test", "Test", "Test", "Test"]}))?;
        assert_eq!(linked(&s, gid)?, [false, false, true, false, false]);
        s.execute("smartArt.removeNode", &json!({"id": gid.0, "index": 2}))?;
        assert_eq!(linked(&s, gid)?, [false, false, false, false]);
        Ok(())
    }

    #[test]
    fn editing_node_text_keeps_the_marks_on_its_unchanged_words() -> Result<()> {
        let (mut s, gid) = graphic("process", &["Alpha", "Home"])?;
        mark(&mut s, gid, "Alpha", 0)?;
        mark(&mut s, gid, "Home", 0)?;
        s.execute("smartArt.setNodes", &json!({"id": gid.0, "index": 0, "text": "Alpha one"}))?;
        // Unrelated new text takes nothing over, even where letters coincide.
        s.execute("smartArt.setNodes", &json!({"id": gid.0, "index": 1, "text": "Shape"}))?;
        let en = Some("en-GB".to_string());
        assert_eq!(runs(&s, gid)?, [vec![("Alpha".into(), true, en.clone()), (" one".into(), false, en)], vec![("Shape".into(), false, None)]]);
        Ok(())
    }

    #[test]
    fn marks_survive_on_job_titles_and_imported_drawings() -> Result<()> {
        let (mut s, gid) = graphic("nameTitleOrgChart", &["Ann", "Bo"])?;
        s.execute("smartArt.setNodes", &json!({"id": gid.0, "index": 1, "title": "Lead"}))?;
        mark(&mut s, gid, "Lead", 0)?;
        mark(&mut s, gid, "Ann", 0)?;
        let before = linked(&s, gid)?;
        s.edit(|doc, sel| {
            let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| EngineError::Other("no slide".into()))?;
            let g = deckcraft_model::find_shape_mut(shapes, gid).ok_or_else(|| EngineError::Other("no graphic".into()))?;
            g.diagram.as_mut().ok_or_else(|| EngineError::Other("no diagram".into()))?.imported = true;
            Ok(())
        })?;
        s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
        assert_eq!(linked(&s, gid)?, before);
        s.execute("smartArt.style", &json!({"id": gid.0, "style": "subtle"}))?;
        assert_eq!(linked(&s, gid)?, before);
        assert_eq!(before.iter().filter(|b| **b).count(), 2);
        Ok(())
    }

    /// The ids of the job title boxes reading `text`, left to right.
    fn boxes(s: &Session, gid: ShapeId, text: &str) -> Result<Vec<ShapeId>> {
        let g = shape_of(s, gid)?;
        let mut found: Vec<&deckcraft_model::Shape> =
            g.children().iter().filter(|c| c.text.as_ref().is_some_and(|b| b.paragraphs.iter().any(|p| p.text() == text))).collect();
        found.sort_by(|a, b| a.xfrm.map(|x| x.x).partial_cmp(&b.xfrm.map(|x| x.x)).unwrap_or(std::cmp::Ordering::Equal));
        Ok(found.iter().map(|c| c.id).collect())
    }

    /// Change one box of the graphic, as an edit on the slide would.
    fn touch(s: &mut Session, gid: ShapeId, id: ShapeId, f: impl Fn(&mut deckcraft_model::Shape)) -> Result<()> {
        s.edit(|doc, sel| {
            let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| EngineError::Other("no slide".into()))?;
            let g = deckcraft_model::find_shape_mut(shapes, gid).ok_or_else(|| EngineError::Other("no graphic".into()))?;
            let ShapeKind::Group { children, .. } = &mut g.kind else { return Err(EngineError::Other("not a group".into())) };
            f(children.iter_mut().find(|c| c.id == id).ok_or_else(|| EngineError::Other("no box".into()))?);
            Ok(())
        })
    }

    /// Whether each of the two "Lead" boxes, left to right, carries a link.
    fn title_links(s: &Session, gid: ShapeId) -> Result<Vec<bool>> {
        let g = shape_of(s, gid)?;
        let link = |id| {
            let body = g.children().iter().find(|c| c.id == id).and_then(|c| c.text.as_ref());
            body.is_some_and(|b| b.paragraphs.iter().flat_map(|p| &p.runs).any(|r| r.props.link.is_some()))
        };
        Ok(boxes(s, gid, "Lead")?.into_iter().map(link).collect())
    }

    fn two_leads() -> Result<(Session, ShapeId)> {
        let (mut s, gid) = graphic("nameTitleOrgChart", &["Root", "Ann", "Bo"])?;
        for i in [1, 2] {
            s.execute("smartArt.demote", &json!({"id": gid.0, "index": i}))?;
            s.execute("smartArt.setNodes", &json!({"id": gid.0, "index": i, "title": "Lead"}))?;
        }
        mark(&mut s, gid, "Lead", 0)?;
        assert_eq!(title_links(&s, gid)?, [true, false]);
        Ok((s, gid))
    }

    #[test]
    fn swapped_boxes_lose_their_marks_rather_than_trade_them() -> Result<()> {
        let (mut s, gid) = two_leads()?;
        let ids = boxes(&s, gid, "Lead")?;
        let [first, second] = ids.as_slice() else { return Err(EngineError::Other("two boxes expected".into())) };
        let (first, second) = (*first, *second);
        let group = shape_of(&s, gid)?;
        let at = |id| group.children().iter().find(|c| c.id == id).and_then(|c| c.xfrm);
        let (a, b) = (at(first), at(second));
        touch(&mut s, gid, first, |c| c.xfrm = b)?;
        touch(&mut s, gid, second, |c| c.xfrm = a)?;
        s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
        assert_eq!(title_links(&s, gid)?, [false, false]);
        Ok(())
    }

    #[test]
    fn restacked_boxes_keep_their_marks_on_their_own_node() -> Result<()> {
        let (mut s, gid) = two_leads()?;
        let ids = boxes(&s, gid, "Lead")?;
        s.execute("arrange.reorder", &json!({"id": ids.first().map(|i| i.0), "index": 99}))?;
        s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
        assert_eq!(title_links(&s, gid)?, [true, false]);
        Ok(())
    }

    #[test]
    fn a_moved_box_keeps_its_marks_unless_the_boxes_were_restacked_too() -> Result<()> {
        for (restack, kept) in [(false, [true, false]), (true, [false, false])] {
            let (mut s, gid) = two_leads()?;
            let ids = boxes(&s, gid, "Lead")?;
            let first = ids.first().copied().ok_or_else(|| EngineError::Other("no box".into()))?;
            touch(&mut s, gid, first, |c| {
                if let Some(x) = &mut c.xfrm {
                    x.y += 9.0
                }
            })?;
            if restack {
                s.execute("arrange.reorder", &json!({"id": first.0, "index": 99}))?;
            }
            s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
            assert_eq!(title_links(&s, gid)?, kept, "restacked: {restack}");
        }
        Ok(())
    }

    /// Restack a box, duplicate the slide and return the graphic on the copy.
    fn restacked_copy() -> Result<(Session, ShapeId)> {
        let (mut s, gid) = two_leads()?;
        let first = boxes(&s, gid, "Lead")?.first().copied().ok_or_else(|| EngineError::Other("no box".into()))?;
        s.execute("arrange.reorder", &json!({"id": first.0, "index": 99}))?;
        s.execute("slide.duplicate", &json!({}))?;
        let slide = s.doc()?.current_slide().ok_or_else(|| EngineError::Other("no slide".into()))?;
        let copy = slide.shapes.iter().find(|x| x.diagram.is_some()).ok_or_else(|| EngineError::Other("no graphic".into()))?.id;
        assert_ne!(copy, gid);
        Ok((s, copy))
    }

    #[test]
    fn a_moved_box_on_a_duplicate_of_restacked_boxes_takes_no_other_marks() -> Result<()> {
        let (mut s, gid) = restacked_copy()?;
        let first = boxes(&s, gid, "Lead")?.first().copied().ok_or_else(|| EngineError::Other("no box".into()))?;
        touch(&mut s, gid, first, |c| {
            if let Some(x) = &mut c.xfrm {
                x.y += 9.0
            }
        })?;
        s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
        // Restacked and moved: nobody can tell whose link is whose, so there is none.
        assert_eq!(title_links(&s, gid)?, [false, false]);
        Ok(())
    }

    #[test]
    fn a_job_title_typed_on_a_duplicate_of_restacked_boxes_stays_with_its_node() -> Result<()> {
        let (mut s, gid) = restacked_copy()?;
        let first = boxes(&s, gid, "Lead")?.first().copied().ok_or_else(|| EngineError::Other("no box".into()))?;
        touch(&mut s, gid, first, |c| {
            if let Some(r) = c.text.as_mut().and_then(|b| b.paragraphs.first_mut()).and_then(|p| p.runs.first_mut()) {
                r.text = "Lead engineer".into();
            }
        })?;
        s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
        let nodes = s.execute("smartArt.nodes", &json!({"id": gid.0}))?;
        assert_eq!(nodes["nodes"][1]["title"], "Lead engineer", "{nodes}");
        assert!(marked(&s, gid)?.iter().any(|m| m.0 == "Lead engineer" && !m.1.is_empty()));
        Ok(())
    }

    #[test]
    fn a_deleted_box_does_not_shift_the_names_of_the_other_nodes() -> Result<()> {
        let (mut s, gid) = graphic("process", &["Ann", "Bo", "Cy"])?;
        let first = |s: &Session, text| boxes(s, gid, text)?.first().copied().ok_or_else(|| EngineError::Other("no box".into()));
        let (ann, bo) = (first(&s, "Ann")?, first(&s, "Bo")?);
        s.edit(|doc, sel| {
            let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| EngineError::Other("no slide".into()))?;
            let g = deckcraft_model::find_shape_mut(shapes, gid).ok_or_else(|| EngineError::Other("no graphic".into()))?;
            let ShapeKind::Group { children, .. } = &mut g.kind else { return Err(EngineError::Other("not a group".into())) };
            children.retain(|c| c.id != ann);
            Ok(())
        })?;
        touch(&mut s, gid, bo, |c| {
            if let Some(x) = &mut c.xfrm {
                x.y += 9.0
            }
        })?;
        s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
        let nodes = s.execute("smartArt.nodes", &json!({"id": gid.0}))?;
        let texts: Vec<&str> = nodes["nodes"].as_array().into_iter().flatten().filter_map(|n| n["text"].as_str()).collect();
        assert_eq!(texts, ["Ann", "Bo", "Cy"]);
        Ok(())
    }

    /// Swap the ids of two boxes, as in a file whose copy was numbered in stacking order: ids
    /// and places disagree.
    fn swap_ids(s: &mut Session, gid: ShapeId, a: ShapeId, b: ShapeId) -> Result<()> {
        s.edit(|doc, sel| {
            let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| EngineError::Other("no slide".into()))?;
            let g = deckcraft_model::find_shape_mut(shapes, gid).ok_or_else(|| EngineError::Other("no graphic".into()))?;
            let ShapeKind::Group { children, .. } = &mut g.kind else { return Err(EngineError::Other("not a group".into())) };
            for c in children {
                if c.id == a {
                    c.id = b;
                } else if c.id == b {
                    c.id = a;
                }
            }
            Ok(())
        })
    }

    /// Move a box down a little.
    fn nudge(s: &mut Session, gid: ShapeId, id: ShapeId) -> Result<()> {
        touch(s, gid, id, |c| {
            if let Some(x) = &mut c.xfrm {
                x.y += 9.0
            }
        })
    }

    /// Type `text` over the first run in a box.
    fn retype(s: &mut Session, gid: ShapeId, id: ShapeId, text: &str) -> Result<()> {
        touch(s, gid, id, |c| {
            if let Some(r) = c.text.as_mut().and_then(|b| b.paragraphs.first_mut()).and_then(|p| p.runs.first_mut()) {
                r.text = text.into();
            }
        })
    }

    /// One field of every node in the outline.
    fn outline(s: &mut Session, gid: ShapeId, field: &str) -> Result<Vec<String>> {
        let nodes = s.execute("smartArt.nodes", &json!({"id": gid.0}))?;
        Ok(nodes["nodes"].as_array().into_iter().flatten().map(|n| n[field].as_str().unwrap_or_default().to_string()).collect())
    }

    #[test]
    fn boxes_with_swapped_ids_do_not_trade_names_once_one_is_moved() -> Result<()> {
        // With and without a name typed over on the slide: a new string is nobody's old text, so
        // only the doubt about the pairing can keep it off another node.
        for typed in [None, Some("Alice")] {
            let (mut s, gid) = graphic("process", &["Ann", "Bo", "Cy"])?;
            let first = |s: &Session, text| boxes(s, gid, text)?.first().copied().ok_or_else(|| EngineError::Other("no box".into()));
            let (ann, bo, cy) = (first(&s, "Ann")?, first(&s, "Bo")?, first(&s, "Cy")?);
            swap_ids(&mut s, gid, ann, cy)?;
            nudge(&mut s, gid, bo)?;
            if let Some(text) = typed {
                // The box reading "Ann" carries Cy's id now.
                retype(&mut s, gid, cy, text)?;
            }
            s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
            assert_eq!(outline(&mut s, gid, "text")?, ["Ann", "Bo", "Cy"], "typed: {typed:?}");
        }
        Ok(())
    }

    #[test]
    fn an_unmoved_box_at_another_nodes_place_makes_the_pairing_a_guess() -> Result<()> {
        // One box deleted and another duplicated: as many boxes as before, ids in order.
        let names = ["Ann", "Bo", "Cy"];
        for (kind, moved) in [("process", false), ("blockList", false), ("blockList", true)] {
            for (gone, twice) in [(0, 1), (0, 2), (1, 0), (1, 2), (2, 0), (2, 1)] {
                let (mut s, gid) = graphic(kind, &names)?;
                let first = |s: &Session, k: usize| {
                    let text = names.get(k).copied().unwrap_or_default();
                    boxes(s, gid, text)?.first().copied().ok_or_else(|| EngineError::Other("no box".into()))
                };
                let (gone, twice, other) = (first(&s, gone)?, first(&s, twice)?, first(&s, 3 - gone - twice)?);
                s.execute("edit.duplicate", &json!({"ids": [twice.0]}))?;
                s.execute("edit.delete", &json!({"ids": [gone.0]}))?;
                if moved {
                    nudge(&mut s, gid, other)?;
                }
                s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
                assert_eq!(outline(&mut s, gid, "text")?, names, "{kind}, {gone:?} deleted, {twice:?} twice, moved: {moved}");
            }
        }
        // Copied by an earlier version after a restack: new ids in stacking order, then a box moved.
        let (mut s, gid) = graphic("blockList", &["Ann", "Bo", "Cy"])?;
        let ann = boxes(&s, gid, "Ann")?.first().copied().ok_or_else(|| EngineError::Other("no box".into()))?;
        s.execute("arrange.bringToFront", &json!({"ids": [ann.0]}))?;
        s.edit(|doc, sel| {
            let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| EngineError::Other("no slide".into()))?;
            let g = deckcraft_model::find_shape_mut(shapes, gid).ok_or_else(|| EngineError::Other("no graphic".into()))?;
            let ShapeKind::Group { children, .. } = &mut g.kind else { return Err(EngineError::Other("no group".into())) };
            let mut ids: Vec<u32> = children.iter().map(|c| c.id.0).collect();
            ids.sort_unstable();
            for (c, i) in children.iter_mut().zip(ids) {
                c.id = ShapeId(i);
            }
            Ok(())
        })?;
        let bo = boxes(&s, gid, "Bo")?.first().copied().ok_or_else(|| EngineError::Other("no box".into()))?;
        nudge(&mut s, gid, bo)?;
        s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
        assert_eq!(outline(&mut s, gid, "text")?, ["Ann", "Bo", "Cy"]);
        Ok(())
    }

    #[test]
    fn a_job_title_typed_where_the_pairing_is_a_guess_renames_no_other_node() -> Result<()> {
        let (mut s, gid) = graphic("nameTitleOrgChart", &["Root", "Ann", "Bo"])?;
        for (i, title) in [(1, "Lead"), (2, "Ops")] {
            s.execute("smartArt.demote", &json!({"id": gid.0, "index": i}))?;
            s.execute("smartArt.setNodes", &json!({"id": gid.0, "index": i, "title": title}))?;
        }
        let first = |s: &Session, text| boxes(s, gid, text)?.first().copied().ok_or_else(|| EngineError::Other("no box".into()));
        let (lead, ops, root) = (first(&s, "Lead")?, first(&s, "Ops")?, first(&s, "Root")?);
        swap_ids(&mut s, gid, lead, ops)?;
        nudge(&mut s, gid, root)?;
        // The box reading "Lead" carries the other one's id now.
        retype(&mut s, gid, ops, "Chief")?;
        s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
        assert_eq!(outline(&mut s, gid, "title")?, ["", "Lead", "Ops"]);
        assert_eq!(outline(&mut s, gid, "text")?, ["Root", "Ann", "Bo"]);
        Ok(())
    }

    #[test]
    fn a_name_typed_on_the_slide_is_taken_when_the_pairing_is_certain() -> Result<()> {
        // Where the layout put them, and with another box moved but the stacking order kept.
        for moved in [false, true] {
            let (mut s, gid) = graphic("process", &["Ann", "Bo", "Cy"])?;
            let first = |s: &Session, text| boxes(s, gid, text)?.first().copied().ok_or_else(|| EngineError::Other("no box".into()));
            let (ann, bo) = (first(&s, "Ann")?, first(&s, "Bo")?);
            if moved {
                nudge(&mut s, gid, bo)?;
            }
            retype(&mut s, gid, ann, "Alice")?;
            s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
            assert_eq!(outline(&mut s, gid, "text")?, ["Alice", "Bo", "Cy"], "moved: {moved}");
        }
        Ok(())
    }

    #[test]
    fn a_job_title_typed_on_the_slide_survives_regeneration_with_its_link() -> Result<()> {
        let (mut s, gid) = two_leads()?;
        let first = boxes(&s, gid, "Lead")?.first().copied().ok_or_else(|| EngineError::Other("no box".into()))?;
        touch(&mut s, gid, first, |c| {
            if let Some(r) = c.text.as_mut().and_then(|b| b.paragraphs.first_mut()).and_then(|p| p.runs.first_mut()) {
                r.text = "Lead engineer".into();
            }
        })?;
        s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
        assert!(marked(&s, gid)?.iter().any(|m| m.0 == "Lead engineer" && !m.1.is_empty()));
        Ok(())
    }

    /// Every paragraph as (text, linked parts, hover parts, parts with a language).
    fn marked(s: &Session, gid: ShapeId) -> Result<Vec<(String, String, String, String)>> {
        let g = shape_of(s, gid)?;
        let paragraphs = g.children().iter().filter_map(|c| c.text.as_ref()).flat_map(|b| &b.paragraphs);
        Ok(paragraphs
            .map(|p| {
                let pick = |has: &dyn Fn(&deckcraft_model::text::RunProps) -> bool| {
                    p.runs.iter().filter(|r| has(&r.props)).map(|r| r.text.as_str()).collect::<String>()
                };
                (p.text(), pick(&|m| m.link.is_some()), pick(&|m| m.hover.is_some()), pick(&|m| m.lang.is_some()))
            })
            .collect())
    }

    /// The texts whose link, hover action and language are all on the whole of them.
    fn whole(s: &Session, gid: ShapeId) -> Result<Vec<String>> {
        let all = marked(s, gid)?;
        assert!(all.iter().all(|(t, l, h, g)| [l, h, g].iter().all(|m| m.is_empty()) || [l, h, g].iter().all(|m| *m == t)), "{all:?}");
        Ok(all.into_iter().filter(|m| !m.1.is_empty()).map(|m| m.0).collect())
    }

    fn layout_to(s: &mut Session, gid: ShapeId, kind: &str) -> Result<()> {
        s.execute("smartArt.layout", &json!({"id": gid.0, "kind": kind}))?;
        Ok(())
    }

    /// A process of five steps with marks on B, D and E; "gear" shows the first three only.
    fn five_steps() -> Result<(Session, ShapeId)> {
        let (mut s, gid) = graphic("process", &["A", "B", "C", "D", "E"])?;
        for t in ["B", "D", "E"] {
            mark(&mut s, gid, t, 0)?;
        }
        Ok((s, gid))
    }

    #[test]
    fn hidden_nodes_keep_their_marks_through_layout_switches_and_undo() -> Result<()> {
        let (mut s, gid) = five_steps()?;
        let before = marked(&s, gid)?;
        layout_to(&mut s, gid, "gear")?;
        assert_eq!(whole(&s, gid)?, ["B"]);
        // The outline the command shows doesn't carry them.
        assert!(!s.execute("smartArt.nodes", &json!({"id": gid.0}))?.to_string().contains("keptMarks"));
        s.execute("edit.undo", &json!({}))?;
        assert_eq!(marked(&s, gid)?, before);
        s.execute("edit.redo", &json!({}))?;
        s.execute("smartArt.colors", &json!({"id": gid.0, "colors": "colorful"}))?;
        layout_to(&mut s, gid, "process")?;
        assert_eq!(marked(&s, gid)?, before);
        Ok(())
    }

    #[test]
    fn job_titles_and_names_keep_their_marks_through_hiding_layouts() -> Result<()> {
        let (mut s, gid) = graphic("nameTitleOrgChart", &["Ann", "Bo", "Cy", "Di"])?;
        s.execute("smartArt.setNodes", &json!({"id": gid.0, "index": 1, "title": "Lead"}))?;
        s.execute("smartArt.setNodes", &json!({"id": gid.0, "index": 3, "title": "Ops"}))?;
        for t in ["Lead", "Ops", "Ann", "Di"] {
            mark(&mut s, gid, t, 0)?;
        }
        let before = marked(&s, gid)?;
        layout_to(&mut s, gid, "orgChart")?;
        assert_eq!(whole(&s, gid)?, ["Ann", "Di"]);
        layout_to(&mut s, gid, "nameTitleOrgChart")?;
        assert_eq!(marked(&s, gid)?, before);
        // Two hiding layouts in a row: titles are hidden first, then the fourth node too.
        layout_to(&mut s, gid, "orgChart")?;
        layout_to(&mut s, gid, "gear")?;
        assert_eq!(whole(&s, gid)?, ["Ann"]);
        layout_to(&mut s, gid, "nameTitleOrgChart")?;
        assert_eq!(marked(&s, gid)?, before);
        Ok(())
    }

    #[test]
    fn outline_edits_carry_the_marks_of_hidden_nodes() -> Result<()> {
        let (mut s, gid) = five_steps()?;
        layout_to(&mut s, gid, "gear")?;
        // Removing a shown node brings "D" into view, with its marks.
        s.execute("smartArt.removeNode", &json!({"id": gid.0, "index": 0}))?;
        assert_eq!(whole(&s, gid)?, ["B", "D"]);
        s.execute("smartArt.addNode", &json!({"id": gid.0, "index": 0, "position": "before", "text": "New"}))?;
        s.execute("smartArt.demote", &json!({"id": gid.0, "index": 4}))?;
        s.execute("smartArt.promote", &json!({"id": gid.0, "index": 4}))?;
        layout_to(&mut s, gid, "process")?;
        assert_eq!(whole(&s, gid)?, ["B", "D", "E"]);
        // Removing a hidden node takes its marks along and leaves the others'.
        layout_to(&mut s, gid, "gear")?;
        s.execute("smartArt.removeNode", &json!({"id": gid.0, "index": 3}))?;
        layout_to(&mut s, gid, "process")?;
        assert_eq!(whole(&s, gid)?, ["B", "E"]);
        layout_to(&mut s, gid, "gear")?;
        s.execute("smartArt.setNodes", &json!({"id": gid.0, "lines": ["X", "New", "B", "C", "E"]}))?;
        layout_to(&mut s, gid, "process")?;
        assert_eq!(whole(&s, gid)?, ["B", "E"]);
        Ok(())
    }

    #[test]
    fn typing_over_a_hidden_node_treats_its_marks_like_shown_ones() -> Result<()> {
        let (mut s, gid) = five_steps()?;
        layout_to(&mut s, gid, "gear")?;
        s.execute("smartArt.setNodes", &json!({"id": gid.0, "index": 4, "text": "E more"}))?;
        s.execute("smartArt.setNodes", &json!({"id": gid.0, "index": 3, "text": "Shape"}))?;
        s.execute("smartArt.setNodes", &json!({"id": gid.0, "index": 3, "text": "D"}))?;
        layout_to(&mut s, gid, "process")?;
        let all = marked(&s, gid)?;
        let e = all.iter().find(|m| m.0 == "E more").map(|m| (m.1.as_str(), m.2.as_str()));
        assert_eq!(e, Some(("E", "E")));
        assert!(all.iter().any(|m| m.0 == "D" && m.1.is_empty() && m.2.is_empty()), "{all:?}");
        Ok(())
    }

    #[test]
    fn a_link_removed_while_shown_does_not_come_back() -> Result<()> {
        let (mut s, gid) = five_steps()?;
        layout_to(&mut s, gid, "gear")?;
        layout_to(&mut s, gid, "process")?;
        assert_eq!(whole(&s, gid)?, ["B", "D", "E"]);
        s.edit(|doc, sel| {
            let shapes = crate::shapes_mut(doc, sel).ok_or_else(|| EngineError::Other("no slide".into()))?;
            let g = deckcraft_model::find_shape_mut(shapes, gid).ok_or_else(|| EngineError::Other("no graphic".into()))?;
            let ShapeKind::Group { children, .. } = &mut g.kind else { return Err(EngineError::Other("not a group".into())) };
            for p in children.iter_mut().filter_map(|c| c.text.as_mut()).flat_map(|b| &mut b.paragraphs).filter(|p| p.text() == "D") {
                for r in &mut p.runs {
                    (r.props.link, r.props.hover, r.props.lang) = (None, None, None);
                }
            }
            Ok(())
        })?;
        layout_to(&mut s, gid, "gear")?;
        layout_to(&mut s, gid, "process")?;
        assert_eq!(whole(&s, gid)?, ["B", "E"]);
        Ok(())
    }

    #[test]
    fn outline_edits() {
        let mut n = mk(&[0, 1, 1, 0]);
        assert_eq!(add(&mut n, Some(0), "after", "x"), 3, "after the node's sub-points");
        assert_eq!(lv(&n), [0, 1, 1, 0, 0]);
        assert_eq!(add(&mut n, Some(0), "below", "y"), 3);
        assert_eq!(lv(&n), [0, 1, 1, 1, 0, 0]);
        assert_eq!(add(&mut n, Some(0), "above", "z"), 0);
        assert_eq!(lv(&n), [0, 1, 2, 2, 2, 0, 0]);
        assert!(remove(&mut n, 1));
        assert_eq!(lv(&n), [0, 1, 1, 1, 0, 0]);
        assert!(!promote_node(&mut n, 0));
        assert!(!demote_node(&mut n, 0), "nothing above the first node");
        assert!(!demote_node(&mut n, 2) || lv(&n)[2] == 2);
        let mut m = mk(&[0, 0, 1]);
        assert!(demote_node(&mut m, 1));
        assert_eq!(lv(&m), [0, 1, 2], "sub-points move with their node");
        assert!(promote_node(&mut m, 1));
        assert_eq!(lv(&m), [0, 0, 1]);
        let mut bad = mk(&[2, 4, 0]);
        normalize(&mut bad);
        assert_eq!(lv(&bad), [0, 1, 0]);
        assert_eq!(lv(&nodes_from_lines(["A", "\tB", "\t\tC", "", "D"])), [0, 1, 2, 0]);
    }

    #[test]
    fn layouts_map_nodes_to_shapes() {
        let area = Xfrm::new(0.0, 0.0, 800.0, 400.0);
        let d = Diagram { kind: "blockList".into(), nodes: mk(&[0, 1, 1, 0]), ..Default::default() };
        let v = layout(&d, area);
        assert_eq!(v.len(), 2);
        let t = v[0].text.as_ref().map(|b| b.paragraphs.len());
        assert_eq!(t, Some(3), "sub-points are bullets in their parent's shape");
        let h = Diagram { kind: "hierarchy".into(), nodes: mk(&[0, 1, 2, 1]), ..Default::default() };
        let v = layout(&h, area);
        assert_eq!(v.len(), 4 + 3, "a box per node and a line per parent link");
        for sh in &v {
            let x = sh.xfrm.unwrap_or_default();
            assert!(x.x >= -0.01 && x.x + x.w <= 800.01 && x.y >= -0.01 && x.y + x.h <= 400.01, "{x:?}");
        }
        assert!(layout(&Diagram { kind: "cycle".into(), ..Default::default() }, area).is_empty());
        // Vertical Bullet List: a bar per top node, its sub-points in a box below.
        let v = layout_items(&Diagram { kind: "list".into(), nodes: mk(&[0, 1, 1, 0]), ..Default::default() }, area);
        let maps: Vec<Vec<usize>> = v.into_iter().map(|(_, m)| m).collect();
        assert_eq!(maps, [vec![0], vec![1, 2], vec![3]]);
    }

    #[test]
    fn every_layout_shows_every_node_inside_its_area() {
        let area = Xfrm::new(50.0, 40.0, 800.0, 400.0);
        for (kind, _) in LAYOUTS {
            for style in std::iter::once("").chain(STYLES.iter().map(|(k, _)| *k)) {
                let d = Diagram {
                    kind: kind.into(),
                    nodes: mk(&[0, 1, 0, 0, 1, 0]),
                    style: style.into(),
                    colors: "accent2".into(),
                    ..Default::default()
                };
                let items = layout_items(&d, area);
                let mut shown: Vec<usize> = items.iter().flat_map(|(_, m)| m.clone()).collect();
                shown.sort_unstable();
                // Gear draws three gears, as PowerPoint does: the fourth group isn't shown.
                let want: Vec<usize> = (0..if kind == "gear" { 5 } else { 6 }).collect();
                assert_eq!(shown, want, "{kind}");
                for (sh, _) in &items {
                    let x = sh.xfrm.unwrap_or_default();
                    let (cx, cy) = (x.x + x.w / 2.0, x.y + x.h / 2.0);
                    assert!(x.w.is_finite() && x.h.is_finite() && x.w >= 0.0 && x.h >= 0.0, "{kind} {x:?}");
                    assert!((49.0..=851.0).contains(&cx) && (39.0..=441.0).contains(&cy), "{kind} {x:?}");
                }
            }
        }
    }

    #[test]
    fn long_words_shrink_to_fit_their_shape() {
        let d = Diagram { kind: "pyramid".into(), nodes: nodes_from_lines(["Internationalisation", "Build", "Test"]), ..Default::default() };
        let items = layout_items(&d, Xfrm::new(0.0, 0.0, 600.0, 300.0));
        let size = |k: usize| items[k].0.text.as_ref().and_then(|b| b.paragraphs[0].runs[0].props.size).unwrap_or(0.0);
        assert!(size(0) < 20.0 && size(0) >= 20.0 * MIN_SCALE - 0.5, "the tip's long word shrinks: {}", size(0));
        assert!((size(1) - 20.0).abs() < 1e-9, "short words keep their size");
    }

    #[test]
    fn colour_variants_pick_accents() {
        let d = |c: &str| Diagram { colors: c.into(), ..Default::default() };
        assert_eq!(
            (accent(&d("range45"), 0), accent(&d("range45"), 1), accent(&d("range45"), 2)),
            (SchemeSlot::Accent4, SchemeSlot::Accent5, SchemeSlot::Accent4)
        );
        assert_eq!(accent(&d("accent3Grad"), 4), SchemeSlot::Accent3);
        assert!(shade(&d("accent3Grad"), 1).is_some() && shade(&d("accent3"), 1).is_none());
    }

    #[test]
    fn assistants_sit_beside_their_parent() {
        let mut v = mk(&[0, 1, 1]);
        let a = add(&mut v, Some(0), "assistant", "Aide");
        assert_eq!((a, v[1].level, v[1].assistant), (1, 1, true));
        let d = Diagram { kind: "orgChart".into(), nodes: v, ..Default::default() };
        let items = layout_items(&d, Xfrm::new(0.0, 0.0, 600.0, 400.0));
        let boxed = |k: usize| items.iter().find(|(_, m)| m == &vec![k]).and_then(|(s, _)| s.xfrm).unwrap_or_default();
        let (ceo, aide, kid) = (boxed(0), boxed(1), boxed(2));
        assert!(aide.y > ceo.y && aide.y < kid.y, "the assistant's row is between its parent and the children");
        assert!(aide.x > ceo.x, "beside the parent's trunk");
    }
}
