//! Labels built from a number or a name (#2014) are looked up with their `{placeholder}`s before
//! the value goes in, and dialog choices are looked up where they are drawn, so both show in the
//! interface language.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use super::*;
use crate::Services;
use crate::test_harness::harness;

/// German rows for the labels these tests look at, in craft-i18n's format.
const DE: &str = "@id\tlanguage.name\tDeutsch
\tSlide {n}\tFolie {n}
\tAccept All ({n})\tAlle annehmen ({n})
\tNo synonyms for \"{word}\".\tKeine Synonyme für „{word}“.
\tFit\tEinpassen
\tShape Effects\tFormeneffekte
\tGlow\tLeuchten
\t{n} pt glow\t{n} pt Leuchten
\tDeckCraft can't find “{text}”.\tDeckCraft findet „{text}“ nicht.
\tMatch {n} of {total} on slide {slide}.\tTreffer {n} von {total} auf Folie {slide}.
\t▶ Play From\t▶ Wiedergabe ab hier
\tCap type\tAbschlusstyp
\tFlat\tFlach
\tRound\tRund
\tDash\tStrichart
dash style\tDash\tStrich
\tSolid\tDurchgehend
\tFrom\tVon
\tAutofit\tAnpassen
\tResize shape to fit text\tFormgröße an Text anpassen
\tOn Click\tBei Klick
\tWith Previous\tMit Vorherigem
\tAfter Previous\tNach Vorherigem
@plural\t{n} Column|{n} Columns\t{n} Spalte|{n} Spalten
@plural\t{name} ({n} slide)|{name} ({n} slides)\t{name} ({n} Folie)|{name} ({n} Folien)
";

#[test]
fn a_label_is_looked_up_before_its_values_are_filled_in() {
    let de = fixture_lang("de", DE);
    set_current(de);
    assert_eq!(fmt(tl!("Accept All ({n})"), &[("n", "4")]), "Alle annehmen (4)");
    // A value that looks like a placeholder is not filled in again.
    assert_eq!(fmt(tl!("No synonyms for \"{word}\"."), &[("word", "{n}")]), "Keine Synonyme für „{n}“.");
    // Counts take the language's plural form, also with a second placeholder.
    assert_eq!(tn(1, "{n} Column", "{n} Columns"), "1 Spalte");
    assert_eq!(tn(3, "{n} Column", "{n} Columns"), "3 Spalten");
    assert_eq!(fmt(&tn(2, "{name} ({n} slide)", "{name} ({n} slides)"), &[("name", "Kurz")]), "Kurz (2 Folien)");
    // Without a row, the English text comes back with the values in it.
    assert_eq!(fmt(tl!("Opening {name}…"), &[("name", "deck.pptx")]), "Opening deck.pptx…");
    set_current(Lang::EN);
    assert_eq!(tn(1, "{n} Column", "{n} Columns"), "1 Column");
    assert_eq!(fmt(tl!("Accept All ({n})"), &[("n", "4")]), "Accept All (4)");
}

/// Dialog choices show in the interface language; what they store stays the same.
#[test]
fn dialog_choices_are_drawn_in_the_interface_language() {
    use_fixture("de", DE);
    let mut h = harness(Session::with_new(), Services::default());
    h.state_mut().ui.zoom = Some(1.5);
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.state_mut().open_dialog("zoom", json!({}));
    h.run_steps(4);
    assert!(h.query_by_label("Fit").is_none());
    h.get_by_label("Einpassen").click();
    h.run_steps(3);
    let ctx = h.ctx.clone();
    crate::dialogs::control(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({"dialog": "top"})).unwrap().unwrap();
    h.run_steps(3);
    assert_eq!(h.state().ui.zoom, None, "the stored choice is Fit, whatever its label");
}

/// Buttons and choices in panes and ribbon menus are looked up where they are drawn, also when
/// their label comes from a table (the Animation Pane's Play From button, #2112).
#[test]
fn pane_buttons_are_drawn_in_the_interface_language() {
    use_fixture("de", DE);
    let mut s = Session::with_new();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 80, 150, 100]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    s.execute("animation.add", &json!({"effect": "fade"})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("animation".into());
    h.run_steps(3);
    assert!(h.query_by_label("▶ Play From").is_some());
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_label("▶ Play From").is_none());
    assert!(h.query_by_label("▶ Wiedergabe ab hier").is_some());
}

/// A Format Shape drop-down shows its choices in the interface language, closed and open, and
/// picking a translated one runs the command with the English value (#2112).
#[test]
fn format_shape_choices_are_translated_when_the_list_is_open() {
    use_fixture("de", DE);
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 40, 120, 80]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("format".into());
    h.state_mut().ui.format_tab = "fill".into();
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(3);
    h.get_by_label("Abschlusstyp").click();
    h.run_steps(3);
    assert!(h.query_by_label("Round").is_none(), "the open list shows the translated choices");
    h.get_by_label("Rund").click();
    h.run_steps(3);
    let cap = h.state().session.active().and_then(|d| d.shapes().iter().find(|s| u64::from(s.id.0) == id).and_then(|s| s.line.as_ref()?.cap));
    assert_eq!(cap, Some(deckcraft_model::style::LineCap::Round), "the command got the English value");
}

/// "Dash" in a list of line styles has its own `dash style` context, so a language can word the
/// list item apart from the Format Shape field label; a style without that row uses its plain one.
#[test]
fn a_line_style_in_a_list_has_its_own_context() {
    let de = fixture_lang("de", DE);
    set_current(de);
    let field = t("Dash").to_string();
    let item = crate::ribbon::dash_label("Dash").to_string();
    let plain = crate::ribbon::dash_label("Solid").to_string();
    set_current(Lang::EN);
    assert_ne!(item, field, "the list item is not the field label");
    assert_eq!(plain, "Durchgehend", "a style without a context row uses its plain row");
}

/// Format Shape's Position drop-down is named for screen readers with its visible, translated
/// label, not the English one (#2113 review).
#[test]
fn the_position_origin_is_named_in_the_interface_language() {
    use egui::accesskit::Role;
    use_fixture("de", DE);
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 40, 120, 80]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("format".into());
    h.state_mut().ui.format_tab = "size".into();
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(3);
    assert!(h.query_all_by_role_and_label(Role::ComboBox, "From").next().is_none(), "no English name");
    assert!(h.query_all_by_role_and_label(Role::ComboBox, "Von").next().is_some(), "the visible label names it");
}

/// The Glow radii in Shape Effects are looked up like the rest of the menu, and picking one still
/// runs the command with the number (#2113 review).
#[test]
fn glow_radii_in_the_effects_menu_are_translated() {
    use_fixture("de", DE);
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 40, 120, 80]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(3);
    h.get_by_label("Formeneffekte").click();
    h.run_steps(3);
    h.get_by_label("Leuchten").click();
    h.run_steps(3);
    assert!(h.query_by_label("8 pt glow").is_none(), "no English radius");
    h.get_by_label("8 pt Leuchten").click();
    h.run_steps(3);
    let glow = h.state().session.active().unwrap().selected_shapes()[0].effects.as_ref().and_then(|e| e.glow.as_ref()).map(|g| g.radius);
    assert!(glow.is_some_and(|r| r > 0.0), "the command ran: {glow:?}");
}

/// The Autofit and Vertical alignment buttons in the Text tab are looked up like the other pane
/// choices, and picking a translated one runs the command with the English value (#2113 review).
#[test]
fn text_tab_choice_buttons_are_translated() {
    use_fixture("de", DE);
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 40, 120, 80]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.pane = Some("format".into());
    h.state_mut().ui.format_tab = "text".into();
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_label("Resize shape to fit text").is_none(), "no English button");
    h.get_by_label("Formgröße an Text anpassen").click();
    h.run_steps(3);
    let fit = h.state().session.active().unwrap().selected_shapes()[0].text.as_ref().and_then(|t| t.body.autofit);
    assert!(matches!(fit, Some(deckcraft_model::text::AutoFit::Shape)), "the command got the English value: {fit:?}");
}

/// The Animations tab's Start control shows the chosen start in the interface language, closed and
/// open, and picking one stores the English value (#2113 review).
#[test]
fn the_animation_start_control_is_translated() {
    use_fixture("de", DE);
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 40, 120, 80]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    s.execute("animation.add", &json!({"effect": "fade", "start": "onClick", "duration": 500})).unwrap();
    let mut h = harness(s, Services::default());
    h.state_mut().ui.tab = "Animations".into();
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_value("On Click").is_none(), "no English start value");
    h.get_by_value("Bei Klick").click();
    h.run_steps(3);
    h.get_by_label("Mit Vorherigem").click();
    h.run_steps(3);
    let start = h.state().session.active().unwrap().current_slide().unwrap().animations[0].start;
    assert_eq!(format!("{start:?}"), "WithPrevious", "the command got the English value");
}

/// The panel hands the host finished text: a word handed over after being translated is looked up
/// a second time, and German "Links" (left) turned into "Verknüpfungen" (the Links of a file).
#[test]
fn a_translated_choice_is_not_translated_again_by_the_host() {
    if Lang::from_code("de").is_none_or(|de| tr(de, "Left") == "Left") {
        eprintln!("skipped: built without craft-i18n (CRAFT_I18N_DIR)");
        return;
    }
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 40, 120, 80]})).unwrap()["id"].as_u64().unwrap();
    s.execute("edit.select", &json!({"ids": [id]})).unwrap();
    // A 1×1 PNG, tiled so that the Alignment list shows.
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhWmjKQAAAABJRU5ErkJggg==";
    s.execute("shape.fill", &json!({"picture": png, "pictureProps": {"tile": true, "align": "l"}})).unwrap();
    // As in the app (`main.rs`), the host holds the same catalogs, so it resolves `Word` labels itself.
    let mut h = crate::test_harness::harness_with(
        s,
        Services::default(),
        egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
        |platform| {
            platform.host = craft::host::Host::builder(craft::host::AppInfo {
                id: "deckcraft",
                name: crate::flavor::app_name(),
                version: crate::flavor::version(),
            })
            .files(std::sync::Arc::new(craft::host::ScriptedFiles::new()))
            .i18n(crate::i18n::host_i18n())
            .build();
        },
    );
    h.state_mut().ui.pane = Some("format".into());
    h.state_mut().ui.format_tab = "fill".into();
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_value("Verknüpfungen").is_none() && h.query_by_label("Verknüpfungen").is_none());
    assert!(h.query_by_value("Links").is_some() || h.query_by_label("Links").is_some(), "the closed list shows the choice");
}
