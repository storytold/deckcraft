use super::arrange::{arrange_group, size_group};
use super::galleries::{apply_line_answer, line_menu, shapes_gallery};
use crate::{SlideApp, icons::Icon};
use craft::behavior::{Selection, SelectionChange, keyed};
use craft::menu::ribbon::{Gallery, GalleryFace, GalleryItem, GalleryMore, RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, SplitButton, SplitMenu};
use craft::ui::choice::{Checkbox, Radio, RadioGroup};
use craft::ui::contract::{
    Bind, BodyCx, CollectionEvent, Props as _, Remember as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Trigger,
};
use craft::ui::controls::disclosure::DisclosureGlyph;
use craft::ui::display::{Divider, Text};
use craft::ui::layout_components::Stack;
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::popover::Popover;
use craft::ui::primitives::{ContentPainterCx, DataWidth, IconMark, IconSpec, PaintShape, StrokePlace};
use craft::ui::runtime::access::PopupKind;
use craft::ui::runtime::commands::{CommandRef, resolve};
use craft::ui::style::{DataColor, TypeRole};
use craft::ui::tile_grid::{CaptionPlace, ColumnRule, Tile, TileGrid};
use deckcraft_model::{Fill, Shape, ShapeKind};
use egui::{Color32, CornerRadius, Rect, Ui, pos2, vec2};
use serde_json::{Value, json};

// shape.fill edits the entire selection, including solid fills and group members.
pub(super) fn picture_fill_selection(shapes: &[&Shape]) -> bool {
    !shapes.is_empty() && shapes.iter().all(|s| matches!(s.kind, ShapeKind::Shape) && matches!(s.fill, Some(Fill::Picture(_))))
}

fn transparency_menu(ui: &mut Ui, command: &'static str) {
    let opener = Button::new(tl!("Transparency"))
        .icon(Icon::Transparency.id())
        .arrangement(Arrangement::Stacked)
        .trailing_icon(DisclosureGlyph::menu_button())
        .popup(PopupKind::Menu)
        .show(ui);
    Menu::new(tl!("Transparency")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
        for transparency in [0.0, 0.15, 0.3, 0.5, 0.65, 0.8, 0.95] {
            if MenuItem::command(CommandRef::with_params(command, json!({"transparency": transparency})))
                .label(format!("{}%", (transparency * 100.0) as i32))
                .show(ui)
                .ran
            {
                cx.request_close();
            }
        }
    });
}

/// Picture-filled shapes use fill commands. The picture commands target standalone pictures.
pub(crate) fn picture_format(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    if app.session.active().is_some_and(|st| picture_fill_selection(&st.selected_shapes())) {
        row.group(RibbonGroup::new("picture.fill", tl!("Picture Fill"), Icon::ShapeFill.id().into()), |ui| {
            transparency_menu(ui, "shape.fill");
            Stack::new().show(ui, |ui, _| {
                for (label, tile) in [("Tile Picture", true), ("Stretch Picture", false)] {
                    Button::command(CommandRef::with_params("shape.fill", json!({"pictureProps": {"tile": tile}}))).label(tl!(label)).show(ui);
                }
                Button::command(CommandRef::with_params("view.pane", json!({"pane": "format", "tab": "fill"})))
                    .icon(Icon::FormatBackground.id())
                    .label(tl!("Picture Fill Options"))
                    .show(ui);
            });
        });
        return;
    }
    row.group(RibbonGroup::new("picture.adjust", tl!("Adjust"), Icon::Corrections.id().into()), |ui| {
        let opener = Button::new(tl!("Remove\nBackground"))
            .enabled(resolve(ui.ctx(), "picture.removeBackground").enabled)
            .icon(Icon::RemoveBackground.id())
            .arrangement(Arrangement::Stacked)
            .trailing_icon(DisclosureGlyph::menu_button())
            .popup(PopupKind::Menu)
            .show(ui);
        Menu::new(tl!("Remove Background")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            for (label, tolerance) in [("Remove Background", 20.0), ("Remove More (looser)", 35.0), ("Remove Less (tighter)", 10.0)] {
                if MenuItem::command(CommandRef::with_params("picture.removeBackground", json!({"tolerance": tolerance})))
                    .label(tl!(label))
                    .show(ui)
                    .ran
                {
                    cx.request_close();
                }
            }
        });
        let opener = Button::new(tl!("Corrections"))
            .icon(Icon::Corrections.id())
            .arrangement(Arrangement::Stacked)
            .trailing_icon(DisclosureGlyph::menu_button())
            .popup(PopupKind::Menu)
            .show(ui);
        Menu::new(tl!("Corrections")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            // The template keeps the %, so a language can write it as "+20 %".
            for (at, (key, template)) in [("brightness", "Brightness {pct}%"), ("contrast", "Contrast {pct}%")].into_iter().enumerate() {
                if at > 0 {
                    Divider::horizontal().show(ui);
                }
                for value in [-0.4, -0.2, 0.0, 0.2, 0.4] {
                    if MenuItem::command(CommandRef::with_params("picture.adjust", json!({(key): value})))
                        .label(crate::i18n::fmt(tl!(template), &[("pct", &format!("{:+}", (value * 100.0) as i32))]))
                        .show(ui)
                        .ran
                    {
                        cx.request_close();
                    }
                }
            }
        });
        let opener = Button::new(tl!("Color"))
            .icon(Icon::ColorAdjust.id())
            .arrangement(Arrangement::Stacked)
            .trailing_icon(DisclosureGlyph::menu_button())
            .popup(PopupKind::Menu)
            .show(ui);
        Menu::new(tl!("Color")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            for saturation in [0.0, 0.33, 0.66, 1.0, 1.5, 2.0, 3.0] {
                if MenuItem::command(CommandRef::with_params("picture.adjust", json!({"saturation": saturation})))
                    .label(crate::i18n::fmt(tl!("Saturation {pct}%"), &[("pct", &((saturation * 100.0) as i32).to_string())]))
                    .show(ui)
                    .ran
                {
                    cx.request_close();
                }
            }
            Divider::horizontal().show(ui);
            MenuItem::heading(tl!("Recolor")).show(ui);
            let sc = app.color_scheme();
            let presets = deckcraft_engine::cmd::recolor::presets();
            if let Some(preset) = style_grid(
                ui,
                TileGrid::new(tl!("Recolor")).natural_height(true).card_columns(7).thumb_size(ThumbSize::Large).aspect(40.0 / 30.0),
                &presets,
                None,
                ThumbAspect::new(40, 30),
                |cx, rect, id| paint_recolor(cx, rect, id, &sc),
            ) {
                let _ = app.run("picture.recolor", json!({"preset": preset}));
                cx.request_close();
            }
            Divider::horizontal().show(ui);
            if MenuItem::new(tl!("Set Transparent Color")).tooltip(tl!("Click a colour in the picture to make it transparent")).show(ui).ran {
                crate::eyedropper::arm(app, crate::eyedropper::Target::TransparentColor);
                cx.request_close();
            }
        });
        let opener = Button::new(tl!("Artistic\nEffects"))
            .enabled(resolve(ui.ctx(), "picture.artisticEffect").enabled)
            .icon(Icon::ArtisticEffects.id())
            .arrangement(Arrangement::Stacked)
            .trailing_icon(DisclosureGlyph::menu_button())
            .popup(PopupKind::Menu)
            .show(ui);
        Menu::new(tl!("Artistic Effects")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            for (effect, label) in std::iter::once(("none", "None")).chain(deckcraft_engine::cmd::artistic::EFFECTS.iter().copied()) {
                if MenuItem::command(CommandRef::with_params("picture.artisticEffect", json!({"effect": effect})))
                    .label(if effect == "none" { tl!(label) } else { label })
                    .show(ui)
                    .ran
                {
                    cx.request_close();
                }
            }
        });
        transparency_menu(ui, "picture.adjust");
        Stack::new().show(ui, |ui, _| {
            Button::command("app.changePictureDialog").icon(Icon::ChangePicture.id()).label(tl!("Change Picture")).show(ui);
            Button::command("picture.reset").icon(Icon::ResetPicture.id()).label(tl!("Reset Picture")).show(ui);
            let opener = Button::new(tl!("Compress Pictures"))
                .enabled(resolve(ui.ctx(), "picture.compress").enabled)
                .icon(Icon::CompressPictures.id())
                .popup(PopupKind::Dialog)
                .show(ui);
            Popover::new(tl!("Compression options"), Bind::kept())
                .overlay(|overlay| overlay.opened_by(&opener.response, Trigger::Click))
                .show(ui, |ui, cx| compress_options(app, ui, cx));
        });
    });
    row.group(RibbonGroup::new("picture.styles", tl!("Picture Styles"), Icon::QuickStyles.id().into()), |ui| {
        use deckcraft_engine::cmd::picture_style::{STYLES, look};
        let styles: Vec<_> = STYLES.iter().map(|(id, label)| ((*id).to_owned(), (*label).to_owned())).collect();
        let paints: Vec<_> = styles.iter().map(|(id, _)| move |cx: &ContentPainterCx<'_>, rect| paint_picture_style(cx, rect, look(id))).collect();
        let items: Vec<_> = styles
            .iter()
            .zip(&paints)
            .map(|((id, label), paint)| GalleryItem { key: id.clone(), label: label.clone().into(), face: GalleryFace::Paint(paint) })
            .collect();
        let mut more_pick = None;
        let mut body = |ui: &mut Ui, cx: &mut BodyCx<'_>| {
            let grid = TileGrid::new(tl!("Picture Styles")).card_columns(6).column_rule(ColumnRule::Exactly(6)).thumb_size(ThumbSize::Large);
            if let Some(style) = style_grid(ui, grid, &styles, None, ThumbAspect::new(56, 44), |cx, rect, id| paint_picture_style(cx, rect, look(id)))
            {
                more_pick = Some(style);
                cx.request_close();
            }
        };
        let current: Option<String> = None;
        let out = Gallery::<String>::new(tl!("Picture Styles"), &items, current.as_ref())
            .tiles(6, 2)
            .aspect(ThumbAspect::new(56, 44))
            .more(GalleryMore::Body(&mut body))
            .show(ui);
        if let Some(style) = out.picked.or(more_pick) {
            let _ = app.run("picture.style", json!({"style": style}));
        }
    });
    let border_key = "ribbon.pictureFormat.pictureBorder";
    // Answers outlive the menu body. Taking them outside group measurement consumes each once across repeated passes.
    apply_line_answer(app, border_key);
    row.group(RibbonGroup::new("picture.border", tl!("Picture Border"), Icon::QuickStyles.id().into()), |ui| {
        SplitButton::<()>::command(
            CommandRef::with_params("shape.line", json!({"color": "#000000", "width": 1.0})),
            SplitMenu::Body(Box::new(|ui, cx| line_menu(app, ui, cx, border_key))),
        )
        .label(tl!("Picture Border"))
        .arrangement(Arrangement::Stacked)
        .icon(IconSpec::svg(Icon::QuickStyles.id()).with_mark(IconMark::weighted_bar(DataColor::from(Color32::BLACK), 3.5)))
        .show(ui);
        Button::command(CommandRef::with_params("picture.style", json!({"style": "none"})))
            .label(tl!("Reset Style"))
            .tooltip(tl!("Remove the picture style"))
            .show(ui);
        Button::command(CommandRef::with_params("app.dialog", json!({"id": "altText"})))
            .icon(Icon::AltText.id())
            .label(tl!("Alt\nText"))
            .arrangement(Arrangement::Stacked)
            .show(ui);
    });
    arrange_group(app, row);
    row.group(RibbonGroup::new("picture.crop", tl!("Crop"), Icon::Crop.id().into()), |ui| {
        let opener = Button::new(tl!("Crop"))
            .icon(Icon::Crop.id())
            .arrangement(Arrangement::Stacked)
            .trailing_icon(DisclosureGlyph::menu_button())
            .popup(PopupKind::Menu)
            .show(ui);
        Menu::new(tl!("Crop")).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
            MenuItem::heading(tl!("Crop to Shape")).show(ui);
            if let Some(preset) = shapes_gallery(ui, cx) {
                let _ = app.run("shape.change", json!({"preset": preset}));
                cx.request_close();
            }
            Divider::horizontal().show(ui);
            for (label, value) in [("Crop 10% each side", 0.1), ("Crop 20% each side", 0.2), ("Reset Crop", 0.0)] {
                if MenuItem::command(CommandRef::with_params("picture.crop", json!({"left": value, "top": value, "right": value, "bottom": value})))
                    .label(tl!(label))
                    .show(ui)
                    .ran
                {
                    cx.request_close();
                }
            }
        });
    });
    size_group(app, row);
}

/// Shows a style grid keyed by command IDs and reports only this pass's pick.
pub(super) fn style_grid(
    ui: &mut Ui,
    grid: TileGrid<'_, String>,
    styles: &[(String, String)],
    current: Option<&String>,
    aspect: ThumbAspect,
    paint: impl Fn(&ContentPainterCx<'_>, Rect, &str),
) -> Option<String> {
    let source = keyed(styles, |(id, _)| id.clone());
    let selection = Selection::new(current.cloned().into_iter().collect(), current.cloned(), current.cloned());
    let out = grid.select(SelectMode::Single).selection(Bind::given(selection)).caption(CaptionPlace::None).show_items(ui, &source, &mut |id, _| {
        let label = styles.iter().find(|(key, _)| key == id).map(|(_, label)| label.clone()).unwrap_or_default();
        let id = id.clone();
        let paint = &paint;
        Tile::new(label).thumb(aspect, move |cx, rect| paint(cx, rect, &id))
    });
    let mut picked = None;
    for event in out.response.events {
        match event {
            CollectionEvent::Activate(id) => picked = Some(id),
            CollectionEvent::Selection { change: SelectionChange::Set(ids), .. } => picked = ids.last().cloned(),
            CollectionEvent::Selection { change: SelectionChange::Toggle(id), .. } => picked = (current != Some(&id)).then_some(id),
            CollectionEvent::Selection { change: SelectionChange::Clear, .. } => picked = None,
            _ => {}
        }
    }
    picked
}

/// The sky of a Picture Styles tile's sample picture: document content, so it is the same in every theme.
#[expect(clippy::disallowed_methods, reason = "the sample picture is document content, the same in every theme")]
const SKY: Color32 = Color32::from_rgb(0x7F, 0xB2, 0xE5);
/// The hills of the sample picture.
#[expect(clippy::disallowed_methods, reason = "the sample picture is document content, the same in every theme")]
const HILLS: Color32 = Color32::from_rgb(0x3A, 0x7D, 0x44);
/// The shadow a style casts under the sample picture.
#[expect(clippy::disallowed_methods, reason = "the sample picture is document content, the same in every theme")]
const SHADOW: Color32 = Color32::from_black_alpha(60);
/// How far the shadow is offset, as a fraction of the picture's size.
const SHADOW_OFFSET: f32 = 0.06;

/// A Picture Styles gallery tile: a landscape picture in the style's shape and frame.
fn paint_picture_style(cx: &ContentPainterCx<'_>, r: Rect, lk: Option<deckcraft_engine::cmd::picture_style::Look>) {
    let Some(lk) = lk else { return };
    let r = r.shrink(7.0);
    cx.with_draw(|d| {
        if lk.shadow.is_some() {
            d.data_fill(&PaintShape::Rect(r.translate(r.size() * SHADOW_OFFSET), CornerRadius::same(2)), DataColor::from(SHADOW));
        }
        let sky = SKY;
        let shape = match lk.preset {
            "ellipse" => PaintShape::Polygon(
                (0..48)
                    .map(|i| {
                        let angle = i as f32 * std::f32::consts::TAU / 48.0;
                        r.center() + vec2(angle.cos() * r.width() / 2.0, angle.sin() * r.height() / 2.0)
                    })
                    .collect(),
            ),
            preset => PaintShape::Rect(r, CornerRadius::same(if preset == "rect" { 0 } else { 6 })),
        };
        d.data_fill(&shape, DataColor::from(sky));
        #[expect(clippy::disallowed_methods, reason = "the sample picture's frame is the style's own document colour")]
        match lk.frame {
            Some((c, w)) => d.stroke_placed(
                &shape,
                StrokePlace::Centre,
                DataWidth::points((w as f32 / 2.5).clamp(1.0, 4.0)),
                DataColor::from(Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)),
            ),
            None => d.stroke_placed(&shape, StrokePlace::Centre, DataWidth::points(0.5), d.role(|c| c.line.border)),
        }
        // Hills let every frame read as a picture rather than a shape swatch.
        let base = r.bottom() - r.height() * 0.15;
        let peak = pos2(r.center().x, r.top() + r.height() * 0.45);
        for points in [vec![pos2(r.left() + r.width() * 0.2, base), peak], vec![peak, pos2(r.right() - r.width() * 0.2, base)]] {
            d.stroke(&PaintShape::Path(points), DataWidth::points(1.5), DataColor::from(HILLS));
        }
        if lk.reflection {
            d.data_fill(
                &PaintShape::Rect(Rect::from_min_max(pos2(r.left(), r.bottom() + 1.0), pos2(r.right(), r.bottom() + 5.0)), CornerRadius::ZERO),
                DataColor::from(sky.gamma_multiply(0.3)),
            );
        }
    });
}

/// A Recolor gallery tile: a dark-to-light ramp as the preset would draw it.
fn paint_recolor(cx: &ContentPainterCx<'_>, r: Rect, id: &str, sc: &deckcraft_color::ColorScheme) {
    let mut adj = deckcraft_model::style::PictureAdjust::default();
    deckcraft_engine::cmd::recolor::apply(&mut adj, id);
    let r = r.shrink(3.0);
    let n = 8;
    cx.with_draw(|d| {
        for k in 0..n {
            let t = k as f64 / (n - 1) as f64;
            // The coloured source makes the original and each mapped ramp distinguishable.
            let src = [t * 255.0, (0.4 + 0.6 * t) * 200.0, (1.0 - t) * 220.0];
            let y = 0.299 * src[0] + 0.587 * src[1] + 0.114 * src[2];
            let mut rgb = if adj.grayscale { [y; 3] } else { src };
            if adj.brightness != 0.0 || adj.contrast != 0.0 {
                rgb = rgb.map(|v| (v - 127.5) * (1.0 + adj.contrast) + 127.5 + adj.brightness * 255.0);
            }
            if let Some((dark, light)) = &adj.duotone {
                let (dark, light) = (dark.resolve(sc, None), light.resolve(sc, None));
                let u = y / 255.0;
                rgb = [
                    dark.r as f64 + (light.r as f64 - dark.r as f64) * u,
                    dark.g as f64 + (light.g as f64 - dark.g as f64) * u,
                    dark.b as f64 + (light.b as f64 - dark.b as f64) * u,
                ];
            }
            if let Some(th) = adj.bilevel {
                rgb = [if y >= th * 255.0 { 255.0 } else { 0.0 }; 3];
            }
            #[expect(clippy::disallowed_methods, reason = "the recoloured sample picture is computed document content")]
            let c = Color32::from_rgb(rgb[0].clamp(0.0, 255.0) as u8, rgb[1].clamp(0.0, 255.0) as u8, rgb[2].clamp(0.0, 255.0) as u8);
            let w = r.width() / n as f32;
            d.data_fill(
                &PaintShape::Rect(Rect::from_min_size(pos2(r.left() + k as f32 * w, r.top()), vec2(w + 0.5, r.height())), CornerRadius::ZERO),
                DataColor::from(c),
            );
        }
        #[expect(clippy::disallowed_methods, reason = "the sample picture's outline is document content, the same in every theme")]
        d.stroke_placed(
            &PaintShape::Rect(r, CornerRadius::ZERO),
            StrokePlace::Outside,
            DataWidth::points(0.5),
            DataColor::from(Color32::from_gray(160)),
        );
    });
}

#[derive(Clone)]
struct CompressChoices {
    ppi: u32,
    only_selected: bool,
    delete_cropped: bool,
}

impl Default for CompressChoices {
    fn default() -> Self {
        Self { ppi: 220, only_selected: true, delete_cropped: true }
    }
}

fn compress_options(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>) {
    let choices = cx.keep::<CompressChoices>();
    Text::new(tl!("Compression options")).role(TypeRole::BodyStrong).show(ui);
    Checkbox::new(Bind::bound(&mut choices.only_selected)).label(tl!("Apply only to this picture")).show(ui);
    Checkbox::new(Bind::bound(&mut choices.delete_cropped)).label(tl!("Delete cropped areas of pictures")).show(ui);
    Divider::horizontal().show(ui);
    Text::new(tl!("Resolution")).role(TypeRole::BodyStrong).show(ui);
    RadioGroup::new(tl!("Resolution"), Bind::bound(&mut choices.ppi)).show(ui, |ui, _| {
        // Typed as the group's value: a radio of another type finds no group and is never selected.
        for (value, label) in [
            (330_u32, "HD (330 ppi): good quality for high-definition displays"),
            (220, "Print (220 ppi): excellent quality on most printers and screens"),
            (150, "Web (150 ppi): good for web pages and projectors"),
            (96, "E-mail (96 ppi): minimise document size for sharing"),
        ] {
            Radio::new(value).label(tl!(label)).show(ui);
        }
    });
    Divider::horizontal().show(ui);
    if Button::new(tl!("Compress")).show(ui).clicked() {
        let params = json!({"ppi": choices.ppi, "deleteCropped": choices.delete_cropped, "all": !choices.only_selected});
        match app.run("picture.compress", params) {
            Ok(result) => {
                let kb = |v: &Value| v.as_u64().unwrap_or(0) / 1024;
                let message = match result["pictures"].as_u64().unwrap_or(0) {
                    0 => "Pictures are already at or below that resolution".to_owned(),
                    count => format!("Compressed {count} picture(s): {} KB → {} KB", kb(&result["before"]), kb(&result["after"])),
                };
                app.set_status(message);
            }
            Err(error) => app.set_status(error),
        }
        cx.request_close();
    }
}
