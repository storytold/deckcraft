//! Wingman exposes document commands, never the desktop/file command dispatcher.
use craft_wingman::Tool;
use deckcraft_engine::cmd::{CommandSpec, Param, parse_params};
use serde_json::{Value, json};
use std::sync::OnceLock;

const GROUPS: &[(&str, &str)] = &[
    ("animation", "add clear get list move options painter painterApply remove set timing"),
    (
        "arrange",
        "align bringForward bringToFront distribute flipHorizontal flipVertical group nudge regroup reorder rotateLeft rotateRight sendBackward sendToBack ungroup",
    ),
    ("chart", "data options type"),
    ("comment", "add delete list next prev reply resolve"),
    ("design", "applyIdea background colors effects fonts headerFooter hideBackgroundGraphics ideas slideSize theme themes variant variants"),
    ("document", "inspect"),
    ("draw", "inkToShape"),
    ("edit", "delete deselect duplicate select selectAll"),
    ("font", "replace used"),
    (
        "format",
        "align alignCenter alignLeft alignRight anchor autofit bold bullets caps case clear color columns direction font fontDialog grow highlight indent italic justify language languageAll lineSpacing margins numbering outdent painter painterApply paragraph paragraphDialog rtl ruler shrink size spacing state strikethrough subscript superscript tabs textOutline textShadow textTransparency textWarp underline wrap",
    ),
    ("guide", "add delete list move set"),
    ("handout", "placeholders"),
    ("insert", "chart dateTime icon icons slideNumber smartArt symbol table textBox wordArt zoom"),
    ("master", "deleteLayout insertLayout insertPlaceholder placeholders preserve renameLayout"),
    ("notes", "placeholders"),
    ("picture", "adjust artisticEffect compress crop recolor recolors removeBackground reset style styles transparentColor"),
    ("review", "accessibility replaceWord spelling spellingChange thesaurus"),
    ("section", "add move remove removeAll rename"),
    ("selection", "hideAll select showAll"),
    (
        "shape",
        "addPoint adjust altText change closePath connect deletePoint deleteSegment editPoints effects fill flip freeform insert inspect line lock merge move moveHandle movePoint openPath pointType points presets quickStyle rename resize rotate segmentType setBounds setDefault sites sizePosition smoothCorners visible",
    ),
    (
        "slide",
        "actions colorAt delete duplicate first fromOutline go hide inspect last layout move new next notes previous rename reset selectRange selectSlides",
    ),
    ("smartArt", "addNode colors demote fromText layout nodes promote removeNode setNodes style toShapes toText"),
    (
        "table",
        "borders cellAlign cellFill cellMargins columnWidth deleteColumn deleteRow distributeColumns distributeRows drawLine eraseLine insertColumnLeft insertColumnRight insertRowAbove insertRowBelow merge options rowHeight selectCells split style",
    ),
    ("text", "commit delete edit exit find get insert move replace select selectAll selectParagraph selectWord set"),
    ("transition", "applyAll list options set timing"),
    ("view", "closeMaster handoutMaster notesMaster slideMaster"),
];

fn admitted(id: &str) -> bool {
    id.split_once('.')
        .is_some_and(|(group, action)| GROUPS.iter().any(|(p, names)| *p == group && names.split_ascii_whitespace().any(|n| n == action)))
}

fn section(id: &str) -> &'static str {
    match id.split_once('.').map(|(group, _)| group) {
        Some("document") => "Inspect",
        Some("slide" | "section") => "Slides",
        Some("arrange" | "guide" | "edit" | "selection") => "Arrange",
        Some("shape" | "draw") => "Shapes",
        Some("format" | "font") => "Typography",
        Some("text") => "Text",
        Some("design" | "view" | "master" | "handout" | "notes") => "Design",
        Some("insert") => "Insert",
        Some("smartArt") => "Diagrams",
        Some("chart") => "Charts",
        Some("table") => "Tables",
        Some("picture") => "Pictures",
        Some("animation") => "Animation",
        Some("transition") => "Transitions",
        _ => "Review",
    }
}

// Parameters such as colors, point lists and motion paths have several legal JSON shapes.
// The engine owns those grammars; do not reduce them to strings in a guessed schema.
#[derive(Clone, Copy)]
enum Kind {
    Any,
    Number,
    NullableNumber,
    Index,
    NullableIndex,
    Layout,
    Bool,
    Text,
    Ids,
    Rect,
    Strings,
    Series,
    Guides,
    Object,
}
impl Kind {
    fn of(id: &str, name: &str, about: &str) -> Self {
        use Kind::*;
        match (id, name) {
            ("guide.set", "guides") => Guides,
            ("shape.effects", "softEdges") => NullableNumber,
            ("animation.timing", "trigger") => NullableIndex,
            ("design.applyIdea", "id") => Text,
            ("slide.new" | "slide.layout", "layout") => Layout,
            ("master.renameLayout" | "master.deleteLayout" | "view.slideMaster", "layout") | (_, "master") => Index,
            (_, "id" | "index" | "rows" | "cols") => Index,
            (_, "ids") => Ids,
            (_, "rect") => Rect,
            (
                _,
                "x" | "y" | "w" | "h" | "dx" | "dy" | "rot" | "by" | "deg" | "brightness" | "contrast" | "saturation" | "transparency" | "scaleW"
                | "scaleH" | "tolerance" | "smoothing",
            ) => Number,
            ("format.size", "size") => Number,
            ("shape.adjust", "value") => Number,
            ("chart.data" | "insert.chart", "series") => Series,
            ("chart.data" | "insert.chart", "categories") => Strings,
            ("chart.options", "gridlines" | "dataLabels") => Bool,
            ("slide.move", "from" | "to") => Index,
            ("transition.set", "duration") => Number,
            ("format.align", "align") | ("arrange.align", "edge" | "to") | ("shape.fill" | "design.background", "preset") => Text,
            ("text.replace", "at") => Object,
            ("text.find" | "text.replace", "text" | "with") => Text,
            (_, "text" | "layout" | "preset" | "name" | "edge" | "family" | "scheme" | "dir" | "align" | "axis") => Text,
            (_, "on" | "all" | "lockAspect" | "matchCase" | "wholeWords") => Bool,
            _ if about.starts_with("bool") => Bool,
            _ if about == "pt" || about.starts_with("pt (") => Number,
            _ => Any,
        }
    }
    fn schema(self) -> Value {
        match self {
            Self::Any => json!({}),
            Self::Text => json!({"type":"string","maxLength":65536}),
            Self::Object => json!({"type":"object"}),
            Self::Bool => json!({"type":"boolean"}),
            Self::Number => json!({"type":"number"}),
            Self::NullableNumber => json!({"type":["number","null"]}),
            Self::Index => json!({"type":"integer","minimum":0,"maximum":u32::MAX}),
            Self::NullableIndex => json!({"type":["integer","null"],"minimum":0,"maximum":u32::MAX}),
            Self::Layout => json!({"anyOf":[Self::Index.schema(),Self::Text.schema()]}),
            Self::Ids => json!({"type":"array","maxItems":512,"items":{"type":"integer","minimum":0,"maximum":u32::MAX}}),
            Self::Rect => json!({"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"}}),
            Self::Guides => {
                json!({"type":"array","maxItems":200,"items":{"type":"object","properties":{"vertical":{"type":"boolean"},"pos":{"type":"number"}},"required":["vertical","pos"],"additionalProperties":false}})
            }
            Self::Strings => json!({"type":"array","maxItems":256,"items":{"type":"string","maxLength":1024}}),
            Self::Series => {
                json!({"type":"array","maxItems":32,"items":{"type":"object","properties":{"name":{"type":"string"},"values":{"type":"array","maxItems":256,"items":Self::NullableNumber.schema()}},"required":["name","values"]}})
            }
        }
    }
    fn accepts(self, v: &Value) -> bool {
        match self {
            Self::Any => true,
            Self::Text => v.as_str().is_some_and(|s| s.len() <= 65536),
            Self::Bool => v.is_boolean(),
            Self::Object => v.is_object(),
            Self::Number => v.is_number(),
            Self::NullableNumber => v.is_number() || v.is_null(),
            Self::Index => v.as_u64().is_some_and(|n| u32::try_from(n).is_ok()),
            Self::NullableIndex => v.is_null() || Self::Index.accepts(v),
            Self::Layout => Self::Index.accepts(v) || Self::Text.accepts(v),
            Self::Ids => v.as_array().is_some_and(|a| a.len() <= 512 && a.iter().all(|x| Self::Index.accepts(x))),
            Self::Rect => v.as_array().is_some_and(|a| a.len() == 4 && a.iter().all(Value::is_number)),
            Self::Guides => v.as_array().is_some_and(|guides| {
                guides.len() <= 200
                    && guides
                        .iter()
                        .all(|g| g.as_object().is_some_and(|fields| fields.len() == 2) && g["vertical"].is_boolean() && g["pos"].is_number())
            }),
            Self::Strings => v.as_array().is_some_and(|a| a.len() <= 256 && a.iter().all(|x| x.as_str().is_some_and(|s| s.len() <= 1024))),
            Self::Series => v.as_array().is_some_and(|a| {
                a.len() <= 32
                    && a.iter().all(|s| {
                        s["name"].is_string()
                            && s["values"].as_array().is_some_and(|v| v.len() <= 256 && v.iter().all(|n| Self::NullableNumber.accepts(n)))
                    })
            }),
        }
    }
}

/// The doc's top-level `a | b` groups that carry the command's value. [`CommandSpec::params`] marks
/// an optional key with `?`, so a group whose head is unmarked has no value the engine may fall back
/// on: `{text | body}` writes notes, `{color? | none?}` keeps its default. The head decides, because a
/// value shape mis-spaced with a spaced ` | ` (`ms | null`) invents a key onto an optional head.
fn value_groups(params: &[Param<'static>]) -> Vec<Vec<&'static str>> {
    let top: Vec<&Param<'static>> = params.iter().filter(|p| p.object == 0).collect();
    let mut groups = Vec::new();
    let mut at = 0;
    while at < top.len() {
        let mut end = at + 1;
        while end < top.len() && top[end].or {
            end += 1;
        }
        if end > at + 1 && !top[at].optional {
            groups.push(top[at..end].iter().map(|p| p.name).collect());
        }
        at = end;
    }
    groups
}

struct Entry {
    spec: &'static CommandSpec,
    name: String,
    tool: Tool,
    keys: Vec<(&'static str, Kind)>,
    required: Vec<&'static str>,
    /// Each group needs one member supplied before the command runs; a silent default here rewrites
    /// the document and reports success (`{index}` alone would clear a slide's speaker notes).
    any_of: Vec<Vec<&'static str>>,
}
fn catalog() -> &'static [Entry] {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        deckcraft_engine::cmd::command_specs()
            .iter()
            .filter(|s| admitted(s.id))
            .filter_map(|spec| {
                // Shape fill documents pictureProps after the main object. Its nested keys aren't independent commands.
                let doc = if spec.id == "shape.fill" {
                    spec.params.split_once("; pictureProps?").map_or(spec.params, |(main, _)| main)
                } else {
                    spec.params
                };
                let params = parse_params(doc).ok()?;
                let alternatives = params.iter().any(|p| p.or || p.object > 0);
                let mut any_of = value_groups(&params);
                if spec.id == "shape.sizePosition" {
                    // The engine opens a modal without geometry, even when ids or lockAspect are supplied.
                    any_of.push(vec!["x", "y", "w", "h", "rot", "scaleW", "scaleH"]);
                }
                let mut fields = serde_json::Map::new();
                let mut required = Vec::new();
                let mut keys = Vec::new();
                for p in &params {
                    if spec.id == "shape.rotate" && p.name == "gesture" {
                        continue;
                    }
                    if matches!(p.name, "picture" | "data") && matches!(spec.id, "shape.fill" | "design.background") {
                        continue;
                    }
                    let kind = Kind::of(spec.id, p.name, p.about);
                    let mut field = kind.schema();
                    if !p.about.is_empty() {
                        field["description"] = json!(p.about);
                    }
                    fields.insert(p.name.to_owned(), field);
                    keys.push((p.name, kind));
                    if !p.optional && !alternatives && !required.contains(&p.name) {
                        required.push(p.name);
                    }
                }
                if spec.id == "shape.fill" {
                    fields.insert("pictureProps".into(), Kind::Object.schema());
                    keys.push(("pictureProps", Kind::Object));
                }
                let name = spec.id.replace('.', "_");
                let mut guidance = String::new();
                if matches!(spec.id, "shape.fill" | "design.background") {
                    guidance.push_str(" Use picture_useAttachment for image fills.");
                }
                for group in &any_of {
                    guidance.push_str(&format!(" Supply one of {}.", group.join(" | ")));
                }
                let params = if spec.id == "shape.rotate" { "{deg?: absolute, by?: relative, ids?}" } else { spec.params };
                let description = format!("{}: {}{}", spec.label, params, guidance);
                let tool = Tool::new(
                    &name,
                    &description,
                    json!({"type":"object","properties":fields,"required":required,"additionalProperties":false}),
                    spec.journal,
                )
                .section(section(spec.id));
                Some(Entry { spec, name, tool, keys, required, any_of })
            })
            .collect()
    })
}
pub(super) fn tools() -> Vec<Tool> {
    catalog().iter().map(|e| e.tool.clone()).collect()
}

pub(super) fn command(name: &str, args: &Value) -> Result<&'static str, String> {
    let e = catalog().iter().find(|e| e.name == name).ok_or("Unknown presentation tool")?;
    let obj = args.as_object().ok_or("Expected named parameters")?;
    if obj.iter().any(|(k, v)| !e.keys.iter().any(|(field, kind)| k == field && kind.accepts(v))) || e.required.iter().any(|k| !obj.contains_key(*k))
    {
        return Err(format!("Expected {}", e.spec.params));
    }
    if let Some(group) = e.any_of.iter().find(|group| !group.iter().any(|field| obj.contains_key(*field))) {
        return Err(format!("Supply one of {}: {}", group.join(" | "), e.spec.params));
    }
    if obj.is_empty()
        && matches!(
            e.spec.id,
            "format.fontDialog" | "format.paragraphDialog" | "format.columns" | "format.tabs" | "design.colors" | "design.fonts" | "insert.dateTime"
        )
    {
        return Err(format!("Supply explicit settings: {}", e.spec.params));
    }
    if e.spec.id == "insert.table" && ["rows", "cols"].iter().any(|k| !matches!(args[*k].as_u64(), Some(1..=100))) {
        return Err("Rows and columns must be in 1–100".into());
    }
    Ok(e.spec.id)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn size_position_requires_geometry_instead_of_opening_a_dialog() {
        for args in [json!({}), json!({"ids":[1]}), json!({"lockAspect":true}), json!({"ids":[1],"lockAspect":true})] {
            assert!(command("shape_sizePosition", &args).is_err(), "{args}");
        }
        for key in ["x", "y", "w", "h", "rot", "scaleW", "scaleH"] {
            assert_eq!(command("shape_sizePosition", &json!({"ids":[1],(key):25})), Ok("shape.sizePosition"), "{key}");
        }
    }
    #[test]
    fn engine_style_controls_keep_their_native_value_types() {
        for value in [json!(null), json!(8.5)] {
            assert_eq!(command("shape_effects", &json!({"softEdges":value})), Ok("shape.effects"));
        }
        assert!(command("shape_effects", &json!({"softEdges":"none"})).is_err());
        assert_eq!(command("format_paragraph", &json!({"lineSpacingPt":14.5})), Ok("format.paragraph"));
        assert!(command("format_paragraph", &json!({"lineSpacingPt":"14.5"})).is_err());
    }
    /// A params doc writes the value a command must be given as `a | b`, leaving the head unmarked
    /// when the engine has no default; a group with an optional head (`{color? | none?}`) keeps that
    /// default and stays callable without one.
    #[test]
    fn notes_calls_name_their_text_while_optional_groups_do_not() {
        assert!(command("slide_notes", &json!({"index": 0})).is_err(), "index alone must not blank the notes");
        for args in [json!({"index": 0, "text": ""}), json!({"index": 0, "body": {"paragraphs": []}})] {
            assert_eq!(command("slide_notes", &args), Ok("slide.notes"), "{args}");
        }
        assert_eq!(command("table_cellFill", &json!({"id": 3})), Ok("table.cellFill"), "`color? | none?` stays optional");
    }
    /// Alternative *values* are written unspaced (`ms|null`), so the timing commands advertise the
    /// value they take: `after` still accepts the null that clears the delay, and no `null` key is there.
    #[test]
    fn timing_docs_advertise_their_values_not_a_null_key() {
        assert_eq!(command("animation_timing", &json!({"trigger": 7})), Ok("animation.timing"));
        assert_eq!(command("animation_timing", &json!({"trigger": null})), Ok("animation.timing"));
        for invalid in [json!(true), json!(-1), json!(4294967296_u64)] {
            assert!(command("animation_timing", &json!({"trigger":invalid})).is_err());
        }
        assert_eq!(command("transition_timing", &json!({"after": null})), Ok("transition.timing"), "an explicit null still clears the delay");
        assert!(command("transition_timing", &json!({"null": true})).is_err(), "no key named `null` is advertised");
    }
    #[test]
    fn inspected_layouts_and_missing_chart_observations_round_trip() {
        for tool in ["slide_new", "slide_layout"] {
            for layout in [json!(42), json!("Title and Content")] {
                assert!(command(tool, &json!({"layout":layout})).is_ok());
            }
            assert!(command(tool, &json!({"layout":-1})).is_err());
        }
        let series = |gap: Value| json!({"series":[{"name":"Renamed","values":[1,gap,3]}]});
        assert_eq!(command("chart_data", &series(Value::Null)), Ok("chart.data"));
        assert!(command("chart_data", &series(json!("missing"))).is_err());
    }
    #[test]
    fn every_admitted_control_has_a_callable_schema() {
        for (group, actions) in GROUPS {
            for action in actions.split_ascii_whitespace() {
                let id = format!("{group}.{action}");
                assert!(catalog().iter().any(|e| e.spec.id == id), "missing {id}");
            }
        }
    }
    #[test]
    fn desktop_paths_and_generated_bytes_are_not_picture_sources() {
        assert_eq!(command("guide_set", &json!({"guides":[{"vertical":true,"pos":24}]})), Ok("guide.set"));
        assert!(command("guide_set", &json!({"guides":[{"pos":24}]})).is_err());
        assert!(command("shape_setBounds", &json!({"x":"120","y":0,"w":10,"h":10})).is_err());
        assert!(command("shape_rotate", &json!({"by":10,"gesture":"move"})).is_err());
        assert!(command("picture_change", &json!({"path":"x"})).is_err());
        assert!(command("shape_fill", &json!({"picture":"raw"})).is_err());
        assert!(command("design_background", &json!({"path":"x"})).is_err());
        assert_eq!(command("arrange_align", &json!({"edge":"center","to":"slide","ids":[1]})), Ok("arrange.align"));
    }
}
