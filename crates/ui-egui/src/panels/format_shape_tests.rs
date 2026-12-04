//! Regression coverage for fill editing and selection-dependent Format Shape rows.

use deckcraft_color::{ColorTransform, SchemeSlot};
use deckcraft_engine::Session;
use deckcraft_model::{ColorRef, Fill, ShapeId, ShapeKind};
use egui::accesskit::{Role, Toggled};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};

use super::format_shape::{fill_transparency_to_apply, solid_fill_transparency_percent};
use crate::{Services, SlideApp};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn pane(session: Session) -> Harness<'static, SlideApp> {
    let mut h = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(egui::vec2(1800.0, 1500.0)), |_| {});
    h.state_mut().ui.pane = Some("format".into());
    h.state_mut().ui.format_tab = "fill".into();
    h.run_steps(3);
    h
}

fn rectangle(session: &mut Session) -> TestResult<u32> {
    let result = session.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 40.0, 120.0, 80.0]}))?;
    Ok(u32::try_from(result["id"].as_u64().ok_or("shape.insert did not return an id")?)?)
}

fn fill_pane(params: Option<Value>) -> TestResult<Harness<'static, SlideApp>> {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"}))?;
    let id = rectangle(&mut session)?;
    session.execute("edit.select", &json!({"ids": [id]}))?;
    if let Some(params) = params {
        session.execute("shape.fill", &params)?;
    }
    Ok(pane(session))
}

fn picture_data() -> String {
    // Generated pixels keep the fixture independent of external assets.
    let png = deckcraft_render::Image { width: 2, height: 2, pixels: [255, 0, 0, 255].repeat(4) }.to_png();
    deckcraft_engine::cmd::base64_encode(&png)
}

fn selected_fill(h: &Harness<'_, SlideApp>) -> TestResult<Option<Fill>> {
    let state = h.state().session.active().ok_or("no active document")?;
    Ok(state.selected_shapes().first().ok_or("no selected shape")?.fill.clone())
}

fn shape_fill(h: &Harness<'_, SlideApp>, id: u32) -> TestResult<Option<Fill>> {
    Ok(h.state().session.active().ok_or("no active document")?.shape(ShapeId(id)).ok_or("shape is absent")?.fill.clone())
}

fn undo_len(h: &Harness<'_, SlideApp>) -> TestResult<usize> {
    Ok(h.state().session.active().ok_or("no active document")?.history.undo.len())
}

fn transparency(h: &Harness<'_, SlideApp>) -> TestResult<f64> {
    Ok(h.get_by_role_and_label(Role::Slider, "Transparency").accesskit_node().numeric_value().ok_or("slider has no numeric value")?)
}

fn color_rows(h: &Harness<'_, SlideApp>) -> usize {
    h.query_all_by_role_and_label(Role::Button, "Color").count()
}

#[test]
fn solid_fill_transparency_reads_the_alpha_shape_fill_writes() -> TestResult {
    let plain = Fill::solid(ColorRef::scheme(SchemeSlot::Accent1));
    let opaque = solid_fill_transparency_percent(Some(&plain));
    for fill in [None, Some(&Fill::None), Some(&Fill::Group)] {
        assert_eq!(solid_fill_transparency_percent(fill), opaque);
    }
    // Alpha order is document order: .2 then .8 leaves .8 opacity, hence .2 transparency.
    let earlier = ColorTransform::Alpha(20_000);
    let later = ColorTransform::Alpha(80_000);
    let layered = Fill::solid(ColorRef::scheme(SchemeSlot::Accent1).with(earlier).with(later));
    let last_color = ColorRef::scheme(SchemeSlot::Accent1).with(later);
    let last = Fill::solid(last_color.clone());
    let shown = solid_fill_transparency_percent(Some(&layered));
    assert_eq!(shown, solid_fill_transparency_percent(Some(&last)));
    assert!(shown > opaque);
    let clear = Fill::solid(ColorRef::scheme(SchemeSlot::Accent1).with(ColorTransform::Alpha(0)));
    assert!(solid_fill_transparency_percent(Some(&clear)) > shown);
    assert!(fill_transparency_to_apply(shown, shown).is_none());
    assert!(fill_transparency_to_apply(shown + 0.005, shown).is_none());
    assert!(fill_transparency_to_apply(f32::NAN, shown).is_none());
    let fraction = fill_transparency_to_apply(shown, opaque).ok_or("a changed transparency must be an edit")?;
    assert!((fraction - (1.0 - last_color.alpha())).abs() < 0.000_001);
    assert!(fill_transparency_to_apply(opaque, shown).ok_or("returning to opaque must be an edit")? < fraction);
    Ok(())
}

/// A theme color one alpha byte short of opaque reads as translucent, while an own alpha
/// transform that rounds to the drawn byte keeps its exact value.
#[test]
fn drawn_solid_transparency_tells_theme_alpha_from_rounding() {
    use super::format_shape::drawn_solid_transparency_percent;
    let theme = Fill::solid(ColorRef::scheme(SchemeSlot::Accent1));
    let drawn = Fill::solid(ColorRef::rgb(deckcraft_color::Rgba::rgba(255, 0, 0, 254)));
    assert!(drawn_solid_transparency_percent(Some(&theme), Some(&drawn)) > 0.3);
    let half = Fill::solid(ColorRef::scheme(SchemeSlot::Accent1).with(ColorTransform::Alpha(50_000)));
    let drawn = Fill::solid(ColorRef::rgb(deckcraft_color::Rgba::rgba(255, 0, 0, 128)));
    assert_eq!(drawn_solid_transparency_percent(Some(&half), Some(&drawn)), 50.0);
}

#[test]
fn fill_transparency_slider_follows_the_selection() -> TestResult {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"}))?;
    let a = rectangle(&mut session)?;
    let b = rectangle(&mut session)?;
    session.execute("shape.fill", &json!({"id": a, "color": "accent1", "transparency": 0.0}))?;
    session.execute("shape.fill", &json!({"id": b, "color": "accent2", "transparency": 0.4}))?;
    session.execute("edit.select", &json!({"ids": [a]}))?;
    let mut h = pane(session);
    let first = transparency(&h)?;
    let before = shape_fill(&h, b)?;
    h.state_mut().session.execute("edit.select", &json!({"ids": [b]}))?;
    h.run_steps(3);
    let second = transparency(&h)?;
    assert!(second > first);
    assert_eq!(selected_fill(&h)?, before, "opening and changing the selection must not edit its fill");
    assert!((second - f64::from(solid_fill_transparency_percent(before.as_ref()))).abs() < 0.01);

    let undo = undo_len(&h)?;
    h.get_by_role_and_label(Role::Slider, "Transparency").click();
    h.run_steps(2);
    let after = transparency(&h)?;
    assert!(after > second);
    assert_ne!(selected_fill(&h)?, before);
    assert!((after - f64::from(solid_fill_transparency_percent(selected_fill(&h)?.as_ref()))).abs() < 0.01);
    assert_eq!(undo_len(&h)?, undo + 1);
    h.state_mut().session.execute("edit.select", &json!({"ids": [a]}))?;
    h.run_steps(2);
    assert_eq!(transparency(&h)?, first, "the other shape retains its own value");
    Ok(())
}

/// The Fill slider shows every alpha a fill draws with: an RGB color's alpha byte, `alphaMod`
/// and `alphaOff`, and the alpha of the color an automatic fill inherits. A move to 0% is then a
/// change that the pane sends to `shape.fill`.
#[test]
fn fill_transparency_slider_shows_every_alpha_the_fill_draws_with() -> TestResult {
    let mut failures = vec![];
    for (name, fill) in [
        ("alpha byte", Some(json!({"color": "#ff000080"}))),
        ("alphaMod", Some(json!({"color": {"rgb": "#ff0000", "alphaMod": 50_000}}))),
        ("alphaOff", Some(json!({"color": {"rgb": "#ff0000", "alphaOff": -50_000}}))),
        ("inherited", None),
    ] {
        let mut h = fill_pane(fill.clone())?;
        if fill.is_none() {
            h.state_mut().session.edit(|doc, sel| {
                let id = sel.shapes[0];
                if let Some(style) = std::sync::Arc::make_mut(&mut doc.slides[sel.slide]).shape_mut(id).and_then(|sh| sh.style.as_mut()) {
                    style.fill_ref.1 = ColorRef::scheme(SchemeSlot::Accent1).with(ColorTransform::Alpha(50_000));
                }
                Ok(())
            })?;
            h.run_steps(3);
        }
        let shown: Vec<f64> = h.query_all_by_role(Role::Slider).filter_map(|n| n.accesskit_node().numeric_value()).collect();
        if !shown.iter().any(|v| (*v - 50.0).abs() < 0.6) {
            failures.push(format!("{name}: shows {shown:?}, not 50%"));
        }
        // 0% is then an edit that leaves the fill opaque.
        h.get_by_role_and_label(Role::SpinButton, "Transparency").focus();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.get_by_role_and_label(Role::SpinButton, "Transparency").type_text("0");
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        match selected_fill(&h)? {
            Some(Fill::Solid { color }) if color.alpha() == 1.0 => {}
            other => failures.push(format!("{name}: 0% leaves {other:?}")),
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    Ok(())
}

/// `shape.fill {transparency}` does not change a picture that an automatic fill inherits, so
/// no Transparency slider shows for one.
#[test]
fn an_inherited_picture_fill_has_no_transparency_slider() {
    use super::format_shape::fill_transparency_editable;
    let pic = Fill::Picture(deckcraft_model::style::PictureFill { alpha: Some(0.6), ..Default::default() });
    let solid = Fill::solid(ColorRef::scheme(SchemeSlot::Accent1));
    assert!(!fill_transparency_editable(None, Some(&pic)));
    assert!(fill_transparency_editable(None, Some(&solid)));
    assert!(fill_transparency_editable(None, None));
    assert!(fill_transparency_editable(Some(&pic), None));
    assert!(fill_transparency_editable(Some(&solid), Some(&pic)));
    assert!(!fill_transparency_editable(Some(&Fill::None), None));
}

/// Committing the transparency the slider shows applies it when the selected shapes do not all
/// draw with it, and changes nothing when they do.
#[test]
fn committing_an_exact_seed_updates_only_a_mixed_selection() -> TestResult {
    for mixed in [false, true] {
        let mut session = Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let a = rectangle(&mut session)?;
        let b = rectangle(&mut session)?;
        session.execute("shape.fill", &json!({"id": a, "color": "accent1", "transparency": 0.5}))?;
        session.execute("shape.fill", &json!({"id": b, "color": "accent2", "transparency": if mixed { 0.0 } else { 0.5 }}))?;
        session.execute("edit.select", &json!({"ids": [a, b]}))?;
        let mut h = pane(session);
        assert_eq!(transparency(&h)?, 50.0);
        let before = shape_fill(&h, b)?;
        let undo = undo_len(&h)?;
        h.get_by_role_and_label(Role::SpinButton, "Transparency").focus();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.get_by_role_and_label(Role::SpinButton, "Transparency").type_text("50");
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(solid_fill_transparency_percent(shape_fill(&h, b)?.as_ref()), 50.0);
        assert_eq!(undo_len(&h)?, undo + usize::from(mixed));
        assert_eq!(shape_fill(&h, b)? != before, mixed);
    }
    Ok(())
}

/// The resolved fill (theme colors and alpha included) of shape `id`.
fn drawn_fill(h: &Harness<'_, SlideApp>, id: u32) -> TestResult<Option<Fill>> {
    let state = h.state().session.active().ok_or("no active document")?;
    let shape = state.shape(ShapeId(id)).ok_or("shape is absent")?;
    Ok(deckcraft_engine::cmd::shape::effective_fill(&state.doc, &state.selection, shape))
}

/// A theme color whose RGBA is translucent seeds the slider with that transparency, so 0% makes
/// the fill opaque.
#[test]
fn committing_zero_on_a_translucent_theme_solid_makes_it_opaque() -> TestResult {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"}))?;
    let id = rectangle(&mut session)?;
    session.execute("shape.fill", &json!({"id": id, "color": "accent1"}))?;
    session.edit(|doc, _| {
        std::sync::Arc::make_mut(&mut doc.masters[0]).theme.colors.set(SchemeSlot::Accent1, deckcraft_color::Rgba::rgba(255, 0, 0, 128));
        Ok(())
    })?;
    session.execute("edit.select", &json!({"ids": [id]}))?;
    let mut h = pane(session);
    assert!((transparency(&h)? - 49.8).abs() < 0.06);
    let undo = undo_len(&h)?;
    h.get_by_role_and_label(Role::SpinButton, "Transparency").focus();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_role_and_label(Role::SpinButton, "Transparency").type_text("0");
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    let drawn = drawn_fill(&h, id)?;
    assert!(matches!(&drawn, Some(Fill::Solid { color }) if color.alpha() == 1.0), "0% leaves {drawn:?}");
    assert_eq!(undo_len(&h)?, undo + 1);
    Ok(())
}

/// The slider seeds from the first shape it edits, not from a shown shape whose inherited picture
/// it leaves alone.
#[test]
fn an_inherited_picture_beside_a_solid_seeds_from_the_solid() -> TestResult {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"}))?;
    let a = rectangle(&mut session)?;
    let b = rectangle(&mut session)?;
    session.execute("shape.fill", &json!({"id": b, "color": "accent2", "transparency": 0.5}))?;
    session.edit(|doc, sel| {
        let master = std::sync::Arc::make_mut(&mut doc.masters[0]);
        master.theme.format.fills[0] = Fill::Picture(deckcraft_model::style::PictureFill::default());
        let shape = std::sync::Arc::make_mut(&mut doc.slides[sel.slide]).shape_mut(ShapeId(a)).expect("shape is present");
        shape.fill = None;
        shape.style = Some(deckcraft_model::style::ShapeStyle::accent(SchemeSlot::Accent1));
        Ok(())
    })?;
    session.execute("edit.select", &json!({"ids": [a, b]}))?;
    let mut h = pane(session);
    assert!(matches!(drawn_fill(&h, a)?, Some(Fill::Picture(_))));
    assert_eq!(transparency(&h)?, 50.0);
    let before = shape_fill(&h, b)?;
    let undo = undo_len(&h)?;
    h.get_by_role_and_label(Role::SpinButton, "Transparency").focus();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_role_and_label(Role::SpinButton, "Transparency").type_text("50");
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(shape_fill(&h, b)?, before);
    assert_eq!(undo_len(&h)?, undo);
    Ok(())
}

/// Committing the transparency an opaque theme color already shows leaves the fill as it is.
#[test]
fn committing_an_unchanged_theme_solid_transparency_preserves_the_fill() -> TestResult {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"}))?;
    let id = rectangle(&mut session)?;
    session.execute("shape.fill", &json!({"id": id, "color": "accent1"}))?;
    session.execute("edit.select", &json!({"ids": [id]}))?;
    let mut h = pane(session);
    assert_eq!(transparency(&h)?, 0.0);
    let before = selected_fill(&h)?;
    let undo = undo_len(&h)?;
    h.get_by_role_and_label(Role::SpinButton, "Transparency").focus();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_role_and_label(Role::SpinButton, "Transparency").type_text("0");
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(selected_fill(&h)?, before);
    assert_eq!(undo_len(&h)?, undo);
    Ok(())
}

#[test]
fn a_group_with_an_inherited_picture_can_edit_its_solid_descendants_transparency() -> TestResult {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"}))?;
    let a = rectangle(&mut session)?;
    let b = rectangle(&mut session)?;
    session.execute("shape.fill", &json!({"id": a, "color": "accent1"}))?;
    session.execute("shape.fill", &json!({"id": b, "none": true}))?;
    session.execute("edit.select", &json!({"ids": [a, b]}))?;
    session.execute("arrange.group", &json!({}))?;
    session.edit(|doc, sel| {
        let picture = Fill::Picture(deckcraft_model::style::PictureFill::default());
        std::sync::Arc::make_mut(&mut doc.masters[0]).theme.format.fills[0] = picture;
        let group = std::sync::Arc::make_mut(&mut doc.slides[sel.slide]).shape_mut(sel.shapes[0]).expect("group is present");
        group.fill = None;
        group.style = Some(deckcraft_model::style::ShapeStyle::accent(SchemeSlot::Accent1));
        Ok(())
    })?;
    let mut h = pane(session);
    assert_eq!(transparency(&h)?, 0.0);
    assert_eq!(selected_fill(&h)?, None);
    let before = shape_fill(&h, a)?;
    let undo = undo_len(&h)?;
    h.get_by_role_and_label(Role::SpinButton, "Transparency").focus();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_role_and_label(Role::SpinButton, "Transparency").type_text("40");
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!((solid_fill_transparency_percent(shape_fill(&h, a)?.as_ref()) - 40.0).abs() < 0.01);
    assert_eq!(shape_fill(&h, b)?, Some(Fill::None));
    assert_eq!(selected_fill(&h)?, None);
    assert_eq!(undo_len(&h)?, undo + 1);
    h.state_mut().session.execute("edit.undo", &json!({}))?;
    assert_eq!(shape_fill(&h, a)?, before);
    Ok(())
}

#[test]
fn a_group_with_an_inherited_picture_and_no_editable_descendants_hides_transparency() -> TestResult {
    for gradient in [false, true] {
        let mut session = Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let a = rectangle(&mut session)?;
        let b = rectangle(&mut session)?;
        session.execute("shape.fill", &json!({"id": a, "gradient": {"stops": [[0, "accent1"], [1, "accent2"]]}}))?;
        session.execute("edit.select", &json!({"ids": [a, b]}))?;
        session.execute("arrange.group", &json!({}))?;
        session.edit(|doc, sel| {
            let fill = doc.slides[sel.slide].shape(ShapeId(a)).and_then(|shape| shape.fill.clone()).expect("gradient is present");
            let master = std::sync::Arc::make_mut(&mut doc.masters[0]);
            master.theme.format.fills[0] = Fill::Picture(deckcraft_model::style::PictureFill::default());
            master.theme.format.fills.push(fill);
            let index = u32::try_from(master.theme.format.fills.len()).expect("fill index fits in u32");
            let slide = std::sync::Arc::make_mut(&mut doc.slides[sel.slide]);
            for id in [a, b] {
                let child = slide.shape_mut(ShapeId(id)).expect("child is present");
                child.fill = None;
                child.style = if gradient {
                    let mut style = deckcraft_model::style::ShapeStyle::accent(SchemeSlot::Accent1);
                    style.fill_ref.0 = index;
                    Some(style)
                } else {
                    None
                };
            }
            let group = slide.shape_mut(sel.shapes[0]).expect("group is present");
            group.fill = None;
            group.style = Some(deckcraft_model::style::ShapeStyle::accent(SchemeSlot::Accent1));
            Ok(())
        })?;
        let h = pane(session);
        let state = h.state().session.active().ok_or("no active document")?;
        let group = state.selected_shapes().first().copied().ok_or("group is absent")?;
        assert!(matches!(deckcraft_engine::cmd::shape::effective_fill(&state.doc, &state.selection, group), Some(Fill::Picture(_))));
        for id in [a, b] {
            let child = state.shape(ShapeId(id)).ok_or("child is absent")?;
            let fill = deckcraft_engine::cmd::shape::effective_fill(&state.doc, &state.selection, child);
            assert_eq!(matches!(fill, Some(Fill::Gradient(_))), gradient);
            assert_eq!(fill.is_none(), !gradient);
            assert!(child.fill.is_none());
        }
        assert!(h.query_by_role_and_label(Role::Slider, "Transparency").is_none());
        assert!(h.query_by_role_and_label(Role::SpinButton, "Transparency").is_none());
    }
    Ok(())
}

/// The fill panels resolve colors in the scheme of the master the edited slide uses, not the
/// first master's.
#[test]
fn edited_scheme_is_the_scheme_of_the_slides_master() -> TestResult {
    use deckcraft_color::Rgba;
    let half_red = Rgba::rgba(255, 0, 0, 128);
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"}))?;
    s.edit(|doc, sel| {
        let mut m = (*doc.masters[0]).clone();
        m.id = deckcraft_model::MasterId(m.id.0 + 1000);
        for l in &mut m.layouts {
            l.id = deckcraft_model::LayoutId(l.id.0 + 10_000);
        }
        m.theme.colors.set(SchemeSlot::Accent1, half_red);
        let layout = m.layouts[0].id;
        doc.masters.push(std::sync::Arc::new(m));
        std::sync::Arc::make_mut(&mut doc.slides[sel.slide]).layout = layout;
        Ok(())
    })?;
    let h = pane(s);
    let app = h.state();
    assert_ne!(app.color_scheme().get(SchemeSlot::Accent1), half_red);
    assert_eq!(app.edited_color_scheme().raw.get(SchemeSlot::Accent1), half_red);
    Ok(())
}

#[test]
fn fill_color_and_transparency_show_only_where_they_change_the_fill() -> TestResult {
    let baseline = fill_pane(Some(json!({"none": true})))?;
    let line_colors = color_rows(&baseline);
    let opaque = f64::from(solid_fill_transparency_percent(Some(&Fill::solid(ColorRef::scheme(SchemeSlot::Accent1)))));
    for (kind, params, color, slider, gradient, pattern) in [
        ("automatic", None, true, true, false, false),
        // shape_solid_fill_keeps_its_transparency_without_a_pattern_gallery shares this table
        // so its slider and absent pattern controls are checked against the other fill kinds.
        ("solid", Some(json!({"color": "accent2", "transparency": 0.4})), true, true, false, false),
        ("none", Some(json!({"none": true})), false, false, false, false),
        ("gradient", Some(json!({"gradient": {"stops": [[0, "accent1"], [1, "accent2"]], "angle": 90}})), false, false, true, false),
        ("picture", Some(json!({"picture": picture_data(), "transparency": 0.4})), false, true, false, false),
        ("pattern", Some(json!({"pattern": {"preset": "pct25", "fg": "accent1", "bg": "bg1"}})), false, false, false, true),
    ] {
        let mut h = fill_pane(params)?;
        if gradient {
            h.get_by_role_and_label(Role::GraphicsObject, "Color stop 1 of 2").click();
            h.run_steps(2);
        }
        assert_eq!(color_rows(&h) > line_colors, color, "{kind}: fill colour row");
        // A gradient's selected stop has a Transparency slider of its own, beside its Position.
        let sliders = h.query_all_by_role_and_label(Role::Slider, "Transparency").count();
        assert_eq!(sliders, usize::from(slider) + usize::from(gradient), "{kind}: fill and stop transparency");
        assert_eq!(h.query_by_role_and_label(Role::SpinButton, "Position").is_some(), gradient, "{kind}: stop position");
        assert_eq!(h.query_by_role_and_label(Role::Group, "Gradient").is_some(), gradient, "{kind}: gradient editor");
        assert_eq!(h.query_by_role_and_label(Role::Button, "Foreground color").is_some(), pattern, "{kind}: pattern colour row");
        let tile_name = crate::fillui::pattern_label("zigZag");
        assert_eq!(h.query_by_role_and_label(Role::ListItem, tile_name).is_some(), pattern, "{kind}: pattern preset tile");
        if let Some(Fill::Picture(picture)) = selected_fill(&h)? {
            assert!((transparency(&h)? / 100.0 - (1.0 - picture.alpha.unwrap_or(1.0))).abs() < 0.000_001);
            assert!(h.query_by_role_and_label(Role::CheckBox, "Tile picture as texture").is_some());
        }
        if let Some(Fill::Solid { .. }) = selected_fill(&h)? {
            assert!((transparency(&h)? - f64::from(solid_fill_transparency_percent(selected_fill(&h)?.as_ref()))).abs() < 0.01);
        }
        if kind == "solid" {
            assert!(transparency(&h)? > opaque, "{kind}: a translucent solid retains its transparency without a pattern gallery");
        }
    }
    Ok(())
}

#[test]
fn slide_background_fill_is_a_fill_option() -> TestResult {
    for kind in ["rectangle", "picture", "group", "retained gradient"] {
        let mut session = Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"}))?;
        let mut picture_id = None;
        let mut shape_id = None;
        if kind == "rectangle" {
            shape_id = Some(rectangle(&mut session)?);
        } else {
            let result = session.execute("insert.picture", &json!({"data": picture_data(), "name": "generated.png"}))?;
            let picture = u32::try_from(result["id"].as_u64().ok_or("insert.picture did not return an id")?)?;
            picture_id = Some(picture);
            if kind != "picture" {
                let shape = rectangle(&mut session)?;
                shape_id = Some(shape);
                session.execute("edit.select", &json!({"ids": [picture, shape]}))?;
                session.execute("arrange.group", &json!({}))?;
                let fill = if kind == "retained gradient" {
                    json!({"gradient": {"stops": [[0, "accent1"], [1, "accent2"]]}})
                } else {
                    json!({"color": "accent1"})
                };
                session.execute("shape.fill", &fill)?;
                if kind == "retained gradient" {
                    session.edit(|doc, _| {
                        for slide in &mut doc.slides {
                            if let Some(picture) = std::sync::Arc::make_mut(slide).shape_mut(ShapeId(picture)) {
                                picture.fill = Some(Fill::Group);
                            }
                        }
                        Ok(())
                    })?;
                }
            }
        }
        let mut h = pane(session);
        let allowed = kind != "picture";
        let options = h.get_by_role_and_label(Role::RadioGroup, "Fill type");
        assert!(options.query_by_role_and_label(Role::RadioButton, "Pattern fill").is_some(), "{kind}: fill options are shown");
        assert_eq!(options.query_by_role_and_label(Role::RadioButton, "Slide background fill").is_some(), allowed, "{kind}");
        let initial = match kind {
            "group" => "Solid fill",
            "retained gradient" => "Gradient fill",
            _ => "Automatic",
        };
        assert_eq!(options.get_by_role_and_label(Role::RadioButton, initial).accesskit_node().toggled(), Some(Toggled::True), "{kind}");
        if !allowed {
            continue;
        }
        let radio = h.get_by_role_and_label(Role::RadioButton, "Slide background fill");
        assert_ne!(radio.accesskit_node().toggled(), Some(Toggled::True));
        let group_fill = selected_fill(&h)?;
        let picture_fill = picture_id.map(|id| shape_fill(&h, id)).transpose()?;
        let undo = undo_len(&h)?;
        radio.click();
        h.run_steps(3);
        assert_eq!(undo_len(&h)?, undo + 1, "{kind}: one undo step");
        let selected = h.get_by_role_and_label(Role::RadioButton, "Slide background fill");
        assert_eq!(selected.accesskit_node().toggled(), Some(Toggled::True), "{kind}: the displayed radio follows members");
        assert!(h.query_by_role_and_label(Role::Slider, "Transparency").is_none());
        assert!(h.query_by_role_and_label(Role::Group, "Gradient").is_none(), "a retained group fill must not expose an editor");
        assert_eq!(shape_fill(&h, shape_id.ok_or("selection has no shape")?)?, Some(Fill::Background));
        if let Some(id) = picture_id {
            assert_eq!(shape_fill(&h, id)?, picture_fill.ok_or("picture fill was not captured")?, "pictures retain their fill");
            let state = h.state().session.active().ok_or("no active document")?;
            assert!(state.selected_shapes().first().is_some_and(|shape| matches!(shape.kind, ShapeKind::Group { .. })));
            if kind == "retained gradient" {
                assert_eq!(selected_fill(&h)?, group_fill, "the picture still inherits the retained gradient");
            } else {
                assert!(selected_fill(&h)?.is_none());
            }
        }
        h.state_mut().session.execute("edit.undo", &json!({}))?;
        h.run_steps(2);
        assert_ne!(h.get_by_role_and_label(Role::RadioButton, "Slide background fill").accesskit_node().toggled(), Some(Toggled::True));
    }
    let h = fill_pane(Some(json!({"background": true})))?;
    assert_eq!(h.get_by_role_and_label(Role::RadioButton, "Slide background fill").accesskit_node().toggled(), Some(Toggled::True));
    let chosen_automatic =
        h.query_all_by_role_and_label(Role::RadioButton, "Automatic").filter(|node| node.accesskit_node().toggled() == Some(Toggled::True)).count();
    let line_only = fill_pane(Some(json!({"none": true})))?;
    let line_automatic = line_only
        .query_all_by_role_and_label(Role::RadioButton, "Automatic")
        .filter(|node| node.accesskit_node().toggled() == Some(Toggled::True))
        .count();
    assert_eq!(chosen_automatic, line_automatic, "only the line's Automatic is selected");
    assert_eq!(color_rows(&h), color_rows(&line_only));
    Ok(())
}

/// A dash sample sets its preset on the line, and a gradient direction button sets the angle it names; the chosen
/// direction reads as pressed.
#[test]
fn dash_samples_and_direction_buttons_set_what_they_show() -> TestResult {
    let mut h = fill_pane(Some(json!({"gradient": {"stops": [[0, "accent1"], [1, "accent2"]], "angle": 90}})))?;
    h.get_by_role_and_label(Role::Button, "Round dot").click();
    h.run_steps(2);
    let shape = h.state().session.active().ok_or("no active document")?.selected_shapes().first().map(|s| (*s).clone()).ok_or("no selected shape")?;
    let dash = shape.line.and_then(|line| line.dash);
    assert_eq!(dash, Some(deckcraft_model::style::Dash::Preset { name: "sysDot".into() }), "the Round dot sample sets sysDot");
    assert_eq!(h.get_by_label("90°").accesskit_node().toggled(), Some(Toggled::True), "the chosen direction is pressed");
    h.get_by_label("180°").click();
    h.run_steps(2);
    let Some(Fill::Gradient(gradient)) = selected_fill(&h)? else { return Err("the fill is no longer a gradient".into()) };
    let angle = match gradient.shape {
        deckcraft_model::style::GradientShape::Linear { angle, .. } => angle,
        deckcraft_model::style::GradientShape::Path { .. } => return Err("the gradient is no longer linear".into()),
    };
    assert!((angle - 180.0).abs() < 0.5, "the 180° button turns the gradient to 180°: {angle}");
    Ok(())
}

#[test]
fn picture_sliders_share_one_column() -> TestResult {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"}))?;
    let result = session.execute("insert.picture", &json!({"data": picture_data(), "name": "generated.png"}))?;
    session.execute("edit.select", &json!({"ids": [result["id"]]}))?;
    let mut h = pane(session);
    h.state_mut().ui.format_tab = "picture".into();
    h.run_steps(3);
    let starts: Vec<f32> = ["Brightness", "Contrast", "Saturation", "Transparency"]
        .iter()
        .map(|label| h.get_by_role_and_label(Role::Slider, label).rect().left())
        .collect();
    assert!(starts.windows(2).all(|pair| (pair[0] - pair[1]).abs() < 0.5), "the sliders start in one column: {starts:?}");
    Ok(())
}
