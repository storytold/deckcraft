//! Shape Format's group for the element DeckCraft draws from a description, shown while one (or one
//! of its parts) is selected: Harvey ball or checkbox.

use craft::behavior::Value as ControlValue;
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::{Bind, Entry, PopupKind, Props as _, Show as _, ShowContainer as _, TooltipSpec, Trigger};
use craft::ui::controls::disclosure::DisclosureGlyph;
use craft::ui::display::{Icon as IconView, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::menu::Menu;
use craft::ui::pickers::Select;
use deckcraft_model::{Checkbox, ColorRef, Generated, HarveyBall, ShapeId};
use egui::Ui;
use serde_json::{Value, json};

use super::galleries::cref_param;
use super::insert::CHECK_STATES;
use super::pictures::{Visual, picture};
use super::{Icon, SlideApp};
use crate::panels::color_row::{color_menu, take_color_answer};

/// The ways `harveyBall.set` divides a ball, as the Parts drop-down lists them.
const HARVEY_PARTS: [u16; 6] = [2, 3, 4, 5, 8, 10];

/// A colour one of these groups sets: its button, and where the colour picked goes.
struct ColourButton {
    /// Keeps the button's eyedropper answer apart from the others'.
    key: &'static str,
    label: &'static str,
    icon: Icon,
    /// The menu's entry for no colour, which runs the command with `null`.
    none: Option<&'static str>,
    cmd: &'static str,
    field: &'static str,
}

const BALL_FILL: ColourButton =
    ColourButton { key: "ribbon.ball.fill", label: "Ball Fill", icon: Icon::ShapeFill, none: None, cmd: "harveyBall.set", field: "fill" };
const BALL_BACKGROUND: ColourButton = ColourButton {
    key: "ribbon.ball.background",
    label: "Ball Background",
    icon: Icon::FormatBackground,
    none: Some("No Fill"),
    cmd: "harveyBall.set",
    field: "background",
};
const BALL_OUTLINE: ColourButton = ColourButton {
    key: "ribbon.ball.outline",
    label: "Ball Outline",
    icon: Icon::ShapeOutline,
    none: Some("No Outline"),
    cmd: "harveyBall.set",
    field: "outline",
};
const CHECK_COLOUR: ColourButton =
    ColourButton { key: "ribbon.checkbox.color", label: "Checkbox Color", icon: Icon::ShapeOutline, none: None, cmd: "checkbox.set", field: "color" };

fn apply_colour(app: &mut SlideApp, button: &ColourButton, pick: Option<ColorRef>) {
    let colour = pick.map_or(Value::Null, |c| cref_param(&c));
    let _ = app.run(button.cmd, json!({ button.field: colour }));
}

/// A colour button whose menu runs its command with the colour picked.
fn colour_button(app: &mut SlideApp, ui: &mut Ui, button: &ColourButton) {
    let label = crate::i18n::t(button.label);
    let opener = Button::new(label).icon(button.icon.id()).trailing_icon(DisclosureGlyph::menu_button()).popup(PopupKind::Menu).show(ui);
    Menu::new(label).opened_by(&opener.response, Trigger::Click).show(ui, |ui, cx| {
        if let Some(pick) = color_menu(app, ui, cx, button.key, button.none) {
            apply_colour(app, button, pick);
        }
    });
}

/// A drop-down called `label`, returning what was picked.
fn choose<T: ControlValue>(ui: &mut Ui, label: &'static str, value: T, entries: &[Entry<T>]) -> Option<T> {
    Select::new(crate::i18n::t(label), Bind::given(value), entries).show(ui).events.committed().cloned()
}

/// The group of the element the selection is (or is inside): none when it is nothing of the kind.
/// Colours and state go to every selected element of the kind; the stepper and parts, whose values
/// come from the first one, to that one.
pub(super) fn element_group(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    // The eyedropper answers after its menu has closed. Taken outside the groups, which may be
    // measured more than once a frame.
    for button in [&BALL_FILL, &BALL_BACKGROUND, &BALL_OUTLINE, &CHECK_COLOUR] {
        if let Some(pick) = take_color_answer(app, button.key) {
            apply_colour(app, button, pick);
        }
    }
    let Some((gid, g)) = app.session.active().and_then(deckcraft_engine::cmd::visuals::selected) else { return };
    match &g {
        Generated::HarveyBall(ball) => harvey_group(app, row, gid, ball),
        Generated::Checkbox(check) => checkbox_group(app, row, check),
    }
}

/// Shape Format ▸ Harvey Ball: the ball's value, parts and colours.
fn harvey_group(app: &mut SlideApp, row: &mut RibbonRow<'_>, gid: ShapeId, b: &HarveyBall) {
    row.group(RibbonGroup::new("shapeFormat.harveyBall", tl!("Harvey Ball"), Icon::HarveyBall.id().into()), |ui| {
        Stack::new().show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| {
                let step = |ui: &mut Ui, icon: Icon, label: &'static str, tip: &'static str, enabled: bool| {
                    IconButton::new(icon.id()).label(label).enabled(enabled).tooltip(TooltipSpec::new(tip)).show(ui).clicked()
                };
                if step(ui, Icon::Minus, tl!("Fill Less"), tl!("One part less"), b.value > 0) {
                    let _ = app.run("harveyBall.set", json!({"id": gid, "value": b.value.saturating_sub(1)}));
                }
                if let Some(ball) = picture(Visual::Ball { value: b.value, of: b.of }) {
                    IconView::new(ball).show(ui);
                }
                Text::new(format!("{}/{}", b.value, b.of)).show(ui);
                if step(ui, Icon::Plus, tl!("Fill More"), tl!("One part more"), b.value < b.of) {
                    let _ = app.run("harveyBall.set", json!({"id": gid, "value": b.value.saturating_add(1).min(b.of)}));
                }
            });
            let mut parts: Vec<_> = HARVEY_PARTS
                .iter()
                .map(|n| {
                    let value = b.value.min(*n);
                    let entry = Entry::new(*n, format!("{value}/{n}")).closed_label(crate::i18n::fmt(tl!("Parts: {n}"), &[("n", &n.to_string())]));
                    match picture(Visual::Ball { value, of: *n }) {
                        Some(icon) => entry.icon(icon),
                        None => entry,
                    }
                })
                .collect();
            if !HARVEY_PARTS.contains(&b.of) {
                // A ball divided another way shows its parts; picking them again changes nothing.
                let shown = crate::i18n::fmt(tl!("Parts: {n}"), &[("n", &b.of.to_string())]);
                parts.push(Entry::new(b.of, format!("{}/{}", b.value, b.of)).closed_label(shown));
            }
            if let Some(n) = choose(ui, "Parts", b.of, &parts) {
                // The value is kept within the new number of parts.
                let _ = app.run("harveyBall.set", json!({"id": gid, "of": n, "value": b.value.min(n)}));
            }
        });
        Stack::new().show(ui, |ui, _| {
            colour_button(app, ui, &BALL_FILL);
            colour_button(app, ui, &BALL_BACKGROUND);
            colour_button(app, ui, &BALL_OUTLINE);
        });
    });
}

/// Shape Format ▸ Checkbox: the state and colour.
fn checkbox_group(app: &mut SlideApp, row: &mut RibbonRow<'_>, c: &Checkbox) {
    row.group(RibbonGroup::new("shapeFormat.checkbox", tl!("Checkbox"), Icon::Checkbox.id().into()), |ui| {
        Stack::new().show(ui, |ui, _| {
            let states: Vec<_> = CHECK_STATES
                .iter()
                .map(|(state, label)| {
                    let entry = Entry::new(*state, crate::i18n::t(label));
                    match picture(Visual::Check(state)) {
                        Some(icon) => entry.icon(icon),
                        None => entry,
                    }
                })
                .collect();
            if let Some(state) = choose(ui, "Checkbox State", c.state.name(), &states) {
                let _ = app.run("checkbox.set", json!({"state": state}));
            }
            colour_button(app, ui, &CHECK_COLOUR);
        });
    });
}
