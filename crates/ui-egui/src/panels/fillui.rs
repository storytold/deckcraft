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

use super::color_row::{color_menu_in, color_row_showing, take_color_answer};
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

/// `c` with the opacity that `like` draws with in `sc`, replacing every alpha it had. A color
/// that already draws with that opacity is returned unchanged.
fn with_alpha_of(mut c: ColorRef, like: &ColorRef, sc: &EditedScheme) -> ColorRef {
    let a = sc.resolve(like).a;
    if sc.resolve(&c).a != a {
        c.set_alpha(f64::from(a) / 255.0);
    }
    c
}

/// The transparency (0–100) that `c` draws with in `sc`, as [`to_stops`] shows it.
#[cfg(test)]
fn drawn_transparency(c: &ColorRef, sc: &EditedScheme) -> f32 {
    ((1.0 - f64::from(sc.resolve(c).a) / 255.0) * 100.0) as f32
}

/// The colors of the page a gradient is edited on: its theme `raw`, the color map that routes
/// `bg1`, `tx1`, `bg2` and `tx2` to theme slots, and `shown`, the theme with that map applied for
/// the swatch grid. A direct `lt1`, `dk1`, `lt2` or `dk2` color resolves in `raw`, so the map
/// changes only the four alias slots.
pub(crate) struct EditedScheme {
    pub(crate) shown: ColorScheme,
    pub(crate) raw: ColorScheme,
    pub(crate) map: Vec<(String, String)>,
}

impl EditedScheme {
    /// A scheme with the default color map.
    pub(crate) fn plain(scheme: ColorScheme) -> Self {
        Self { shown: scheme.clone(), raw: scheme, map: Vec::new() }
    }

    fn resolve(&self, c: &ColorRef) -> deckcraft_color::Rgba {
        let mut c = c.clone();
        if let deckcraft_model::ColorBase::Scheme { slot } = &mut c.base
            && matches!(slot, SchemeSlot::Bg1 | SchemeSlot::Tx1 | SchemeSlot::Bg2 | SchemeSlot::Tx2)
        {
            *slot = deckcraft_model::map_slot(&self.map, *slot);
        }
        c.resolve(&self.raw, None)
    }
}

/// `c` with `transparency` (0–1), replacing every alpha it had.
fn with_transparency(mut c: ColorRef, transparency: f64) -> ColorRef {
    c.set_alpha(1.0 - transparency);
    c
}

fn c32(c: &ColorRef, sc: &EditedScheme) -> Color32 {
    theme::to_color32(sc.resolve(c))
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
    let mut field = Field::new(Word::plain("Direction")).show(ui, |ui, _| {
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
    let scheme = app.edited_color_scheme();
    gradient_editor_in_scheme(app, ui, label, g, &scheme)
}

/// Like [`gradient_editor`], resolving the stops in `sc`.
pub(crate) fn gradient_editor_in_scheme(app: &mut crate::SlideApp, ui: &mut Ui, label: &str, g: &Gradient, sc: &EditedScheme) -> Option<Gradient> {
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
            stops: vec![GradientStop { pos: 0.0, color: base.clone() }, GradientStop { pos: 1.0, color: with_transparency(base, 1.0) }],
            ..default_gradient(ColorRef::scheme(SchemeSlot::Accent1), 90.0)
        },
    ];
    let preset_names =
        ["Color to dark", "Light to color", "Color to shade", "Light through color to shade", "Radial light to shade", "Color to transparent"];
    let presets: Vec<_> = preset_names.into_iter().enumerate().map(|(i, name)| (i, Word::plain(name).into())).collect();
    let mut grid = Field::new(Word::plain("Preset gradients")).layout(FieldLayout::Above).show(ui, |ui, _| {
        preset_grid(ui, "Preset gradients", &presets, None, ThumbAspect::new(17, 11), |cx, rect, i| {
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
    let mut type_field = Field::new(Word::plain("Type"))
        .show(ui, |ui, _| Select::new(Word::plain("Type"), Bind::given(kind), &types).show(ui).events.committed().copied());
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
            let mut field = Field::new(Word::plain("Angle")).show(ui, |ui, _| {
                NumberField::new(Word::plain("Angle"), Bind::given(Some(*angle)))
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
        out = Some(from_stops(edited, g, sc));
    }
    // The bar emits requests only in the receiving pass (gradient/editor.rs); a rerun reuses no input.
    if let Some(request) = editor.color_requested
        && let Some(rect) = request.rect
    {
        app.fill_editor.stop = Some((request.index, rect));
    }
    stop_menu(app, ui, label, g, sc, &mut out);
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
    let (pt, scheme) = (p, EditedScheme::plain(app.color_scheme()));
    let sc = &scheme;
    let mut out: Option<PatternFill> = None;
    let (fg, bg) = (c32(&pt.fg, sc), c32(&pt.bg, sc));
    let presets: Vec<_> = pattern_gallery().map(|name| (name.to_owned(), Word::plain(pattern_label(name)).into())).collect();
    let mut grid = Field::new(Word::plain("Pattern")).layout(FieldLayout::Above).show(ui, |ui, _| {
        preset_grid(ui, "Pattern", &presets, Some(pt.preset.clone()), ThumbAspect::SQUARE, |cx, rect, name| {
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

/// Converts a gradient to framework stops. Each stop's transparency is the alpha it draws with in
/// `sc`: an RGB alpha byte, `alpha`, `alphaMod` and `alphaOff`, and the alpha of its theme color.
pub(crate) fn to_stops(g: &Gradient, sc: &EditedScheme) -> GradientStops {
    GradientStops::new(
        g.stops
            .iter()
            .enumerate()
            .map(|(i, stop)| {
                let color = sc.resolve(&stop.color);
                let color = Srgba {
                    r: f32::from(color.r) / 255.0,
                    g: f32::from(color.g) / 255.0,
                    b: f32::from(color.b) / 255.0,
                    a: f32::from(color.a) / 255.0,
                };
                ColorStop::new(stop.pos as f32, color).with_tag(i as u64 + 1)
            })
            .collect(),
    )
}

/// Applies framework stops while preserving other gradient settings. A stop whose transparency
/// changed has every alpha of its color replaced; a stop that draws with the alpha it shows keeps
/// its color as it is.
pub(crate) fn from_stops(stops: &GradientStops, g: &Gradient, sc: &EditedScheme) -> Gradient {
    let stops = stops
        .color
        .iter()
        .map(|stop| {
            let source = source_stop(stop.tag, g).or_else(|| {
                g.stops.iter().min_by(|a, b| (a.pos - f64::from(stop.location)).abs().total_cmp(&(b.pos - f64::from(stop.location)).abs()))
            });
            let color = source.map_or_else(|| ColorRef::scheme(SchemeSlot::Accent1), |s| s.color.clone());
            let a = f64::from(stop.color.a).clamp(0.0, 1.0);
            let color = if sc.resolve(&color).a == (a * 255.0).round() as u8 { color } else { with_transparency(color, 1.0 - a) };
            GradientStop { pos: f64::from(stop.location), color }
        })
        .collect();
    Gradient { stops, ..g.clone() }
}

fn source_stop(tag: u64, g: &Gradient) -> Option<&GradientStop> {
    tag.checked_sub(1).and_then(|i| usize::try_from(i).ok()).and_then(|i| g.stops.get(i))
}

fn stop_menu(app: &mut crate::SlideApp, ui: &mut Ui, label: &str, g: &Gradient, sc: &EditedScheme, out: &mut Option<Gradient>) {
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
            recolor_stop(out, g, i, color, sc);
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
            .show(ui, |ui, cx| color_menu_in(app, ui, cx, key, None, &sc.shown));
        let picked = menu.settle(|_, value| value.take()).flatten();
        if let Some(Some(color)) = picked {
            recolor_stop(out, g, i, color, sc);
            app.fill_editor.stop = None;
        }
        if menu.output.closed.is_some() {
            app.fill_editor.stop = None;
        }
    }
}

/// A color picked for stop `i` draws with the opacity the stop drew with.
fn recolor_stop(out: &mut Option<Gradient>, g: &Gradient, i: usize, color: ColorRef, sc: &EditedScheme) {
    if let Some(stop) = out.get_or_insert_with(|| g.clone()).stops.get_mut(i) {
        stop.color = with_alpha_of(color, &stop.color, sc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    /// `c` with its `alpha` transforms replaced by one for `a`, none when `a` is opaque.
    fn with_alpha(mut c: ColorRef, a: f64) -> ColorRef {
        c.mods.retain(|m| !matches!(m, ColorTransform::Alpha(_)));
        if a < 0.999 {
            c.mods.push(ColorTransform::Alpha((a.clamp(0.0, 1.0) * 100_000.0).round() as i32));
        }
        c
    }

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
        let sc = EditedScheme::plain(deckcraft_model::Theme::default().colors);
        let mut stops = to_stops(&g, &sc);
        assert_eq!(from_stops(&stops, &g, &sc), g);
        stops.color.swap(0, 1);
        stops.color[0].location = 0.0;
        stops.color[0].color.a = 1.0;
        stops.color[1].location = 1.0;
        stops.color[1].color.a = 0.25;
        let added = ColorStop::new(0.8, stops.color[1].color);
        stops.color.insert(1, added);
        let result = from_stops(&stops, &g, &sc);
        assert_eq!(result.stops[0].color, with_alpha(g.stops[1].color.clone(), 1.0));
        assert!(!result.stops[0].color.mods.iter().any(|m| matches!(m, ColorTransform::Alpha(_))));
        assert_eq!(result.stops[2].color, with_alpha(scheme_color, 0.25));
        assert_eq!(result.stops[1].color, with_alpha(g.stops[1].color.clone(), f64::from(added.color.a)));
        assert_eq!(Gradient { stops: g.stops.clone(), ..result }, g);
    }

    /// A stop's Transparency replaces every alpha its color had, and the stop bar shows that alpha.
    #[test]
    fn stop_transparency_replaces_every_alpha_of_the_color() {
        use deckcraft_color::Rgba;
        let sc = ColorScheme::new("Test", [Rgba::BLACK; 12]);
        let red = || ColorRef::rgb(Rgba::rgb(255, 0, 0));
        let mut failures = vec![];
        for c in
            [ColorRef::rgb(Rgba::rgba(255, 0, 0, 128)), red().with(ColorTransform::AlphaMod(50000)), red().with(ColorTransform::AlphaOff(-50000))]
        {
            let shown = drawn_transparency(&c, &EditedScheme::plain(sc.clone()));
            if (shown - (1.0 - 128.0 / 255.0) * 100.0).abs() > 1.0 {
                failures.push(format!("{c:?}: the slider shows {shown}%"));
            }
            for (t, a) in [(0.0, 255), (0.25, 191)] {
                let drawn = with_transparency(c.clone(), t).resolve(&sc, None).a;
                if drawn != a {
                    failures.push(format!("{c:?}: {t} draws alpha {drawn}, not {a}"));
                }
            }
            // The stop bar shows the same alpha, and a change there replaces every alpha too.
            let g = Gradient {
                stops: vec![GradientStop { pos: 0.0, color: c.clone() }, GradientStop { pos: 1.0, color: red() }],
                ..default_gradient(red(), 90.0)
            };
            let plain = EditedScheme::plain(sc.clone());
            let mut stops = to_stops(&g, &plain);
            if (stops.color[0].color.a - 128.0 / 255.0).abs() > 0.002 {
                failures.push(format!("{c:?}: the stop bar shows alpha {}", stops.color[0].color.a));
            }
            stops.color[0].color.a = 1.0;
            let drawn = from_stops(&stops, &g, &plain).stops[0].color.resolve(&sc, None).a;
            if drawn != 255 {
                failures.push(format!("{c:?}: an opaque stop draws alpha {drawn}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// An edit sends every stop of the gradient, so each stop's parameter keeps the alpha byte of
    /// its RGB color.
    #[test]
    fn gradient_json_keeps_the_alpha_byte_of_every_stop() {
        use deckcraft_color::Rgba;
        let half = Rgba::rgba(255, 0, 0, 128);
        let g = Gradient {
            stops: vec![
                GradientStop { pos: 0.0, color: ColorRef::rgb(half) },
                GradientStop { pos: 1.0, color: ColorRef::rgb(half).with(ColorTransform::LumMod(60_000)) },
            ],
            ..default_gradient(ColorRef::scheme(SchemeSlot::Accent1), 90.0)
        };
        let stops = gradient_json(&g)["stops"].clone();
        assert_eq!(stops, json!([[0.0, "#FF000080"], [1.0, {"rgb": "#FF000080", "lumMod": 60_000}]]));
        assert_eq!(Rgba::from_hex("#FF000080"), Some(half));
    }

    /// A color picked for an opaque stop is stored as picked, with no added `alpha`.
    #[test]
    fn a_color_picked_for_an_opaque_stop_gets_no_alpha() {
        let sc = EditedScheme::plain(deckcraft_model::Theme::default().colors);
        let picked = with_alpha_of(ColorRef::scheme(SchemeSlot::Accent6), &ColorRef::scheme(SchemeSlot::Accent2), &sc);
        assert_eq!(picked, ColorRef::scheme(SchemeSlot::Accent6));
        let half_stop = ColorRef::scheme(SchemeSlot::Accent2).with(ColorTransform::Alpha(50_000));
        let half = with_alpha_of(ColorRef::scheme(SchemeSlot::Accent6), &half_stop, &sc);
        assert_eq!(sc.resolve(&half).a, sc.resolve(&half_stop).a);
    }

    /// A stop whose theme color has an alpha byte in the scheme: the Transparency slider starts at
    /// the transparency the stop draws with, and a color picked for it draws with that opacity.
    #[test]
    fn a_stop_keeps_the_opacity_its_scheme_color_draws_with() {
        use deckcraft_color::Rgba;
        let mut colors = deckcraft_model::Theme::default().colors;
        colors.set(SchemeSlot::Accent2, Rgba::rgba(0, 128, 255, 128));
        let sc = EditedScheme::plain(colors);
        let stop = ColorRef::scheme(SchemeSlot::Accent2);
        assert!((drawn_transparency(&stop, &sc) - 49.8).abs() < 0.1, "the slider starts at {}", drawn_transparency(&stop, &sc));
        let picked = with_alpha_of(ColorRef::scheme(SchemeSlot::Accent6), &stop, &sc);
        assert_eq!(sc.resolve(&picked).a, 128, "the picked color draws with the stop's opacity");
    }

    /// A color map that sends `bg1` to a half-transparent accent changes what `bg1` draws, not
    /// what a direct `lt1` draws: an opaque `lt1` stop stays opaque and a pick for it adds no alpha.
    #[test]
    fn a_color_map_alias_does_not_change_a_direct_theme_slot() {
        use deckcraft_color::Rgba;
        let mut raw = deckcraft_model::Theme::default().colors;
        raw.set(SchemeSlot::Lt1, Rgba::rgb(255, 255, 255));
        raw.set(SchemeSlot::Accent1, Rgba::rgba(255, 0, 0, 128));
        let map = vec![("bg1".to_string(), "accent1".to_string())];
        let mut shown = raw.clone();
        shown.set(SchemeSlot::Lt1, Rgba::rgba(255, 0, 0, 128));
        let sc = EditedScheme { shown, raw, map };
        let direct = ColorRef::scheme(SchemeSlot::Lt1);
        assert_eq!(drawn_transparency(&direct, &sc), 0.0);
        let picked = with_alpha_of(ColorRef::scheme(SchemeSlot::Accent6), &direct, &sc);
        assert_eq!(picked, ColorRef::scheme(SchemeSlot::Accent6));
        let alias = ColorRef::scheme(SchemeSlot::Bg1);
        assert!((drawn_transparency(&alias, &sc) - 49.8).abs() < 0.1);
    }

    /// The slider starts at the transparency the stop draws with, after each alpha step rounds to a
    /// byte as the renderer does.
    #[test]
    fn the_stop_slider_reads_the_drawn_alpha() {
        use deckcraft_color::Rgba;
        let sc = EditedScheme::plain(deckcraft_model::Theme::default().colors);
        let mut c = ColorRef::rgb(Rgba::rgb(255, 0, 0));
        for _ in 0..10 {
            c.mods.push(ColorTransform::AlphaOff(-1000));
        }
        let drawn = sc.resolve(&c).a;
        let expected = ((1.0 - f64::from(drawn) / 255.0) * 100.0) as f32;
        assert_eq!(drawn_transparency(&c, &sc), expected);
        let g = Gradient { stops: vec![GradientStop { pos: 0.0, color: c }], ..default_gradient(ColorRef::scheme(SchemeSlot::Accent1), 90.0) };
        assert_eq!(to_stops(&g, &sc).color[0].color.a, f32::from(drawn) / 255.0, "the stop bar shows the drawn alpha");
    }

    /// Moving a stop with several alpha transforms keeps them, and the stop's parameter lists them
    /// in order, so the command draws it with the same opacity.
    #[test]
    fn a_stop_with_several_alpha_transforms_keeps_its_opacity() {
        use deckcraft_color::Rgba;
        let sc = EditedScheme::plain(deckcraft_model::Theme::default().colors);
        let c = ColorRef::rgb(Rgba::rgb(255, 0, 0))
            .with(ColorTransform::Alpha(100_000))
            .with(ColorTransform::AlphaMod(50_000))
            .with(ColorTransform::Alpha(50_000));
        let g =
            Gradient { stops: vec![GradientStop { pos: 0.0, color: c.clone() }], ..default_gradient(ColorRef::scheme(SchemeSlot::Accent1), 90.0) };
        let mut stops = to_stops(&g, &sc);
        stops.color[0].location = 0.5;
        let moved = from_stops(&stops, &g, &sc);
        assert_eq!(moved.stops[0].color, c, "an unchanged transparency keeps the transforms");
        let param = &gradient_json(&moved)["stops"][0][1];
        assert_eq!(param["mods"], json!([{"op": "alpha", "val": 100_000}, {"op": "alphaMod", "val": 50_000}, {"op": "alpha", "val": 50_000}]));
    }

    #[test]
    fn moving_a_stop_round_trips_distinct_transforms_in_document_order() {
        use deckcraft_color::Rgba;
        let sc = EditedScheme::plain(deckcraft_model::Theme::default().colors);
        for mods in [
            vec![ColorTransform::Alpha(100_000), ColorTransform::AlphaOff(50_000), ColorTransform::AlphaMod(50_000)],
            vec![ColorTransform::Alpha(100_000), ColorTransform::AlphaMod(50_000), ColorTransform::AlphaOff(50_000)],
            vec![ColorTransform::LumOff(20_000), ColorTransform::LumMod(50_000)],
            vec![ColorTransform::LumMod(50_000), ColorTransform::LumOff(20_000)],
        ] {
            let c = ColorRef { base: deckcraft_model::ColorBase::Rgb { rgb: Rgba::rgba(255, 0, 0, 0) }, mods };
            let mut g = default_gradient(c.clone(), 90.0);
            let mut stops = to_stops(&g, &sc);
            stops.color[0].location = 0.25;
            g = from_stops(&stops, &g, &sc);
            let params = gradient_json(&g);
            let keyed = c.mods.windows(2).all(|pair| pair[0].xml_name() < pair[1].xml_name());
            assert_eq!(params["stops"][0][1].get("mods").is_none(), keyed);
            let mut session = deckcraft_engine::Session::with_new();
            session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
            let id = session.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 40, 120, 80]})).unwrap()["id"].clone();
            session.execute("edit.select", &json!({"ids": [id]})).unwrap();
            session.execute("shape.fill", &json!({"gradient": params})).unwrap();
            let state = session.active().unwrap();
            let shapes = state.selected_shapes();
            let Some(deckcraft_model::Fill::Gradient(actual)) = &shapes[0].fill else { panic!("the fill is a gradient") };
            assert_eq!(actual.stops[0].pos, 0.25);
            assert_eq!(actual.stops[0].color, c);
            assert_eq!(sc.resolve(&actual.stops[0].color), sc.resolve(&c));
        }
    }

    #[test]
    fn background_gradient_uses_the_current_slides_scheme_in_master_view() {
        use deckcraft_color::Rgba;
        for layout in [false, true] {
            let mut session = deckcraft_engine::Session::with_new();
            session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
            session.execute("design.background", &json!({"gradient": {"stops": [[0, "bg1"], [1, "accent2"]]}})).unwrap();
            session
                .edit(|doc, sel| {
                    let mut master = (*doc.masters[0]).clone();
                    master.id = deckcraft_model::MasterId(master.id.0 + 1000);
                    for l in &mut master.layouts {
                        l.id = deckcraft_model::LayoutId(l.id.0 + 10_000);
                    }
                    master.theme.colors.set(SchemeSlot::Accent1, Rgba::rgba(255, 0, 0, 128));
                    let slide = std::sync::Arc::make_mut(&mut doc.slides[sel.slide]);
                    slide.layout = master.layouts[0].id;
                    slide.color_map = Some(vec![("bg1".into(), "accent1".into())]);
                    doc.masters.push(std::sync::Arc::new(master));
                    Ok(())
                })
                .unwrap();
            let target = if layout { json!({"master": 0, "layout": 0}) } else { json!({"master": 0}) };
            session.execute("view.slideMaster", &target).unwrap();
            let mut h =
                crate::test_harness::harness_with(session, crate::Services::default(), Harness::builder().with_size(vec2(1800.0, 1500.0)), |_| {});
            h.state_mut().ui.pane = Some("background".into());
            h.run_steps(3);
            let app = h.state();
            let c = ColorRef::scheme(SchemeSlot::Bg1);
            assert_ne!(app.edited_color_scheme().resolve(&c), app.background_color_scheme().resolve(&c));
            assert_eq!(app.background_color_scheme().resolve(&c), Rgba::rgba(255, 0, 0, 128));
            let shown = h.get_by_role_and_label(Role::SpinButton, "Transparency").accesskit_node().numeric_value().unwrap();
            assert!((shown - 49.8).abs() < 0.1, "the background stop shows {shown}%");
        }
    }
}
