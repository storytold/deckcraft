use super::diagram_thumbs::{DiagramThumbs, thumbnails};
use super::{SlideApp, Ui, Value, json};
use crate::theme;
use craft::behavior::Selection;
use craft::ui::contract::{ActivateOn, Bind, BodyCx, CollectionEvent, Props as _, SelectMode, Show as _, ShowCollection as _};
use craft::ui::display::{Picture, PictureSize, Text};
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::primitives::{Glyph, HAlign, IconSpec, PaintShape, StrokeWidth, TextRun};
use craft::ui::style::{DataColor, TypeRole, UiTokens};
use craft::ui::tile_grid::{CaptionPlace, Tile, TileGrid, TileGridOutput, TileGroup};
use egui::{Color32, Rect, Stroke, pos2};
use std::sync::LazyLock;

/// A ColorRef as a command colour parameter.
pub fn cref_param(c: &deckcraft_model::ColorRef) -> Value {
    match &c.base {
        deckcraft_model::ColorBase::Scheme { slot } => {
            let mut o = serde_json::Map::new();
            o.insert("scheme".into(), json!(slot.xml_name()));
            for m in &c.mods {
                if let Some(v) = m.value() {
                    o.insert(m.xml_name().into(), json!(v));
                }
            }
            Value::Object(o)
        }
        deckcraft_model::ColorBase::Rgb { rgb } if c.mods.is_empty() => json!(format!("#{}", rgb.hex())),
        deckcraft_model::ColorBase::Rgb { rgb } => {
            let mut o = serde_json::Map::new();
            o.insert("rgb".into(), json!(format!("#{}", rgb.hex())));
            for m in &c.mods {
                if let Some(v) = m.value() {
                    o.insert(m.xml_name().into(), json!(v));
                }
            }
            Value::Object(o)
        }
        deckcraft_model::ColorBase::Preset { name } => {
            let mut o = serde_json::Map::new();
            o.insert("preset".into(), json!(name));
            for m in &c.mods {
                if let Some(v) = m.value() {
                    o.insert(m.xml_name().into(), json!(v));
                }
            }
            Value::Object(o)
        }
        deckcraft_model::ColorBase::System { name, last } => {
            let mut o = serde_json::Map::new();
            o.insert("system".into(), json!(name));
            o.insert("last".into(), json!(format!("#{}", last.hex())));
            for m in &c.mods {
                if let Some(v) = m.value() {
                    o.insert(m.xml_name().into(), json!(v));
                }
            }
            Value::Object(o)
        }
    }
}

/// Width over height of a diagram layout picture.
const DIAGRAM_TILE_ASPECT: f32 = 96.0 / 60.0;
/// Width over height of a quick-style swatch.
const QUICK_STYLE_ASPECT: f32 = 40.0 / 26.0;
/// Width over height of a slide layout picture: the 16:9 slide.
const LAYOUT_TILE_ASPECT: f32 = 96.0 / 54.0;

/// The diagram a layout gallery previews and the command a picked layout runs.
pub(crate) struct LayoutPick<'a> {
    /// The command run with the picked layout's `kind`.
    pub cmd: &'a str,
    /// Further command parameters.
    pub extra: Value,
    /// The layout shown as selected.
    pub current: &'a str,
    /// The quick style the previews draw in.
    pub style: &'a str,
    /// The colour scheme the previews draw in.
    pub colors: &'a str,
    /// The selected diagram's items, previewed in each layout.
    pub nodes: Option<&'a [deckcraft_model::DiagramNode]>,
}

/// Shows diagram layouts by category, with a preview of the graphic's outline in each tooltip.
pub(crate) fn smartart_gallery(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>, pick: LayoutPick<'_>) {
    let LayoutPick { cmd, extra, current, style, colors, nodes } = pick;
    let Some((doc, slide)) = app.session.active().map(|active| (active.doc.clone(), active.selection.slide)) else { return };
    let pictures = DiagramThumbs::new(&doc, slide, style, colors, nodes);
    let out = diagram_layout_tiles(ui, cmd, &pictures, Bind::given(diagram_layout_selection(current)), 20);
    if let Some(kind) = activated(&out.response.events) {
        let mut args = extra;
        args["kind"] = json!(kind);
        let _ = app.run(cmd, args);
        cx.request_close();
    }
}

pub(crate) fn diagram_layout_selection(kind: &str) -> Selection<&'static str> {
    deckcraft_engine::cmd::smartart::LAYOUTS.iter().find(|(key, _)| *key == kind).map_or_else(Selection::default, |(key, _)| Selection::single(*key))
}

/// The shared layout tiles. The caller decides whether selecting a layout edits a document or a form.
pub(crate) fn diagram_layout_tiles(
    ui: &mut Ui,
    salt: &str,
    pictures: &DiagramThumbs<'_>,
    selection: Bind<'_, Selection<&'static str>>,
    max_rows: u16,
) -> TileGridOutput<&'static str> {
    use deckcraft_engine::cmd::smartart::{LAYOUTS, category};
    let thumbs = thumbnails(ui.ctx());
    let mut layouts = Vec::new();
    let mut groups = Vec::new();
    for (cat, title) in [
        ("list", "List"),
        ("process", "Process"),
        ("cycle", "Cycle"),
        ("hierarchy", "Hierarchy"),
        ("relationship", "Relationship"),
        ("matrix", "Matrix"),
        ("pyramid", "Pyramid"),
        ("picture", "Picture"),
    ] {
        let start = layouts.len();
        layouts.extend(LAYOUTS.iter().copied().filter(|(kind, _)| category(kind) == cat));
        if layouts.len() > start {
            // Headers and tiles share one key space, and a category's id is also a layout's ("list", "process"), so a
            // header is keyed by its title: else the current layout's selection would land on its namesake header.
            groups.push(TileGroup::new(title, start, layouts.len() - start, crate::i18n::t(title)));
        }
    }
    let source = craft::behavior::keyed(&layouts, |(kind, _)| *kind).with_text(|(_, label)| (*label).into());
    TileGrid::new("Diagram layouts")
        .id_salt(salt)
        .card_columns(4)
        .aspect(DIAGRAM_TILE_ASPECT)
        .caption(CaptionPlace::Below)
        .groups(&groups)
        .selection(selection)
        .select(SelectMode::Single)
        .activate(ActivateOn::Click)
        .slow_click_rename(false)
        .max_rows(max_rows)
        .show_items(ui, &source, &mut |kind, item| {
            let label = layouts.iter().find(|(name, _)| name == kind).map_or(*kind, |(_, label)| *label);
            // Layout pictures are opaque drawings on the tile: no transparency grid behind them.
            let preview = Picture::rendered(label, pictures.key(kind, true), &thumbs, pictures)
                .aspect(ThumbAspect::new(96, 60))
                .extent(PictureSize::Fit)
                .checker(false);
            item.tip(move |ui| {
                // Bound the rich tip to the viewport, leaving room for its title.
                let viewport = ui.ctx().content_rect().size();
                let width = 310.0_f32.min((viewport.x - 24.0).max(0.0));
                let height = 185.0_f32.min((viewport.y - 48.0).max(0.0));
                ui.set_width(width);
                Text::new(crate::i18n::t(label)).role(TypeRole::BodyStrong).show(ui);
                ui.allocate_ui(egui::vec2(width, height), |ui| {
                    ui.set_max_size(egui::vec2(width, height));
                    preview.show(ui);
                });
            });
            Tile::new(label).picture(ThumbAspect::new(96, 60), Picture::rendered("", pictures.key(kind, false), &thumbs, pictures).checker(false))
        })
}

#[derive(craft::ui::contract::MemoProps)]
struct PresetGlyph {
    name: &'static str,
}

impl Glyph for PresetGlyph {
    fn paint(&self, painter: &egui::Painter, _: &UiTokens, rect: Rect, color: Color32, _: bool) {
        paint_preset(painter, rect.shrink(4.0), self.name, Color32::TRANSPARENT, color);
    }
}

#[derive(craft::ui::contract::MemoProps)]
struct FreeformGlyph {
    name: &'static str,
}

impl Glyph for FreeformGlyph {
    fn paint(&self, painter: &egui::Painter, _: &UiTokens, rect: Rect, color: Color32, _: bool) {
        paint_freeform_icon(painter, rect.shrink(4.0), self.name, color);
    }
}

static PRESET_GLYPHS: LazyLock<Vec<PresetGlyph>> =
    LazyLock::new(|| deckcraft_geom::preset::CATALOG.iter().map(|preset| PresetGlyph { name: preset.name }).collect());
static FREEFORM_GLYPHS: LazyLock<Vec<FreeformGlyph>> =
    LazyLock::new(|| deckcraft_engine::tools::FREEFORM_TOOLS.iter().map(|(name, _)| FreeformGlyph { name }).collect());

/// Shows preset categories and freeform tools as glyph tiles, returning the chosen tool.
pub fn shapes_gallery(ui: &mut Ui, cx: &mut BodyCx<'_>) -> Option<&'static str> {
    let mut tiles = Vec::new();
    let mut groups = Vec::new();
    for cat in deckcraft_geom::preset::Category::ALL {
        let start = tiles.len();
        for (preset, glyph) in deckcraft_geom::preset::CATALOG.iter().zip(PRESET_GLYPHS.iter()).filter(|(preset, _)| preset.category == cat) {
            tiles.push((preset.name, preset.label, IconSpec::glyph(glyph)));
        }
        if cat == deckcraft_geom::preset::Category::Lines {
            for ((name, label), glyph) in deckcraft_engine::tools::FREEFORM_TOOLS.iter().zip(FREEFORM_GLYPHS.iter()) {
                tiles.push((*name, *label, IconSpec::glyph(glyph)));
            }
        }
        groups.push(TileGroup::new(cat.label(), start, tiles.len() - start, cat.label()));
    }
    let source = craft::behavior::keyed(&tiles, |(name, _, _)| *name).with_text(|(_, label, _)| (*label).into());
    let out = TileGrid::new(tl!("Shapes"))
        .card_columns(12)
        .content_cells()
        .caption(CaptionPlace::None)
        .groups(&groups)
        .select(SelectMode::Single)
        .activate(ActivateOn::Click)
        .slow_click_rename(false)
        .max_rows(16)
        .show_items(ui, &source, &mut |name, _| match tiles.iter().find(|(key, _, _)| key == name) {
            Some((_, label, icon)) => Tile::new(*label).icon(icon.clone()),
            None => Tile::new(*name),
        });
    let picked = activated(&out.response.events);
    if picked.is_some() {
        cx.request_close();
    }
    picked
}

struct FlatPath {
    points: Vec<egui::Pos2>,
    closed: bool,
    fill: deckcraft_geom::preset::FillMode,
    stroke: bool,
}

fn flattened_preset(r: Rect, name: &str) -> Vec<FlatPath> {
    let (w, h) = (r.width() as f64, r.height() as f64);
    let Some(g) = deckcraft_geom::preset::build(name, w, h, &[]) else { return Vec::new() };
    let mut paths = Vec::new();
    for sp in &g.paths {
        let mut pts: Vec<egui::Pos2> = vec![];
        let mut polys: Vec<(Vec<egui::Pos2>, bool)> = vec![];
        kurbo_flatten(&sp.path, |el| match el {
            Fl::Move(x, y) => {
                if pts.len() > 1 {
                    polys.push((std::mem::take(&mut pts), false));
                }
                pts.clear();
                pts.push(pos2(r.min.x + x as f32, r.min.y + y as f32));
            }
            Fl::Line(x, y) => pts.push(pos2(r.min.x + x as f32, r.min.y + y as f32)),
            Fl::Close => {
                if pts.len() > 1 {
                    polys.push((std::mem::take(&mut pts), true));
                }
            }
        });
        if pts.len() > 1 {
            polys.push((pts, false));
        }
        paths.extend(polys.into_iter().map(|(points, closed)| FlatPath { points, closed, fill: sp.fill, stroke: sp.stroke }));
    }
    paths
}

/// Paints a preset's paths with their source fill and stroke permissions.
pub fn paint_preset(p: &egui::Painter, r: Rect, name: &str, fill: Color32, stroke: Color32) {
    for path in flattened_preset(r, name) {
        if path.closed && fill != Color32::TRANSPARENT && path.fill != deckcraft_geom::preset::FillMode::None {
            p.add(egui::Shape::Path(egui::epaint::PathShape { points: path.points.clone(), closed: true, fill, stroke: Stroke::NONE.into() }));
        }
        if path.stroke {
            p.add(egui::Shape::Path(egui::epaint::PathShape {
                points: path.points,
                closed: path.closed,
                fill: Color32::TRANSPARENT,
                stroke: Stroke::new(1.0, stroke).into(),
            }));
        }
    }
}

/// The line and closure events shared by ribbon glyph painters.
pub(super) enum Fl {
    /// Starts a subpath.
    Move(f64, f64),
    /// Extends the current subpath.
    Line(f64, f64),
    /// Closes the current subpath.
    Close,
}

/// Flattens curves through the geometry crate's shared tolerance.
pub(super) fn kurbo_flatten(path: &deckcraft_geom::BezPath, mut f: impl FnMut(Fl)) {
    deckcraft_geom::preset_flatten(path, &mut |el| match el {
        deckcraft_geom::PathEl::MoveTo(p) => f(Fl::Move(p.x, p.y)),
        deckcraft_geom::PathEl::LineTo(p) => f(Fl::Line(p.x, p.y)),
        deckcraft_geom::PathEl::ClosePath => f(Fl::Close),
        _ => {}
    });
}

/// Applies a Shape Fill pick (Home and Shape Format), remembering a colour for the split button.
pub(super) fn apply_fill(app: &mut SlideApp, pick: Option<deckcraft_model::ColorRef>) {
    apply_fill_with_scope(app, pick, false);
}

/// Home's Shape Fill palette is the only generic shape command that also formats classic charts.
pub(super) fn apply_home_fill(app: &mut SlideApp, pick: Option<deckcraft_model::ColorRef>) {
    apply_fill_with_scope(app, pick, true);
}

fn apply_fill_with_scope(app: &mut SlideApp, pick: Option<deckcraft_model::ColorRef>, home_shape_fill: bool) {
    let mut params = match pick {
        Some(color) => {
            let color = cref_param(&color);
            app.last_fill = color.clone();
            json!({"color": color})
        }
        None => json!({"none": true}),
    };
    if home_shape_fill {
        params["homeShapeFill"] = serde_json::Value::Bool(true);
    }
    let _ = app.run("shape.fill", params);
}

fn apply_line_pick(app: &mut SlideApp, pick: Option<deckcraft_model::ColorRef>) {
    let params = match pick {
        Some(color) => {
            let color = cref_param(&color);
            app.last_outline = color.clone();
            json!({"color": color})
        }
        None => json!({"none": true}),
    };
    let _ = app.run("shape.line", params);
}

/// Shows outline colours, weights and dashes for the opener's colour-answer key.
pub(crate) fn line_menu(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>, key: &str) {
    if let Some(pick) = crate::panels::color_row::color_menu(app, ui, cx, key, Some(tl!("No Outline"))) {
        apply_line_pick(app, pick);
        cx.request_close();
    }
    Menu::submenu_row(ui, tl!("Weight"), |ui, cx| {
        for w in [0.25, 0.5, 0.75, 1.0, 1.5, 2.25, 3.0, 4.5, 6.0] {
            if MenuItem::new(format!("{w} pt")).show(ui).ran {
                let _ = app.run("shape.line", json!({"width": w}));
                cx.request_close();
            }
        }
    });
    Menu::submenu_row(ui, tl!("Dashes"), |ui, cx| {
        for (l, d) in [
            ("Solid", "solid"),
            ("Round Dot", "sysDot"),
            ("Square Dot", "sysDash"),
            ("Dash", "dash"),
            ("Dash Dot", "dashDot"),
            ("Long Dash", "lgDash"),
            ("Long Dash Dot", "lgDashDot"),
        ] {
            if MenuItem::new(tl!(l)).show(ui).ran {
                let _ = app.run("shape.line", json!({"dash": d}));
                cx.request_close();
            }
        }
    });
}

/// Shows the shape outline menu, including endpoint arrow styles.
pub fn outline_menu(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>, key: &str) {
    line_menu(app, ui, cx, key);
    Menu::submenu_row(ui, tl!("Arrows"), |ui, cx| {
        for (l, h, tl) in [
            ("None", "none", "none"),
            ("Arrow at end", "none", "triangle"),
            ("Arrow at start", "triangle", "none"),
            ("Arrows at both ends", "triangle", "triangle"),
            ("Stealth end", "none", "stealth"),
            ("Oval ends", "oval", "oval"),
        ] {
            if MenuItem::new(tl!(l)).show(ui).ran {
                let _ = app.run("shape.line", json!({"head": h, "tail": tl}));
                cx.request_close();
            }
        }
    });
}

/// Shows effects whose picks leave the menu open for further adjustments.
pub fn effects_menu(app: &mut SlideApp, ui: &mut Ui, _cx: &mut BodyCx<'_>) {
    Menu::submenu_row(ui, tl!("Shadow"), |ui, _| {
        for (l, v) in [
            ("No Shadow", "none"),
            ("Outer", "outer"),
            ("Bottom", "bottom"),
            ("Centered", "center"),
            ("Inner", "inner"),
            ("Perspective", "perspective"),
        ] {
            if MenuItem::new(tl!(l)).keep_open(true).show(ui).ran {
                let _ = app.run("shape.effects", json!({"shadow": v}));
            }
        }
    });
    Menu::submenu_row(ui, tl!("Reflection"), |ui, _| {
        for (l, v) in [("No Reflection", "none"), ("Tight", "tight"), ("Half", "half"), ("Full", "full")] {
            if MenuItem::new(tl!(l)).keep_open(true).show(ui).ran {
                let _ = app.run("shape.effects", json!({"reflection": v}));
            }
        }
    });
    Menu::submenu_row(ui, tl!("Glow"), |ui, _| {
        if MenuItem::new(tl!("No Glow")).keep_open(true).show(ui).ran {
            let _ = app.run("shape.effects", json!({"glow": null}));
        }
        for r in [5.0, 8.0, 11.0, 18.0] {
            if MenuItem::new(format!("{r} pt glow")).keep_open(true).show(ui).ran {
                let _ = app.run("shape.effects", json!({"glow": r}));
            }
        }
    });
    Menu::submenu_row(ui, tl!("Soft Edges"), |ui, _| {
        for r in [0.0, 1.0, 2.5, 5.0, 10.0, 25.0] {
            if MenuItem::new(if r == 0.0 { tl!("No Soft Edges").to_string() } else { format!("{r} pt") }).keep_open(true).show(ui).ran {
                let _ = app.run("shape.effects", json!({"softEdges": r}));
            }
        }
    });
    Menu::submenu_row(ui, tl!("Bevel"), |ui, _| {
        for b in [
            "none",
            "circle",
            "relaxedInset",
            "cross",
            "coolSlant",
            "angle",
            "softRound",
            "convex",
            "slope",
            "divot",
            "riblet",
            "hardEdge",
            "artDeco",
        ] {
            if MenuItem::new(b).keep_open(true).show(ui).ran {
                let _ = app.run("shape.effects", json!({"bevel": b}));
            }
        }
    });
    if MenuItem::new(tl!("Format Shape…")).keep_open(true).show(ui).ran {
        let _ = app.run("view.pane", json!({"pane": "format", "tab": "effects"}));
    }
}

/// Shows the row-major quick-style swatches from the document's theme.
pub(super) fn quick_styles(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>) {
    let sc = app.color_scheme();
    let slots = [
        deckcraft_color::SchemeSlot::Dk1,
        deckcraft_color::SchemeSlot::Accent1,
        deckcraft_color::SchemeSlot::Accent2,
        deckcraft_color::SchemeSlot::Accent3,
        deckcraft_color::SchemeSlot::Accent4,
        deckcraft_color::SchemeSlot::Accent5,
        deckcraft_color::SchemeSlot::Accent6,
    ];
    let indices: Vec<usize> = (0..6 * slots.len()).collect();
    let source = craft::behavior::keyed(&indices, |index| *index);
    let out = TileGrid::new(tl!("Quick Styles"))
        .natural_height(true)
        .card_columns(slots.len())
        .thumb_size(ThumbSize::Large)
        .aspect(QUICK_STYLE_ASPECT)
        .caption(CaptionPlace::None)
        .select(SelectMode::Single)
        .activate(ActivateOn::Click)
        .slow_click_rename(false)
        .show_items(ui, &source, &mut |index, _| {
            let row = index / slots.len();
            let c = theme::to_color32(sc.get(slots[index % slots.len()]));
            Tile::new(format!("Quick Style {}", index + 1)).thumb(ThumbAspect::new(40, 26), move |cx, rect| {
                let (fill, stroke, text) = match row {
                    0 => (Color32::WHITE, c, Color32::BLACK),
                    2 => (c.gamma_multiply(0.35).to_opaque().lerp_to_gamma(Color32::WHITE, 0.6), Color32::TRANSPARENT, c),
                    5 => (c.lerp_to_gamma(Color32::BLACK, 0.25), Color32::WHITE, Color32::WHITE),
                    _ => (c, c.lerp_to_gamma(Color32::BLACK, 0.3), Color32::WHITE),
                };
                cx.with_draw(|draw| {
                    let shape = PaintShape::Rect(rect, egui::CornerRadius::ZERO);
                    draw.data_fill(&shape, DataColor::new(fill));
                    draw.stroke(&shape, StrokeWidth::Thin, DataColor::new(stroke));
                    draw.text_on_centre_line(
                        rect,
                        &TextRun::new("Abc").role(TypeRole::Caption).align(HAlign::Center).data_color(DataColor::new(text)),
                    );
                });
            })
        });
    if let Some(index) = activated(&out.response.events) {
        let _ = app.run("shape.quickStyle", json!({"index": index}));
        cx.request_close();
    }
}

/// Gallery glyphs for the freeform tools: a wave (curve), a polygon (freeform), a squiggle (scribble).
fn paint_freeform_icon(p: &egui::Painter, r: Rect, name: &str, ink: Color32) {
    let at = |x: f32, y: f32| egui::pos2(r.min.x + x * r.width(), r.min.y + y * r.height());
    let pts: Vec<egui::Pos2> = match name {
        "curve" => (0..=24).map(|i| i as f32 / 24.0).map(|u| at(u, 0.5 - 0.38 * (u * std::f32::consts::TAU).sin())).collect(),
        "freeform" => {
            [(0.0, 0.85), (0.15, 0.2), (0.55, 0.45), (0.8, 0.05), (1.0, 0.75), (0.45, 1.0), (0.0, 0.85)].iter().map(|(x, y)| at(*x, *y)).collect()
        }
        _ => (0..=40).map(|i| i as f32 / 40.0).map(|u| at(u, 0.5 + 0.35 * (u * 19.0).sin() * (1.0 - u * 0.4))).collect(),
    };
    p.add(egui::Shape::line(pts, egui::Stroke::new(1.3, ink)));
}

/// Height of one row of layout tiles: a tile and the gap below it.
const LAYOUT_ROW_HEIGHT: f32 = 104.0;
/// The most rows of layout tiles the gallery shows before it scrolls them itself.
const LAYOUT_GALLERY_MAX_ROWS: u16 = 7;
/// The menu's own padding around the gallery.
const LAYOUT_GALLERY_PADDING: f32 = 20.0;
/// The fewest rows worth a scroll area of their own; a smaller room leaves the scroll to the menu.
const LAYOUT_GALLERY_MIN_ROWS: u16 = 2;

/// How many rows of layout tiles fit in `room` points: `None` when too few do to give the gallery its own scroll.
fn layout_gallery_rows(room: f32) -> Option<u16> {
    let fit = ((room - LAYOUT_GALLERY_PADDING) / LAYOUT_ROW_HEIGHT).floor();
    // A float to integer cast saturates; a negative or NaN room is no rows.
    let rows = (fit.max(0.0) as u16).min(LAYOUT_GALLERY_MAX_ROWS);
    (rows >= LAYOUT_GALLERY_MIN_ROWS).then_some(rows)
}

/// Shows the slide layout gallery for a command. `below` is the height the caller's own items take under the gallery.
pub(crate) fn layout_gallery(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>, cmd: &str, below: f32) {
    use crate::thumb_source::{self, DeckThumbs, ThumbKey};
    let Some(doc) = app.session.active().map(|active| active.doc.clone()) else { return };
    let Some(master) = doc.masters.first() else { return };
    let layouts = &master.layouts;
    let thumbs = thumb_source::thumbnails(ui.ctx());
    let pictures = DeckThumbs::new(doc.clone(), app.ui.grayscale);
    let source = craft::behavior::keyed(layouts, |layout| layout.id).with_text(|layout| layout.name.as_str().into());
    // #2398: a template with many layouts scrolls the gallery itself, within the room the menu has
    // left once the items below it are placed, so those items stay on screen and the wheel over the
    // gallery reaches every layout. Where the menu has room for hardly a row, it is the only scroll owner.
    let grid = TileGrid::new("Slide layouts").id_salt(cmd);
    let grid = match layout_gallery_rows(cx.rect.height() - below) {
        Some(rows) => grid.max_rows(rows),
        None => grid.natural_height(true),
    };
    let out = grid
        .card_columns(4)
        .aspect(LAYOUT_TILE_ASPECT)
        .caption(CaptionPlace::Below)
        .select(SelectMode::Single)
        .activate(ActivateOn::Click)
        .slow_click_rename(false)
        .show_items(ui, &source, &mut |_, item| {
            let name = &layouts[item.at].name;
            Tile::new(name.clone()).picture(
                ThumbAspect::new(96, 54),
                thumb_source::picture(name.clone(), ThumbKey::Layout { master: 0, layout: Some(item.at) }, &thumbs, &pictures),
            )
        });
    if let Some(layout) = activated(&out.response.events) {
        let _ = app.run(cmd, json!({"layout": layout.0}));
        cx.request_close();
    }
}

/// Returns flattened preset paths in `r`, repeating the first point for closed paths.
pub fn preset_outline(r: Rect, name: &str) -> Vec<Vec<egui::Pos2>> {
    flattened_preset(r, name)
        .into_iter()
        .map(|mut path| {
            if path.closed
                && let Some(first) = path.points.first().copied()
            {
                path.points.push(first);
            }
            path.points
        })
        .collect()
}

/// Applies a delayed outline colour answer using the opener key and shared line-pick path.
pub(crate) fn apply_line_answer(app: &mut SlideApp, key: &str) {
    // Taking the keyed answer consumes it, so a repeated pass without another answer applies nothing.
    if let Some(pick) = crate::panels::color_row::take_color_answer(app, key) {
        apply_line_pick(app, pick);
    }
}

fn activated<K: Clone, E>(events: &[CollectionEvent<K, E>]) -> Option<K> {
    events.iter().find_map(|event| match event {
        CollectionEvent::Activate(key) => Some(key.clone()),
        _ => None,
    })
}
