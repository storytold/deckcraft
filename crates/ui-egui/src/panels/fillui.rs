//! The gradient editor of the Format pane (shape fill and slide background): preset variations,
//! type, direction, angle and a stop bar (add, drag, recolour, set transparency, remove stops); and
//! the pattern editor: a gallery of the preset patterns with foreground and background colors.

use craft::color_ui::gradient::{ColorStop, GradientStops, StopRows, StopRules};
use craft::color_ui::ui::gradient::{GradientEditor, StopFields};
use craft::i18n::Word;
use craft::theme::{Rgba, Srgba};
use craft::ui::buttons::IconButton;
use craft::ui::contract::overlay::Anchor;
use craft::ui::contract::{Bind, Entry, FieldLayout, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::form::Field;
use craft::ui::layout_components::Row;
use craft::ui::list::ThumbAspect;
use craft::ui::pickers::Select;
use craft::ui::popover::Popover;
use craft::ui::primitives::{Glyph, IconSpec};
use craft::ui::runtime::env::Label;
use craft::ui::runtime::env::UnitKind;
use craft::ui::runtime::requests::HostAnswer;
use craft::ui::text::{NumberField, StepArrows};
use deckcraft_color::{ColorScheme, ColorTransform, SchemeSlot};
use deckcraft_model::ColorRef;
use deckcraft_model::style::{Gradient, GradientFlip, GradientShape, GradientStop, PatternFill};
use egui::{Color32, CornerRadius, Rect, Ui, vec2};
use serde_json::{Value, json};

use super::color_row::{color_menu, color_row_showing, take_color_answer};
use super::preset_grid::preset_grid;
use crate::ribbon::cref_param;
use crate::theme;

/// A default two-stop gradient on `base`: the colour and a darker shade.
pub fn default_gradient(base: ColorRef, angle: f64) -> Gradient {
    let mut dark = base.clone();
    dark.mods.push(ColorTransform::LumMod(60_000));
    Gradient {
        tile: [0.0; 4],
        stops: vec![GradientStop { pos: 0.0, color: base }, GradientStop { pos: 1.0, color: dark }],
        shape: GradientShape::Linear { angle, scaled: false },
        rotate_with_shape: true,
        flip: None,
    }
}

/// The command parameter for `g` (`shape.fill {gradient}` / `design.background {gradient}`).
pub fn gradient_json(g: &Gradient) -> Value {
    let stops: Vec<Value> = g.stops.iter().map(|s| json!([s.pos, cref_param(&s.color)])).collect();
    let flip = g.flip.map(GradientFlip::xml);
    match &g.shape {
        GradientShape::Linear { angle, .. } => {
            json!({"stops": stops, "kind": "linear", "angle": angle, "rotateWithShape": g.rotate_with_shape, "flip": flip})
        }
        GradientShape::Path { path, focus } => {
            let kind = match path.as_str() {
                "rect" => "rectangular",
                "shape" => "path",
                _ => "radial",
            };
            json!({"stops": stops, "kind": kind, "focus": focus, "rotateWithShape": g.rotate_with_shape, "flip": flip})
        }
    }
}

fn alpha_of(c: &ColorRef) -> f64 {
    c.mods.iter().find_map(|m| if let ColorTransform::Alpha(a) = m { Some(*a as f64 / 100_000.0) } else { None }).unwrap_or(1.0)
}

fn with_alpha(mut c: ColorRef, a: f64) -> ColorRef {
    c.mods.retain(|m| !matches!(m, ColorTransform::Alpha(_)));
    if a < 0.999 {
        c.mods.push(ColorTransform::Alpha((a.clamp(0.0, 1.0) * 100_000.0).round() as i32));
    }
    c
}

fn c32(c: &ColorRef, sc: &ColorScheme) -> Color32 {
    theme::to_color32(c.resolve(sc, None))
}

const DIRECTIONS_LINEAR: [(&str, f64); 8] =
    [("→", 0.0), ("↘", 45.0), ("↓", 90.0), ("↙", 135.0), ("←", 180.0), ("↖", 225.0), ("↑", 270.0), ("↗", 315.0)];
const DIRECTIONS_PATH: [(&str, [f64; 4]); 5] = [
    ("From center", [0.5, 0.5, 0.5, 0.5]),
    ("From top left", [0.0, 0.0, 1.0, 1.0]),
    ("From top right", [1.0, 0.0, 0.0, 1.0]),
    ("From bottom left", [0.0, 1.0, 1.0, 0.0]),
    ("From bottom right", [1.0, 1.0, 0.0, 0.0]),
];

enum DirectionGlyph {
    Linear(usize),
    Focus(usize),
}

const LINEAR_ICONS: [DirectionGlyph; 8] = [
    DirectionGlyph::Linear(0),
    DirectionGlyph::Linear(1),
    DirectionGlyph::Linear(2),
    DirectionGlyph::Linear(3),
    DirectionGlyph::Linear(4),
    DirectionGlyph::Linear(5),
    DirectionGlyph::Linear(6),
    DirectionGlyph::Linear(7),
];
const PATH_ICONS: [DirectionGlyph; 5] =
    [DirectionGlyph::Focus(0), DirectionGlyph::Focus(1), DirectionGlyph::Focus(2), DirectionGlyph::Focus(3), DirectionGlyph::Focus(4)];

impl craft::ui::contract::MemoProps for DirectionGlyph {
    fn key(&self, key: &mut craft::ui::contract::MemoKey) {
        match self {
            Self::Linear(i) => {
                key.write_u32(0);
                key.feed_hash(i);
            }
            Self::Focus(i) => {
                key.write_u32(1);
                key.feed_hash(i);
            }
        }
    }
}

impl Glyph for DirectionGlyph {
    fn paint(&self, painter: &egui::Painter, tokens: &craft::ui::style::UiTokens, rect: Rect, color: Color32, _: bool) {
        let stroke = egui::Stroke::new(tokens.stroke.thin, color);
        match self {
            Self::Linear(i) => {
                let angle = DIRECTIONS_LINEAR[*i].1.to_radians() as f32;
                let direction = vec2(angle.cos(), angle.sin());
                let side = vec2(-direction.y, direction.x);
                let length = rect.width().min(rect.height()) * 0.35;
                let tip = rect.center() + direction * length;
                painter.line_segment([rect.center() - direction * length, tip], stroke);
                for sign in [-1.0, 1.0] {
                    painter.line_segment([tip, tip - direction * length * 0.5 + side * length * 0.5 * sign], stroke);
                }
            }
            Self::Focus(i) => {
                let focus = DIRECTIONS_PATH[*i].1;
                let inset = rect.shrink(rect.width().min(rect.height()) * 0.2);
                painter.rect_stroke(inset, CornerRadius::ZERO, stroke, egui::StrokeKind::Inside);
                let point = inset.min + vec2(inset.width() * focus[0] as f32, inset.height() * focus[1] as f32);
                painter.circle_filled(point, rect.width().min(rect.height()) * 0.12, color);
            }
        }
    }
}

/// The Direction row: a button per direction, the chosen one on, wrapping onto a second line where the pane is narrow;
/// returns the index of a direction picked that is not the chosen one.
fn directions(ui: &mut Ui, glyphs: &'static [DirectionGlyph], names: &[Label], selected: Option<usize>) -> Option<usize> {
    let mut field = Field::new(Word::plain(tl!("Direction"))).show(ui, |ui, _| {
        let mut row = Row::new().wrap(true).show(ui, |ui, _| {
            let mut picked = None;
            for (i, (glyph, name)) in glyphs.iter().zip(names).enumerate() {
                let button = IconButton::new(IconSpec::glyph(glyph)).label(name.clone()).selected(selected == Some(i)).id_salt(i).show(ui);
                if clicked(&button) && selected != Some(i) {
                    picked = Some(i);
                }
            }
            picked
        });
        row.settle(|_, picked| picked.take()).flatten()
    });
    field.settle(|_, picked| picked.take()).flatten()
}

/// The editor for `g`; returns the new gradient when the user changed something.
pub(crate) fn gradient_editor(app: &mut crate::SlideApp, ui: &mut Ui, label: &str, g: &Gradient) -> Option<Gradient> {
    let scheme = app.color_scheme();
    let sc = &scheme;
    let mut out: Option<Gradient> = None;

    // Preset variations of the first stop's colour.
    let base = g.stops.first().map(|s| s.color.clone()).unwrap_or(ColorRef::scheme(SchemeSlot::Accent1));
    let mut light = base.clone();
    light.mods.push(ColorTransform::LumMod(40_000));
    light.mods.push(ColorTransform::LumOff(60_000));
    let mut dark = base.clone();
    dark.mods.push(ColorTransform::LumMod(50_000));
    let variants: Vec<Gradient> = vec![
        default_gradient(base.clone(), 90.0),
        Gradient {
            stops: vec![GradientStop { pos: 0.0, color: light.clone() }, GradientStop { pos: 1.0, color: base.clone() }],
            ..default_gradient(base.clone(), 90.0)
        },
        Gradient {
            stops: vec![GradientStop { pos: 0.0, color: base.clone() }, GradientStop { pos: 1.0, color: dark.clone() }],
            ..default_gradient(base.clone(), 0.0)
        },
        Gradient {
            stops: vec![
                GradientStop { pos: 0.0, color: light.clone() },
                GradientStop { pos: 0.5, color: base.clone() },
                GradientStop { pos: 1.0, color: dark.clone() },
            ],
            ..default_gradient(base.clone(), 45.0)
        },
        Gradient {
            tile: [0.0; 4],
            stops: vec![GradientStop { pos: 0.0, color: light }, GradientStop { pos: 1.0, color: dark }],
            shape: GradientShape::Path { path: "circle".into(), focus: [0.5, 0.5, 0.5, 0.5] },
            rotate_with_shape: true,
            flip: None,
        },
        Gradient {
            stops: vec![GradientStop { pos: 0.0, color: base.clone() }, GradientStop { pos: 1.0, color: with_alpha(base, 0.0) }],
            ..default_gradient(ColorRef::scheme(SchemeSlot::Accent1), 90.0)
        },
    ];
    let preset_names =
        ["Color to dark", "Light to color", "Color to shade", "Light through color to shade", "Radial light to shade", "Color to transparent"];
    let presets: Vec<_> = preset_names.into_iter().enumerate().map(|(i, name)| (i, Word::plain(name).into())).collect();
    let mut grid = Field::new(Word::plain(tl!("Preset gradients"))).layout(FieldLayout::Above).show(ui, |ui, _| {
        preset_grid(ui, tl!("Preset gradients"), &presets, None, ThumbAspect::new(17, 11), |cx, rect, i| {
            let stops: Vec<_> = variants[*i].stops.iter().map(|s| (s.pos as f32, c32(&s.color, sc).into())).collect();
            cx.checker(rect);
            cx.ramp(rect, CornerRadius::ZERO, &stops, craft::behavior::Axis::X);
        })
    });
    if let Some(i) = grid.settle(|_, picked| picked.take()).flatten() {
        let mut preset = variants[i].clone();
        preset.rotate_with_shape = g.rotate_with_shape;
        out = Some(preset);
    }

    let kind = match &g.shape {
        GradientShape::Linear { .. } => "Linear",
        GradientShape::Path { path, .. } if path == "rect" => "Rectangular",
        GradientShape::Path { path, .. } if path == "shape" => "Path",
        GradientShape::Path { .. } => "Radial",
    };
    let types: Vec<_> = ["Linear", "Radial", "Rectangular", "Path"].into_iter().map(|k| Entry::new(k, Word::plain(k))).collect();
    let mut type_field = Field::new(Word::plain(tl!("Type")))
        .show(ui, |ui, _| Select::new(Word::plain(tl!("Type")), Bind::given(kind), &types).show(ui).events.committed().copied());
    if let Some(k) = type_field.settle(|_, value| value.take()).flatten().filter(|k| *k != kind) {
        let focus = match &g.shape {
            GradientShape::Path { focus, .. } => *focus,
            _ => [0.5; 4],
        };
        let shape = match k {
            "Linear" => GradientShape::Linear { angle: 90.0, scaled: false },
            "Rectangular" => GradientShape::Path { path: "rect".into(), focus },
            "Path" => GradientShape::Path { path: "shape".into(), focus },
            _ => GradientShape::Path { path: "circle".into(), focus },
        };
        out = Some(Gradient { shape, ..g.clone() });
    }
    match &g.shape {
        GradientShape::Linear { angle, scaled } => {
            let names: Vec<_> = DIRECTIONS_LINEAR.iter().map(|(_, a)| Label::from(format!("{a}°"))).collect();
            let selected = DIRECTIONS_LINEAR.iter().position(|(_, a)| (angle - a).abs() < 0.5);
            if let Some(i) = directions(ui, &LINEAR_ICONS, &names, selected) {
                out = Some(Gradient { shape: GradientShape::Linear { angle: DIRECTIONS_LINEAR[i].1, scaled: *scaled }, ..g.clone() });
            }
            let mut field = Field::new(Word::plain(tl!("Angle"))).show(ui, |ui, _| {
                NumberField::new(Word::plain(tl!("Angle")), Bind::given(Some(*angle)))
                    .unit_kind(UnitKind::Degrees)
                    .step(15.0)
                    .step_arrows(StepArrows::Trailing)
                    .show(ui)
                    .events
                    .committed()
                    .copied()
                    .flatten()
            });
            if let Some(a) = field.settle(|_, value| value.take()).flatten() {
                out = Some(Gradient { shape: GradientShape::Linear { angle: a.rem_euclid(360.0), scaled: *scaled }, ..g.clone() });
            }
        }
        GradientShape::Path { path, focus } => {
            let names: Vec<_> = DIRECTIONS_PATH.iter().map(|(name, _)| Label::from(Word::plain(name))).collect();
            let selected = DIRECTIONS_PATH.iter().position(|(_, f)| focus.iter().zip(f).all(|(a, b)| (a - b).abs() < 1e-3));
            if let Some(i) = directions(ui, &PATH_ICONS, &names, selected) {
                out = Some(Gradient { shape: GradientShape::Path { path: path.clone(), focus: DIRECTIONS_PATH[i].1 }, ..g.clone() });
            }
        }
    }

    let mut stops = to_stops(g, sc);
    let editor = GradientEditor::<()>::new(label.to_owned(), Bind::bound(&mut stops))
        .rules(StopRules::new(StopRows::Combined).stops(2, 10))
        .midpoints(false)
        .fields(true)
        .stop_fields(StopFields::Transparency)
        .show(ui);
    if let Some(edited) = editor.edit.events.committed() {
        out = Some(from_stops(edited, g));
    }
    // The bar emits requests only in the receiving pass (gradient/editor.rs); a rerun reuses no input.
    if let Some(request) = editor.color_requested
        && let Some(rect) = request.rect
    {
        app.fill_editor.stop = Some((request.index, rect));
    }
    stop_menu(app, ui, label, g, &mut out);
    out.filter(|edited| edited != g)
}

/// The gallery names of the DrawingML preset patterns.
const PATTERN_LABELS: [(&str, &str); 54] = [
    ("pct5", "5%"),
    ("pct10", "10%"),
    ("pct20", "20%"),
    ("pct25", "25%"),
    ("pct30", "30%"),
    ("pct40", "40%"),
    ("pct50", "50%"),
    ("pct60", "60%"),
    ("pct70", "70%"),
    ("pct75", "75%"),
    ("pct80", "80%"),
    ("pct90", "90%"),
    ("horz", "Horizontal"),
    ("vert", "Vertical"),
    ("ltHorz", "Light horizontal"),
    ("ltVert", "Light vertical"),
    ("dkHorz", "Dark horizontal"),
    ("dkVert", "Dark vertical"),
    ("narHorz", "Narrow horizontal"),
    ("narVert", "Narrow vertical"),
    ("dashHorz", "Dashed horizontal"),
    ("dashVert", "Dashed vertical"),
    ("cross", "Cross"),
    ("dnDiag", "Downward diagonal"),
    ("upDiag", "Upward diagonal"),
    ("ltDnDiag", "Light downward diagonal"),
    ("ltUpDiag", "Light upward diagonal"),
    ("dkDnDiag", "Dark downward diagonal"),
    ("dkUpDiag", "Dark upward diagonal"),
    ("wdDnDiag", "Wide downward diagonal"),
    ("wdUpDiag", "Wide upward diagonal"),
    ("dashDnDiag", "Dashed downward diagonal"),
    ("dashUpDiag", "Dashed upward diagonal"),
    ("diagCross", "Diagonal cross"),
    ("smCheck", "Small checkerboard"),
    ("lgCheck", "Large checkerboard"),
    ("smGrid", "Small grid"),
    ("lgGrid", "Large grid"),
    ("dotGrid", "Dotted grid"),
    ("smConfetti", "Small confetti"),
    ("lgConfetti", "Large confetti"),
    ("horzBrick", "Horizontal brick"),
    ("diagBrick", "Diagonal brick"),
    ("solidDmnd", "Solid diamond"),
    ("openDmnd", "Outlined diamond"),
    ("dotDmnd", "Dotted diamond"),
    ("plaid", "Plaid"),
    ("sphere", "Sphere"),
    ("weave", "Weave"),
    ("divot", "Divot"),
    ("shingle", "Shingle"),
    ("wave", "Wave"),
    ("trellis", "Trellis"),
    ("zigZag", "Zig zag"),
];

/// The presets the gallery offers, in its 6 rows of 8. `horz`, `vert`, `cross`, `dnDiag`, `upDiag`
/// and `diagCross` are left out, as in PowerPoint's gallery; a fill using one still draws.
const PATTERN_GALLERY: [&str; 48] = [
    "pct5",
    "pct10",
    "pct20",
    "pct25",
    "pct30",
    "pct40",
    "pct50",
    "pct60",
    "pct70",
    "pct75",
    "pct80",
    "pct90",
    "ltDnDiag",
    "ltUpDiag",
    "dkDnDiag",
    "dkUpDiag",
    "wdDnDiag",
    "wdUpDiag",
    "ltVert",
    "ltHorz",
    "narVert",
    "narHorz",
    "dkVert",
    "dkHorz",
    "dashDnDiag",
    "dashUpDiag",
    "dashHorz",
    "dashVert",
    "smConfetti",
    "lgConfetti",
    "zigZag",
    "wave",
    "diagBrick",
    "horzBrick",
    "weave",
    "plaid",
    "divot",
    "dotGrid",
    "dotDmnd",
    "shingle",
    "trellis",
    "sphere",
    "smGrid",
    "lgGrid",
    "smCheck",
    "lgCheck",
    "openDmnd",
    "solidDmnd",
];

/// The presets the pattern gallery offers, in gallery order.
pub fn pattern_gallery() -> impl Iterator<Item = &'static str> {
    PATTERN_GALLERY.into_iter()
}

/// The name the gallery shows for preset `name` (the preset itself when it has none).
pub fn pattern_label(name: &str) -> &str {
    PATTERN_LABELS.iter().find(|(n, _)| *n == name).map_or(name, |(_, l)| l)
}

/// The command parameter for `pt` (`shape.fill {pattern}` / `design.background {pattern}`).
pub fn pattern_json(pt: &PatternFill) -> Value {
    json!({"preset": pt.preset, "fg": cref_param(&pt.fg), "bg": cref_param(&pt.bg)})
}

/// Paint preset `name` into `r`, two points per pattern cell.
fn paint_pattern(p: &egui::Painter, r: Rect, name: &str, fg: Color32, bg: Color32) {
    const CELL: f32 = 2.0;
    p.rect_filled(r, CornerRadius::ZERO, bg);
    let tile = deckcraft_render::pattern_tile(name);
    let (nx, ny) = ((r.width() / CELL).floor().max(0.0) as usize, (r.height() / CELL).floor().max(0.0) as usize);
    for y in 0..ny {
        for x in 0..nx {
            if deckcraft_render::pattern_is_fg(&tile, x, y) {
                let min = r.min + vec2(x as f32 * CELL, y as f32 * CELL);
                p.rect_filled(Rect::from_min_size(min, vec2(CELL, CELL)), CornerRadius::ZERO, fg);
            }
        }
    }
}

/// The editor for `pt`: a gallery of the presets drawn in the current colors, then Foreground and
/// Background color menus. Returns the new pattern when the user changed something.
pub(crate) fn pattern_editor(app: &mut crate::SlideApp, ui: &mut Ui, p: &PatternFill) -> Option<PatternFill> {
    let (pt, scheme) = (p, app.color_scheme());
    let sc = &scheme;
    let mut out: Option<PatternFill> = None;
    let (fg, bg) = (c32(&pt.fg, sc), c32(&pt.bg, sc));
    let presets: Vec<_> = pattern_gallery().map(|name| (name.to_owned(), Word::plain(pattern_label(name)).into())).collect();
    let mut grid = Field::new(Word::plain(tl!("Pattern"))).layout(FieldLayout::Above).show(ui, |ui, _| {
        preset_grid(ui, tl!("Pattern"), &presets, Some(pt.preset.clone()), ThumbAspect::SQUARE, |cx, rect, name| {
            paint_pattern(&cx.painter, rect, name, fg, bg);
        })
    });
    if let Some(preset) = grid.settle(|_, picked| picked.take()).flatten().filter(|preset| preset != &pt.preset) {
        out = Some(PatternFill { preset, ..pt.clone() });
    }
    for (label, foreground, current) in [("Foreground", true, fg), ("Background", false, bg)] {
        let chip = Srgba::from(Rgba(current.to_srgba_unmultiplied()));
        color_row_showing(app, ui, if foreground { "pattern-foreground" } else { "pattern-background" }, label, chip, |_, picked| {
            if let Some(color) = picked {
                let pattern = out.get_or_insert_with(|| pt.clone());
                if foreground {
                    pattern.fg = color;
                } else {
                    pattern.bg = color;
                }
            }
        });
    }
    out.filter(|pattern| pattern != pt)
}

/// The open stop-colour popover: the stop and its marker's rect, which the popover hangs from. Delayed samples carry
/// their target in their answer key.
#[derive(Default)]
pub struct FillEditorState {
    stop: Option<(usize, Rect)>,
}

/// Converts a gradient to framework stops.
pub(crate) fn to_stops(g: &Gradient, sc: &ColorScheme) -> GradientStops {
    GradientStops::new(
        g.stops
            .iter()
            .enumerate()
            .map(|(i, stop)| {
                let color = stop.color.resolve(sc, None);
                let color = Srgba {
                    r: f32::from(color.r) / 255.0,
                    g: f32::from(color.g) / 255.0,
                    b: f32::from(color.b) / 255.0,
                    a: alpha_of(&stop.color) as f32,
                };
                ColorStop::new(stop.pos as f32, color).with_tag(i as u64 + 1)
            })
            .collect(),
    )
}

/// Applies framework stops while preserving other gradient settings.
pub(crate) fn from_stops(stops: &GradientStops, g: &Gradient) -> Gradient {
    let stops = stops
        .color
        .iter()
        .map(|stop| {
            let source = source_stop(stop.tag, g).or_else(|| {
                g.stops.iter().min_by(|a, b| (a.pos - f64::from(stop.location)).abs().total_cmp(&(b.pos - f64::from(stop.location)).abs()))
            });
            let color = source.map_or_else(|| ColorRef::scheme(SchemeSlot::Accent1), |s| s.color.clone());
            // An original stop whose opacity was not edited keeps its transforms in their original order.
            let unchanged = source_stop(stop.tag, g).is_some() && (alpha_of(&color) as f32 - stop.color.a).abs() < 1e-6;
            let color = if unchanged { color } else { with_alpha(color, f64::from(stop.color.a)) };
            GradientStop { pos: f64::from(stop.location), color }
        })
        .collect();
    Gradient { stops, ..g.clone() }
}

fn source_stop(tag: u64, g: &Gradient) -> Option<&GradientStop> {
    tag.checked_sub(1).and_then(|i| usize::try_from(i).ok()).and_then(|i| g.stops.get(i))
}

fn stop_menu(app: &mut crate::SlideApp, ui: &mut Ui, label: &str, g: &Gradient, out: &mut Option<Gradient>) {
    if craft::ui::runtime::measure::active(ui.ctx()) {
        return;
    }
    // The UI scope names the fill property; document, subject and value prevent delayed samples crossing targets.
    let prefix = format!("fill.gradient.{:?}.{label}:", ui.scope_id());
    let subject = app.session.active().map(|doc| (doc.uid, doc.current_slide().map(|s| s.id), doc.selection.target, doc.selection.shapes.clone()));
    let identity = format!("{prefix}{subject:?}:{g:?}:");
    let keys: Vec<_> = (0..g.stops.len()).map(|i| format!("{identity}{i}")).collect();
    // Answers are consumed in their receiving pass. A second pass has no drained answer to replay.
    app.host_answers.retain(|answer| !matches!(answer, HostAnswer::Eyedropper { key, .. } if key.starts_with(&prefix) && !keys.contains(key)));
    for (i, key) in keys.iter().enumerate() {
        if let Some(Some(color)) = take_color_answer(app, key) {
            recolor_stop(out, g, i, color);
            app.fill_editor.stop = None;
        }
    }
    let open = app.fill_editor.stop;
    if let Some((i, marker)) = open {
        let Some(key) = keys.get(i) else {
            app.fill_editor.stop = None;
            return;
        };
        // Hung from the marker, so the press of the double click that opened it is not a press outside.
        let mut menu = Popover::new(Word::plain("Stop color"), Bind::given(open.is_some()))
            .id_salt(label)
            .overlay(|overlay| overlay.anchor(Anchor::Rect(marker)))
            .show(ui, |ui, cx| color_menu(app, ui, cx, key, None));
        let picked = menu.settle(|_, value| value.take()).flatten();
        if let Some(Some(color)) = picked {
            recolor_stop(out, g, i, color);
            app.fill_editor.stop = None;
        }
        if menu.output.closed.is_some() {
            app.fill_editor.stop = None;
        }
    }
}

fn recolor_stop(out: &mut Option<Gradient>, g: &Gradient, i: usize, color: ColorRef) {
    if let Some(stop) = out.get_or_insert_with(|| g.clone()).stops.get_mut(i) {
        stop.color = with_alpha(color, alpha_of(&stop.color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    fn selected_gradient(h: &Harness<'_, crate::SlideApp>) -> Gradient {
        let shapes = h.state().session.active().unwrap().selected_shapes();
        let Some(deckcraft_model::Fill::Gradient(g)) = shapes[0].fill.clone() else { panic!("the shape keeps a gradient fill") };
        g
    }

    /// #2175: double-clicking a gradient stop selects it and opens its colour menu; a colour picked there colours that
    /// stop.
    #[test]
    fn double_clicking_a_stop_opens_its_color_menu() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let id = session.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 40.0, 120.0, 80.0]})).unwrap()["id"].clone();
        session.execute("edit.select", &json!({"ids": [id]})).unwrap();
        session.execute("shape.fill", &json!({"gradient": {"stops": [[0, "accent1"], [1, "accent2"]], "angle": 90}})).unwrap();
        let mut h = crate::test_harness::harness_with(
            session,
            crate::Services::default(),
            Harness::builder().with_size(vec2(1800.0, 1500.0)).with_step_dt(1.0 / 60.0),
            |_| {},
        );
        h.state_mut().ui.pane = Some("format".into());
        h.state_mut().ui.format_tab = "fill".into();
        h.run_steps(3);
        let before = selected_gradient(&h);
        assert!(h.query_by_label("Theme Colors").is_none(), "the menu starts closed");
        let stop = h.get_by_role_and_label(Role::GraphicsObject, "Color stop 2 of 2").rect().center();
        h.hover_at(stop);
        h.run_steps(1);
        for _ in 0..2 {
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton { pos: stop, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
                h.run_steps(1);
            }
        }
        h.run_steps(2);
        assert!(h.query_by_label("Theme Colors").is_some(), "the colour menu opened");
        h.get_by_label(SchemeSlot::Accent6.label()).click();
        h.run_steps(2);
        let after = selected_gradient(&h);
        assert_eq!(after.stops.len(), before.stops.len(), "no stop was added");
        assert_ne!(after.stops[1].color, before.stops[1].color, "the double-clicked stop took the colour");
        assert_eq!(after.stops[1].color, ColorRef::scheme(SchemeSlot::Accent6));
        assert_eq!(after.stops[0].color, before.stops[0].color, "the other stop keeps its colour");
    }

    #[test]
    fn gradient_json_retains_flip_mode() {
        let gradient = Gradient {
            stops: vec![],
            shape: GradientShape::Linear { angle: 90.0, scaled: false },
            flip: Some(GradientFlip::Xy),
            rotate_with_shape: true,
            tile: [0.0; 4],
        };
        assert_eq!(gradient_json(&gradient).get("flip"), Some(&json!("xy")));
    }

    /// Colors whose transforms an object-key form loses: one without a value, a repeated one, two in
    /// an order that is not alphabetical, and a system color that is not opaque.
    fn transformed_colors() -> Vec<ColorRef> {
        let preset = |name: &str| ColorRef { base: deckcraft_model::ColorBase::Preset { name: name.into() }, mods: vec![] };
        vec![
            preset("red").with(ColorTransform::Inv),
            preset("red").with(ColorTransform::Inv).with(ColorTransform::Inv),
            ColorRef::scheme(SchemeSlot::Accent2).with(ColorTransform::LumOff(20_000)).with(ColorTransform::LumMod(50_000)),
            ColorRef {
                base: deckcraft_model::ColorBase::System { name: "window".into(), last: deckcraft_color::Rgba::rgba(0xF0, 0xF0, 0xF0, 0x80) },
                mods: vec![],
            },
        ]
    }

    fn deck_with_shape() -> (deckcraft_engine::Session, deckcraft_model::ShapeId) {
        let mut s = deckcraft_engine::Session::with_new();
        let r = s.execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0]})).unwrap();
        let id = r.get("id").and_then(Value::as_u64).unwrap();
        s.execute("edit.select", &json!({"ids": [id]})).unwrap();
        (s, deckcraft_model::ShapeId(u32::try_from(id).unwrap()))
    }

    fn shape_fill(s: &deckcraft_engine::Session, id: deckcraft_model::ShapeId) -> deckcraft_model::Fill {
        s.active().unwrap().shape(id).unwrap().fill.clone().unwrap()
    }

    fn background_fill(s: &deckcraft_engine::Session) -> deckcraft_model::Fill {
        match &s.active().unwrap().doc.slides[0].background {
            Some(deckcraft_model::Background::Fill { fill }) => fill.clone(),
            other => panic!("expected a fill background, got {other:?}"),
        }
    }

    #[test]
    fn gradient_json_keeps_the_transforms_of_every_stop_color() {
        for color in transformed_colors() {
            let g = Gradient {
                stops: vec![GradientStop { pos: 0.0, color: color.clone() }, GradientStop { pos: 1.0, color: ColorRef::scheme(SchemeSlot::Bg1) }],
                shape: GradientShape::Linear { angle: 90.0, scaled: false },
                flip: None,
                rotate_with_shape: true,
                tile: [0.0; 4],
            };
            let (mut s, id) = deck_with_shape();
            s.execute("shape.fill", &json!({"gradient": gradient_json(&g)})).unwrap();
            let deckcraft_model::Fill::Gradient(on_shape) = shape_fill(&s, id) else { panic!("gradient fill") };
            assert_eq!(on_shape.stops[0].color, color, "shape: {}", gradient_json(&g));
            s.execute("design.background", &json!({"gradient": gradient_json(&g)})).unwrap();
            let deckcraft_model::Fill::Gradient(on_slide) = background_fill(&s) else { panic!("gradient background") };
            assert_eq!(on_slide.stops[0].color, color, "background: {}", gradient_json(&g));
        }
    }

    #[test]
    fn pattern_json_keeps_the_transforms_of_both_colors() {
        let colors = transformed_colors();
        for pair in colors.windows(2) {
            let pt = PatternFill { preset: "pct25".into(), fg: pair[0].clone(), bg: pair[1].clone() };
            let (mut s, id) = deck_with_shape();
            s.execute("shape.fill", &json!({"pattern": pattern_json(&pt)})).unwrap();
            assert_eq!(shape_fill(&s, id), deckcraft_model::Fill::Pattern(pt.clone()), "shape: {}", pattern_json(&pt));
            s.execute("design.background", &json!({"pattern": pattern_json(&pt)})).unwrap();
            assert_eq!(background_fill(&s), deckcraft_model::Fill::Pattern(pt.clone()), "background: {}", pattern_json(&pt));
        }
    }

    #[test]
    fn cref_param_keeps_the_transforms_of_a_solid_background_and_fill() {
        for color in transformed_colors() {
            let (mut s, id) = deck_with_shape();
            s.execute("design.background", &json!({"color": cref_param(&color)})).unwrap();
            assert_eq!(background_fill(&s), deckcraft_model::Fill::solid(color.clone()), "background: {}", cref_param(&color));
            s.execute("shape.fill", &json!({"color": cref_param(&color)})).unwrap();
            assert_eq!(shape_fill(&s, id), deckcraft_model::Fill::solid(color.clone()), "shape: {}", cref_param(&color));
        }
    }

    #[test]
    fn gradient_stops_round_trip_keeps_scheme_colours_and_alpha() {
        let mut scheme_color = ColorRef::scheme(SchemeSlot::Accent2);
        scheme_color.mods.push(ColorTransform::LumMod(60_000));
        let g = Gradient {
            stops: vec![
                GradientStop { pos: 0.0, color: with_alpha(scheme_color.clone(), 0.4) },
                GradientStop { pos: 1.0, color: with_alpha(ColorRef::rgb(deckcraft_color::Rgba::rgb(10, 40, 80)), 0.7) },
            ],
            shape: GradientShape::Path { path: "rect".into(), focus: [0.0, 0.0, 1.0, 1.0] },
            flip: Some(GradientFlip::Xy),
            tile: [0.1, 0.2, 0.3, 0.4],
            rotate_with_shape: false,
        };
        let mut stops = to_stops(&g, &deckcraft_model::Theme::default().colors);
        assert_eq!(from_stops(&stops, &g), g);
        stops.color.swap(0, 1);
        stops.color[0].location = 0.0;
        stops.color[0].color.a = 1.0;
        stops.color[1].location = 1.0;
        stops.color[1].color.a = 0.25;
        let added = ColorStop::new(0.8, stops.color[1].color);
        stops.color.insert(1, added);
        let result = from_stops(&stops, &g);
        assert_eq!(result.stops[0].color, with_alpha(g.stops[1].color.clone(), 1.0));
        assert!(!result.stops[0].color.mods.iter().any(|m| matches!(m, ColorTransform::Alpha(_))));
        assert_eq!(result.stops[2].color, with_alpha(scheme_color, 0.25));
        assert_eq!(result.stops[1].color, with_alpha(g.stops[1].color.clone(), f64::from(added.color.a)));
        assert_eq!(Gradient { stops: g.stops.clone(), ..result }, g);
    }

    #[test]
    fn gradient_stops_round_trip_keeps_the_order_of_alpha_transforms() {
        let mut color = ColorRef::scheme(SchemeSlot::Accent1);
        color.mods = vec![ColorTransform::Alpha(50_000), ColorTransform::AlphaMod(80_000), ColorTransform::LumMod(60_000)];
        let g = Gradient {
            stops: vec![
                GradientStop { pos: 0.0, color: color.clone() },
                GradientStop { pos: 1.0, color: ColorRef::rgb(deckcraft_color::Rgba::rgb(10, 40, 80)) },
            ],
            shape: GradientShape::Linear { angle: 0.0, scaled: false },
            flip: None,
            tile: [0.0, 0.0, 0.0, 0.0],
            rotate_with_shape: true,
        };
        let stops = to_stops(&g, &deckcraft_model::Theme::default().colors);
        assert_eq!(from_stops(&stops, &g), g);
    }
}
