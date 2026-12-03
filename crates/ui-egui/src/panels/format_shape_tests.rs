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

/// The Fill section's Transparency slider, which comes before the Line section's.
fn transparency(h: &Harness<'_, SlideApp>) -> TestResult<f64> {
    let slider = h.query_all_by_role_and_label(Role::Slider, "Transparency").next().ok_or("no Transparency slider")?;
    Ok(slider.accesskit_node().numeric_value().ok_or("slider has no numeric value")?)
}

fn slider_values(h: &Harness<'_, SlideApp>) -> Vec<f64> {
    h.query_all_by_role(Role::Slider).filter_map(|n| n.accesskit_node().numeric_value()).collect()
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
    // The Fill section's slider comes before the Line section's.
    h.query_all_by_role_and_label(Role::Slider, "Transparency").next().ok_or("no Transparency slider")?.click();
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
        // A gradient's selected stop has a Transparency slider of its own, beside its Position. The
        // count also includes the Line section's row for the rectangle's automatic line.
        let sliders = h.query_all_by_role_and_label(Role::Slider, "Transparency").count();
        assert_eq!(sliders, usize::from(slider) + usize::from(gradient) + 1, "{kind}: fill, stop and line transparency");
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
        // The line keeps its Transparency slider; a group shows its rectangle member's line.
        assert_eq!(h.query_all_by_role_and_label(Role::Slider, "Transparency").count(), 1, "{kind}: only the line's Transparency");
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

/// Format Shape ▸ Line ▸ Transparency shows a solid line's transparency and sets it in one
/// undo step; No line has no Transparency row.
#[test]
fn line_transparency_slider_shows_and_sets_the_lines_transparency() -> TestResult {
    let mut h = fill_pane(Some(json!({"none": true})))?;
    let line_alpha = |h: &Harness<'_, SlideApp>| {
        let doc = h.state().session.active().unwrap();
        match doc.selected_shapes()[0].line.as_ref().and_then(|l| l.fill.as_ref()) {
            Some(Fill::Solid { color }) => color.mods.iter().find_map(|m| match m {
                ColorTransform::Alpha(v) => Some(*v),
                _ => None,
            }),
            other => panic!("expected a solid line, got {other:?}"),
        }
    };
    h.state_mut().session.execute("shape.line", &json!({"color": "#ff0000", "transparency": 0.4}))?;
    h.run_steps(3);
    let rows = || h.query_all_by_role_and_label(Role::Slider, "Transparency").count();
    assert_eq!(rows(), 1, "no fill, so the one Transparency row is the line's");
    let shown = slider_values(&h);
    assert!(shown.iter().any(|v| (*v - 40.0).abs() < 0.5), "a 40% transparent line should show 40%, got {shown:?}");

    h.get_by_role_and_label(Role::Slider, "Transparency").click();
    h.run_steps(2);
    assert_eq!(line_alpha(&h), Some(50_000));
    h.state_mut().session.execute("edit.undo", &json!({}))?;
    h.run_steps(2);
    assert_eq!(line_alpha(&h), Some(60_000));

    h.state_mut().session.execute("shape.line", &json!({"none": true}))?;
    h.run_steps(3);
    assert_eq!(h.query_all_by_role_and_label(Role::Slider, "Transparency").count(), 0, "No line");
    Ok(())
}

/// A selected group with no line of its own shows its members' solid line transparency, and the
/// slider changes each member's line alpha while keeping its color.
#[test]
fn line_transparency_slider_sets_a_groups_member_lines() -> TestResult {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"}))?;
    let a = rectangle(&mut session)?;
    session.execute("edit.select", &json!({"ids": [a]}))?;
    session.execute("shape.line", &json!({"color": "#ff0000", "transparency": 0.4}))?;
    let b = u32::try_from(
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [200.0, 40.0, 280.0, 80.0]}))?["id"]
            .as_u64()
            .ok_or("shape.insert did not return an id")?,
    )?;
    session.execute("edit.select", &json!({"ids": [b]}))?;
    session.execute("shape.line", &json!({"color": "#0000ff", "transparency": 0.4}))?;
    let group = session.execute("arrange.group", &json!({"ids": [a, b]}))?["id"].as_u64().ok_or("arrange.group did not return an id")?;
    session.execute("edit.select", &json!({"ids": [group]}))?;
    let mut h = pane(session);
    let members = |h: &Harness<'_, SlideApp>| -> Vec<Option<ColorRef>> {
        let doc = h.state().session.active().unwrap();
        doc.selected_shapes()[0]
            .children()
            .iter()
            .map(|m| match m.line.as_ref().and_then(|l| l.fill.as_ref()) {
                Some(Fill::Solid { color }) => Some(color.clone()),
                _ => None,
            })
            .collect()
    };
    let before = members(&h);
    let shown = slider_values(&h);
    assert!(shown.iter().any(|v| (*v - 40.0).abs() < 0.5), "the group's member lines are 40% transparent, got {shown:?}");

    let rows = h.query_all_by_role_and_label(Role::Slider, "Transparency").count();
    h.query_all_by_role_and_label(Role::Slider, "Transparency").nth(rows - 1).ok_or("no line Transparency row")?.click();
    h.run_steps(2);
    let after = members(&h);
    assert_eq!(after.len(), 2);
    for (old, new) in before.iter().zip(&after) {
        let (old, new) = (old.as_ref().ok_or("member lost its solid line")?, new.as_ref().ok_or("member lost its solid line")?);
        assert_eq!(old.base, new.base, "a member keeps its own line color");
        assert!(new.mods.contains(&ColorTransform::Alpha(50_000)), "a member's line takes the new transparency: {new:?}");
    }
    Ok(())
}

/// A group whose first member has No line still shows the row from a later member's solid line.
#[test]
fn line_transparency_slider_finds_a_later_solid_member_line() -> TestResult {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"}))?;
    let a = rectangle(&mut session)?;
    session.execute("edit.select", &json!({"ids": [a]}))?;
    session.execute("shape.line", &json!({"none": true}))?;
    let b = u32::try_from(
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [200.0, 40.0, 280.0, 80.0]}))?["id"]
            .as_u64()
            .ok_or("shape.insert did not return an id")?,
    )?;
    session.execute("edit.select", &json!({"ids": [b]}))?;
    session.execute("shape.line", &json!({"color": "#0000ff", "transparency": 0.4}))?;
    let group = session.execute("arrange.group", &json!({"ids": [a, b]}))?["id"].as_u64().ok_or("arrange.group did not return an id")?;
    session.execute("edit.select", &json!({"ids": [group]}))?;
    let h = pane(session);
    let shown = slider_values(&h);
    assert!(shown.iter().any(|v| (*v - 40.0).abs() < 0.5), "the later member's line is 40% transparent, got {shown:?}");
    Ok(())
}

/// A group with a solid line of its own, a solid member line and a gradient member line shows
/// the row enabled, with the note that the gradient member keeps its line.
#[test]
fn line_transparency_row_notes_a_gradient_member_beside_a_groups_own_line() -> TestResult {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"}))?;
    let a = rectangle(&mut session)?;
    let b = u32::try_from(
        session.execute("shape.insert", &json!({"preset": "rect", "rect": [200.0, 40.0, 280.0, 80.0]}))?["id"]
            .as_u64()
            .ok_or("shape.insert did not return an id")?,
    )?;
    let group = session.execute("arrange.group", &json!({"ids": [a, b]}))?["id"].as_u64().ok_or("arrange.group did not return an id")?;
    session.execute("edit.select", &json!({"ids": [group]}))?;
    session.execute("shape.line", &json!({"color": "#ff0000", "transparency": 0.4}))?;
    let gradient = deckcraft_model::style::Gradient {
        stops: vec![
            deckcraft_model::style::GradientStop { pos: 0.0, color: ColorRef::scheme(SchemeSlot::Accent1) },
            deckcraft_model::style::GradientStop { pos: 1.0, color: ColorRef::scheme(SchemeSlot::Accent2) },
        ],
        shape: deckcraft_model::style::GradientShape::Linear { angle: 90.0, scaled: false },
        flip: None,
        rotate_with_shape: true,
        tile: [0.0; 4],
    };
    session.edit(|doc, sel| {
        if let Some(g) = std::sync::Arc::make_mut(&mut doc.slides[sel.slide]).shape_mut(sel.shapes[0])
            && let Some(children) = g.children_mut()
            && let Some(l) = children.get_mut(1).and_then(|m| m.line.as_mut())
        {
            l.fill = Some(Fill::Gradient(gradient.clone()));
        }
        Ok(())
    })?;
    let own = session.active().ok_or("no active document")?.selected_shapes()[0].line.as_ref().and_then(|l| l.fill.clone());
    assert!(matches!(own, Some(Fill::Solid { .. })), "the group has a solid line of its own: {own:?}");
    let h = pane(session);
    let rows = h.query_all_by_role_and_label(Role::Slider, "Transparency").map(|n| n.accesskit_node().is_disabled()).collect::<Vec<_>>();
    assert_eq!(rows.last(), Some(&false), "the group's own solid line has an enabled row: {rows:?}");
    assert!(h.query_by_label("Transparency applies to solid lines").is_some(), "the row says the gradient member keeps its line");
    Ok(())
}

/// A line that changes from solid to a gradient keeps its Transparency row, disabled, with a
/// note that the setting applies to solid lines; a click on it changes nothing.
#[test]
fn line_transparency_slider_is_disabled_for_a_gradient_line() -> TestResult {
    let mut h = fill_pane(Some(json!({"none": true})))?;
    h.state_mut().session.execute("shape.line", &json!({"color": "#ff0000", "transparency": 0.4}))?;
    h.run_steps(3);
    let note = "Transparency applies to solid lines";
    let disabled = |h: &Harness<'_, SlideApp>| {
        h.query_all_by_role_and_label(Role::Slider, "Transparency").map(|n| n.accesskit_node().is_disabled()).collect::<Vec<_>>()
    };
    assert_eq!(disabled(&h), [false], "a solid line has an enabled Transparency row");
    assert!(h.query_by_label(note).is_none(), "no note for a solid line");

    let gradient = deckcraft_model::style::Gradient {
        stops: vec![
            deckcraft_model::style::GradientStop { pos: 0.0, color: ColorRef::scheme(SchemeSlot::Accent1) },
            deckcraft_model::style::GradientStop { pos: 1.0, color: ColorRef::scheme(SchemeSlot::Accent2) },
        ],
        shape: deckcraft_model::style::GradientShape::Linear { angle: 90.0, scaled: false },
        flip: None,
        rotate_with_shape: true,
        tile: [0.0; 4],
    };
    h.state_mut().session.edit(|doc, sel| {
        if let Some(sh) = std::sync::Arc::make_mut(&mut doc.slides[sel.slide]).shape_mut(sel.shapes[0])
            && let Some(l) = sh.line.as_mut()
        {
            l.fill = Some(Fill::Gradient(gradient.clone()));
        }
        Ok(())
    })?;
    h.run_steps(3);
    assert_eq!(disabled(&h), [true], "a gradient line shows the Transparency row disabled");
    assert!(h.query_by_label(note).is_some(), "the row says the setting applies to solid lines");
    let before = h.state().session.active().ok_or("no active document")?.selected_shapes()[0].line.clone();
    h.get_by_role_and_label(Role::Slider, "Transparency").click();
    h.run_steps(2);
    assert_eq!(h.state().session.active().ok_or("no active document")?.selected_shapes()[0].line, before, "the disabled row changes nothing");
    Ok(())
}

/// A Transparency slider changed from the keyboard commits the step. When a command run outside
/// the pane then changes the shape while the slider keeps the focus, the slider shows the new
/// value, and leaving it does not write the earlier one back.
#[test]
fn transparency_sliders_drop_a_held_value_when_the_document_changes() -> TestResult {
    let alpha = |fill: Option<&Fill>| match fill {
        Some(Fill::Solid { color }) => color.mods.iter().find_map(|m| match m {
            ColorTransform::Alpha(v) => Some(*v),
            _ => None,
        }),
        other => panic!("expected a solid fill, got {other:?}"),
    };
    for (slider, cmd) in [(0, "shape.fill"), (1, "shape.line")] {
        let mut h = fill_pane(Some(json!({"color": "#00ff00"})))?;
        h.state_mut().session.execute("shape.line", &json!({"color": "#ff0000"}))?;
        h.state_mut().session.execute(cmd, &json!({"transparency": 0.4}))?;
        h.run_steps(3);
        let read = |h: &Harness<'_, SlideApp>| {
            let doc = h.state().session.active().unwrap();
            let sh = doc.selected_shapes()[0];
            if slider == 0 { alpha(sh.fill.as_ref()) } else { alpha(sh.line.as_ref().and_then(|l| l.fill.as_ref())) }
        };
        let value = |h: &Harness<'_, SlideApp>| {
            h.query_all_by_role_and_label(Role::Slider, "Transparency").nth(slider).unwrap().accesskit_node().numeric_value().unwrap()
        };
        h.query_all_by_role_and_label(Role::Slider, "Transparency").nth(slider).ok_or("no slider")?.focus();
        h.run_steps(2);
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(2);
        assert!(value(&h) > 40.5, "{cmd}: the arrow key moves the slider, got {}", value(&h));
        // The framework's slider field commits a keyboard step at once, as the effect sliders do.
        assert_eq!(read(&h), Some(59_000), "{cmd}: the keyboard edit is committed immediately");

        h.state_mut().session.execute(cmd, &json!({"transparency": 0.1}))?;
        h.run_steps(3);
        assert!((value(&h) - 10.0).abs() < 0.5, "{cmd}: the slider shows the new 10%, got {}", value(&h));
        h.key_press(egui::Key::Tab);
        h.run_steps(3);
        assert_eq!(read(&h), Some(90_000), "{cmd}: leaving the slider keeps the 10% the command set");
    }
    Ok(())
}

/// An effect slider that has the focus holds its value; a command run outside the pane
/// replaces it, and leaving the slider does not write the held value back.
#[test]
fn effect_sliders_drop_a_held_value_when_the_document_changes() -> TestResult {
    let mut h = fill_pane(None)?;
    h.state_mut().session.execute("shape.effects", &json!({"shadow": "outer"}))?;
    h.state_mut().session.execute("shape.effects", &json!({"shadowProps": {"blur": 4.0}}))?;
    h.state_mut().ui.format_tab = "effects".into();
    h.run_steps(3);
    let blur = |h: &Harness<'_, SlideApp>| {
        let doc = h.state().session.active().unwrap();
        doc.selected_shapes()[0].effects.as_ref().and_then(|e| e.outer_shadow.as_ref()).map(|s| s.blur)
    };
    let value = |h: &Harness<'_, SlideApp>| h.get_by_role_and_label(Role::Slider, "Blur").accesskit_node().numeric_value().unwrap();
    h.get_by_role_and_label(Role::Slider, "Blur").focus();
    h.run_steps(2);
    assert!((value(&h) - 4.0).abs() < 0.5, "the slider shows 4 pt, got {}", value(&h));
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(2);
    assert!(value(&h) > 4.5, "the arrow key moves the slider, got {}", value(&h));
    assert_eq!(blur(&h), Some(5.0), "the keyboard edit is committed immediately");

    h.state_mut().session.execute("shape.effects", &json!({"shadowProps": {"blur": 10.0}}))?;
    h.run_steps(3);
    assert!((value(&h) - 10.0).abs() < 0.5, "the slider shows the new 10 pt, got {}", value(&h));
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    assert_eq!(blur(&h), Some(10.0), "leaving the slider keeps the 10 pt the command set");
    Ok(())
}

/// An automatic line shows the transparency it inherits from the theme's line style.
#[test]
fn line_transparency_slider_shows_an_inherited_lines_transparency() -> TestResult {
    let mut h = fill_pane(Some(json!({"none": true})))?;
    h.state_mut().session.edit(|doc, _| {
        for l in &mut std::sync::Arc::make_mut(&mut doc.masters[0]).theme.format.lines {
            l.fill = Some(Fill::solid(ColorRef::rgb(deckcraft_color::Rgba::rgb(0, 0, 255)).with(ColorTransform::Alpha(50_000))));
        }
        Ok(())
    })?;
    h.run_steps(3);
    assert!(h.state().session.active().ok_or("no active document")?.selected_shapes()[0].line.is_none(), "the line is automatic");
    let shown = slider_values(&h);
    assert!(shown.iter().any(|v| (*v - 50.0).abs() < 0.5), "a line inheriting 50% should show 50%, got {shown:?}");

    // A line's own `alphaMod` shows as the transparency it draws with.
    h.state_mut().session.edit(|doc, sel| {
        let id = sel.shapes[0];
        let sh = std::sync::Arc::make_mut(&mut doc.slides[sel.slide]).shape_mut(id).unwrap();
        let color = ColorRef::scheme(SchemeSlot::Accent1).with(ColorTransform::AlphaMod(30_000));
        sh.line = Some(deckcraft_model::Line { fill: Some(Fill::solid(color)), ..Default::default() });
        Ok(())
    })?;
    h.run_steps(3);
    let shown = slider_values(&h);
    assert!(shown.iter().any(|v| (*v - 70.0).abs() < 0.5), "alphaMod 30% should show 70%, got {shown:?}");

    // A `phClr` line shows the alpha of the style color it takes.
    h.state_mut().session.edit(|doc, sel| {
        let id = sel.shapes[0];
        let sh = std::sync::Arc::make_mut(&mut doc.slides[sel.slide]).shape_mut(id).unwrap();
        sh.line = Some(deckcraft_model::Line { fill: Some(Fill::solid(ColorRef::scheme(SchemeSlot::PhClr))), ..Default::default() });
        sh.style.as_mut().unwrap().line_ref.1 = ColorRef::rgb(deckcraft_color::Rgba::rgb(0, 0, 255)).with(ColorTransform::Alpha(25_000));
        Ok(())
    })?;
    h.run_steps(3);
    let shown = slider_values(&h);
    assert!(shown.iter().any(|v| (*v - 75.0).abs() < 0.5), "a phClr line on a 25% opaque style color should show 75%, got {shown:?}");
    Ok(())
}
