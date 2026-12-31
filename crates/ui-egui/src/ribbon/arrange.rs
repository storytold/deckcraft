use super::{Icon, SlideApp, Ui, json};
use craft::menu::ribbon::{RibbonGroup, RibbonRow};
use craft::ui::buttons::{Arrangement, Button, SplitButton, SplitMenu, SplitMenuEnablement};
use craft::ui::contract::{Bind, BodyCx, Entry, PopupKind, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::controls::disclosure::DisclosureGlyph;
use craft::ui::display::Divider;
use craft::ui::form::Field;
use craft::ui::layout_components::Stack;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::commands::{self, CommandRef};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use craft::ui::text::{NumberField, StepArrows};
use deckcraft_model::ShapeId;

const GROUP: [(&str, &str, Icon); 3] =
    [("Group", "arrange.group", Icon::Group), ("Ungroup", "arrange.ungroup", Icon::Ungroup), ("Regroup", "arrange.regroup", Icon::Group)];
const ROTATE: [(&str, &str, Icon); 4] = [
    ("Rotate Right 90°", "arrange.rotateRight", Icon::RotateRight),
    ("Rotate Left 90°", "arrange.rotateLeft", Icon::RotateLeft),
    ("Flip Vertical", "arrange.flipVertical", Icon::FlipV),
    ("Flip Horizontal", "arrange.flipHorizontal", Icon::FlipH),
];

fn command_rows(ui: &mut Ui, rows: &[(&'static str, &'static str, Icon)]) {
    for (label, id, icon) in rows {
        MenuItem::command(*id).label(tl!(*label)).icon(icon.id()).show(ui);
    }
}

fn entries(ui: &Ui, rows: &[(&'static str, &'static str, Icon)]) -> Vec<Entry<CommandRef>> {
    rows.iter()
        .map(|(label, id, icon)| {
            let command = CommandRef::new(*id);
            Entry::new(command.clone(), tl!(*label)).icon(icon.id()).enabled(commands::resolve(ui.ctx(), command).enabled)
        })
        .collect()
}

/// Shows ordering, grouping and positioning commands for the selected objects.
pub fn arrange_menu(app: &mut SlideApp, ui: &mut Ui, _cx: &mut BodyCx<'_>) {
    MenuItem::heading(tl!("Order Objects")).show(ui);
    for (l, id, ic) in [
        ("Bring to Front", "arrange.bringToFront", Icon::BringToFront),
        ("Send to Back", "arrange.sendToBack", Icon::SendToBack),
        ("Bring Forward", "arrange.bringForward", Icon::BringForward),
        ("Send Backward", "arrange.sendBackward", Icon::SendBackward),
    ] {
        MenuItem::command(id).label(tl!(l)).icon(ic.id()).show(ui);
    }
    Divider::horizontal().show(ui);
    MenuItem::heading(tl!("Group Objects")).show(ui);
    command_rows(ui, &GROUP);
    Divider::horizontal().show(ui);
    MenuItem::heading(tl!("Position Objects")).show(ui);
    Menu::submenu_row(ui, tl!("Align"), |ui, cx| align_menu(app, ui, cx));
    Menu::submenu_row(ui, tl!("Rotate"), |ui, _| {
        command_rows(ui, &ROTATE);
        Divider::horizontal().show(ui);
        MenuItem::command(CommandRef::with_params("view.pane", json!({"pane": "format", "tab": "size"})))
            .label(tl!("More Rotation Options…"))
            .show(ui);
    });
    MenuItem::command(CommandRef::with_params("view.pane", json!({"pane": "selection"}))).label(tl!("Selection Pane…")).show(ui);
}

/// Shows alignment commands and the target choice retained for this selection.
pub fn align_menu(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>) {
    let selection = app.session.active().map(|d| d.selection.shapes.clone()).unwrap_or_default();
    let to_slide = align_to_slide(app.align_to.as_ref(), &selection);
    let to = if to_slide { "slide" } else { "selection" };
    for (l, e, ic) in [
        ("Align Left", "left", Icon::AlignObjLeft),
        ("Align Center", "center", Icon::AlignObjCenter),
        ("Align Right", "right", Icon::AlignObjRight),
        ("Align Top", "top", Icon::AlignObjTop),
        ("Align Middle", "middle", Icon::AlignObjMiddle),
        ("Align Bottom", "bottom", Icon::AlignObjBottom),
    ] {
        MenuItem::command(CommandRef::with_params("arrange.align", json!({"edge": e, "to": to}))).label(tl!(l)).icon(ic.id()).show(ui);
    }
    Divider::horizontal().show(ui);
    for (label, dir, icon) in [("Distribute Horizontally", "horizontal", Icon::DistributeH), ("Distribute Vertically", "vertical", Icon::DistributeV)]
    {
        MenuItem::command(CommandRef::with_params("arrange.distribute", json!({"dir": dir, "to": to}))).label(tl!(label)).icon(icon.id()).show(ui);
    }
    Divider::horizontal().show(ui);
    let en = commands::resolve(ui.ctx(), CommandRef::new("arrange.align")).enabled;
    for (l, slide) in [("Align to Slide", true), ("Align Selected Objects", false)] {
        if MenuItem::new(tl!(l)).check(to_slide == slide).enabled(en).show(ui).ran {
            app.align_to = Some((selection.clone(), slide));
            cx.request_close();
        }
    }
}

/// Align to Slide or to the selected objects, as in PowerPoint: one object aligns to the slide and
/// several to each other, unless the other choice was ticked for this same selection.
fn align_to_slide(choice: Option<&(Vec<ShapeId>, bool)>, selection: &[ShapeId]) -> bool {
    match choice {
        Some((ids, to_slide)) if ids.as_slice() == selection => *to_slide,
        _ => selection.len() < 2,
    }
}

/// Render ordering, align, group/ungroup, and rotate controls for the current selection.
pub(crate) fn arrange_group(app: &mut SlideApp, row: &mut RibbonRow<'_>) {
    row.group(RibbonGroup::new("arrange", tl!("Arrange"), IconSpec::from(Icon::AlignObjects.id())), |ui| {
        for (id, label, icon, options) in [
            (
                "arrange.bringForward",
                "Bring Forward",
                Icon::BringForward,
                [("Bring Forward", "arrange.bringForward", Icon::BringForward), ("Bring to Front", "arrange.bringToFront", Icon::BringToFront)],
            ),
            (
                "arrange.sendBackward",
                "Send Backward",
                Icon::SendBackward,
                [("Send Backward", "arrange.sendBackward", Icon::SendBackward), ("Send to Back", "arrange.sendToBack", Icon::SendToBack)],
            ),
        ] {
            let choices = entries(ui, &options);
            let out = SplitButton::command(id, SplitMenu::Entries(&choices))
                .label(tl!(label))
                .icon(icon.id())
                .arrangement(Arrangement::Stacked)
                .arrow_label(crate::i18n::fmt(tl!("{name} options"), &[("name", tl!(label))]))
                .show(ui);
            if let Some(command) = out.chosen {
                let _ = app.run(&command.id, command.params);
            }
        }
        Button::command(CommandRef::with_params("view.pane", json!({"pane": "selection"})))
            .label(crate::i18n::t_flat("Selection Pane"))
            .icon(Icon::SelectionPane.id())
            .arrangement(Arrangement::Stacked)
            .show(ui);
        let enabled = commands::resolve(ui.ctx(), CommandRef::new("arrange.align")).enabled;
        let align = Button::new(tl!("Align"))
            .icon(Icon::AlignObjects.id())
            .arrangement(Arrangement::Stacked)
            .enabled(enabled)
            .trailing_icon(DisclosureGlyph::menu_button())
            .popup(PopupKind::Menu)
            .show(ui);
        Menu::new(crate::i18n::fmt(tl!("{name} options"), &[("name", tl!("Align"))]))
            .opened_by(&align.response, Trigger::Click)
            .show(ui, |ui, cx| align_menu(app, ui, cx));
        Stack::new().show(ui, |ui, _| {
            // The arrow follows its entries: Ungroup stays reachable while Group is disabled for one selected group.
            for (id, label, icon, options) in
                [("arrange.group", "Group", Icon::Group, GROUP.as_slice()), ("arrange.rotateRight", "Rotate", Icon::Rotate, ROTATE.as_slice())]
            {
                let mut choices = entries(ui, options);
                if id == "arrange.rotateRight" {
                    // PowerPoint's Rotate gallery ends on More Rotation Options, which opens the
                    // Size and Position pane where the angle can be typed.
                    let enabled = commands::resolve(ui.ctx(), CommandRef::new("view.pane")).enabled;
                    let command = CommandRef::with_params("view.pane", json!({"pane": "format", "tab": "size"}));
                    choices.push(Entry::new(command, tl!("More Rotation Options…")).enabled(enabled));
                }
                let out = SplitButton::command(id, SplitMenu::Entries(&choices))
                    .label(tl!(label))
                    .icon(icon.id())
                    .menu_enablement(SplitMenuEnablement::Independent)
                    .arrow_label(crate::i18n::fmt(tl!("{name} options"), &[("name", tl!(label))]))
                    .show(ui);
                if let Some(command) = out.chosen {
                    let _ = app.run(&command.id, command.params);
                }
            }
        });
    });
}

/// The command params with the target shapes, when the caller named them.
pub(crate) fn with_ids(mut params: serde_json::Value, ids: Option<&[u32]>) -> serde_json::Value {
    if let Some(ids) = ids {
        params["ids"] = serde_json::json!(ids);
    }
    params
}

/// Shows point-bound dimensions in the user's units and the size-position command.
///
/// When `ids` names the targets (Camera Format's Cameos), the shown dimensions, the resize
/// commands and the dialog launcher all act on those shapes instead of the whole selection.
pub(crate) fn size_group(app: &mut SlideApp, row: &mut RibbonRow<'_>, ids: Option<&[u32]>, dialog: &str) {
    let bx = app.session.active().and_then(|d| {
        let first = match ids {
            Some(ids) => ids.first().map(|id| deckcraft_model::ShapeId(*id)),
            None => d.selection.shapes.first().copied(),
        };
        first.and_then(|id| d.shape(id).map(|s| deckcraft_engine::cmd::xfrm_of(&d.doc, &d.selection, s)))
    });
    let enabled = bx.is_some() && ids.is_none_or(|ids| !ids.is_empty());
    let shown = match app.session.prefs.units {
        deckcraft_geom::Unit::Inches => UnitKind::Inches,
        deckcraft_geom::Unit::Centimeters => UnitKind::Centimetres,
        deckcraft_geom::Unit::Points => UnitKind::Points,
        deckcraft_geom::Unit::Pixels => UnitKind::Pixels,
    };
    let lengths = LengthUnits::new(UnitKind::Points, shown, 72.0);
    row.group(RibbonGroup::new("size", tl!("Size"), IconSpec::from(Icon::SlideSize.id())), |ui| {
        Stack::new().show(ui, |ui, _| {
            for (label, param, initial) in [("Height", "h", bx.map(|x| x.h)), ("Width", "w", bx.map(|x| x.w))] {
                // `param` keeps the field's identity; only the caption follows the language.
                let label = tl!(label);
                let mut field = Field::new(label).id_salt(param).show(ui, |ui, _| {
                    NumberField::length(label, Bind::given(initial), lengths)
                        .step_arrows(StepArrows::Trailing)
                        .enabled(enabled)
                        .show(ui)
                        .events
                        .committed()
                        .copied()
                        .flatten()
                });
                if let Some(value) = field.settle(|_, value| value.take()).flatten() {
                    let _ = app.run("shape.resize", with_ids(json!({(param): value.max(0.0)}), ids));
                }
            }
        });
        // The Camera Format dialog resolves the selected Cameos when it runs, so a saved toolbar
        // button never carries the ids of an earlier selection.
        let params = if dialog == "camera.sizePosition" { json!({}) } else { with_ids(json!({}), ids) };
        Button::command(CommandRef::with_params(dialog, params)).show(ui);
    });
}
