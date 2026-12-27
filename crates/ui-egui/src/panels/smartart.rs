use craft::behavior::{EditEvent, Mixed};
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Gap, Props as _, Show as _, ShowContainer as _, Sizing};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::runtime::focus::{self, FocusRequest};
use craft::ui::text::TextField;

use super::{SlideApp, Ui, Value, json};

struct LineAction {
    index: usize,
    text: Option<String>,
    structure: Option<(&'static str, usize)>,
    take_focus: bool,
}

/// Consumes `Alt+Shift+Left` (`promote`) or `Alt+Shift+Right` (`demote`) in event order on
/// non-macOS systems so diagram lines can change outline level without trapping `Tab` / `Shift+Tab`
/// inside the text field. On macOS, `Option+Shift+Left/Right` is left to the text field for
/// word-wise selection; the Promote/Demote buttons remain available.
/// Returns the commands and the removed key events, so a caller that ends up with no focused row can
/// put the events back for the widgets that come after.
fn take_outline_shortcuts(ui: &mut Ui) -> (Vec<&'static str>, Vec<egui::Event>) {
    if ui.ctx().os() == egui::os::OperatingSystem::Mac {
        return (Vec::new(), Vec::new());
    }
    let mut commands = Vec::new();
    let mut taken = Vec::new();
    ui.input_mut(|input| {
        input.events.retain(|event| match event {
            egui::Event::Key { key, pressed: true, modifiers, .. }
                if modifiers.alt && modifiers.shift && !modifiers.command && !modifiers.ctrl && !modifiers.mac_cmd =>
            {
                let command = match key {
                    egui::Key::ArrowLeft => "smartArt.promote",
                    egui::Key::ArrowRight => "smartArt.demote",
                    _ => return true,
                };
                commands.push(command);
                taken.push(event.clone());
                false
            }
            _ => true,
        });
    });
    (commands, taken)
}

fn pane_buttons(ui: &mut Ui, nodes: &[deckcraft_model::DiagramNode], index: usize) -> Option<(&'static str, usize, bool)> {
    let can_promote = {
        let mut probe = nodes.to_vec();
        deckcraft_engine::cmd::smartart::promote_node(&mut probe, index)
    };
    let can_demote = {
        let mut probe = nodes.to_vec();
        deckcraft_engine::cmd::smartart::demote_node(&mut probe, index)
    };
    Row::new()
        .wrap(true)
        .gap(Gap::Tight)
        .show(ui, |ui, _| {
            let add = Button::new(tl!("+ Add")).show(ui).clicked();
            let remove = Button::new(tl!("Remove")).show(ui).clicked();
            let promote = Button::new(tl!("Promote")).enabled(can_promote).show(ui).clicked();
            let demote = Button::new(tl!("Demote")).enabled(can_demote).show(ui).clicked();
            if remove && !nodes.is_empty() {
                Some(("smartArt.removeNode", index.saturating_sub(1), true))
            } else if add {
                Some(("smartArt.addNode", index + 1, true))
            } else if promote {
                Some(("smartArt.promote", index, false))
            } else if demote {
                Some(("smartArt.demote", index, false))
            } else {
                None
            }
        })
        .inner
        .flatten()
}

/// SmartArt Text Pane: one line per node, indented by level. Enter adds a line after, Tab and
/// Shift+Tab move focus, Alt+Shift+Left and Alt+Shift+Right promote and demote on non-macOS
/// systems (preserving Option+Shift word selection on macOS), Backspace in an empty line removes it.
pub(super) fn smartart(app: &mut SlideApp, ui: &mut Ui) {
    let Some((gid, d)) = app.session.active().and_then(deckcraft_engine::cmd::smartart::selected) else {
        Text::new(tl!("Select a Diagram graphic to edit its text.")).show(ui);
        return;
    };
    let ctx = ui.ctx().clone();
    let focus_key = egui::Id::unique(("smartart-text-pane-focused", gid.0));
    let had_focus = ctx.data(|data| data.get_temp::<bool>(focus_key)).unwrap_or(false);
    // Focus can enter a row in this frame from a Tab in the same batch (the row was not focused last
    // frame), so chords are taken then too. They reach a row only if it is focused once the rows are shown.
    let tab_pressed = ui.input(|input| input.events.iter().any(|event| matches!(event, egui::Event::Key { key: egui::Key::Tab, pressed: true, .. })));
    let (shortcuts, taken) = if had_focus || tab_pressed { take_outline_shortcuts(ui) } else { (Vec::new(), Vec::new()) };
    let mut texts: Vec<String> = d.nodes.iter().map(|node| node.text.clone()).collect();
    let requested_focus = app.smartart_focus;
    let active_row = app.ui.smartart_row;
    let mut pane = Stack::new().sizing(Sizing::FillWidth).gap(Gap::Row).show(ui, |ui, _| {
        let rows = Stack::new()
            .sizing(Sizing::FillWidth)
            .gap(Gap::Tight)
            .show(ui, |ui, _| {
                Text::new(tl!("Type your text here")).shade(Shade::Muted).show(ui);
                let mut rows = Vec::with_capacity(d.nodes.len());
                for (i, node) in d.nodes.iter().enumerate() {
                    let line = Row::new().indent(node.level).id_salt((gid.0, i)).show(ui, |ui, _| {
                        Text::new("•").show(ui);
                        let mut field = TextField::new(tl!("Diagram text"), Bind::given(node.text.clone()))
                            .id_salt((gid.0, i))
                            .placeholder(tl!("Diagram text"))
                            .sizing(Sizing::FillWidth)
                            .submits()
                            .reports_empty_backspace();
                        if requested_focus == Some(i) {
                            field = field.request_focus(FocusRequest::Take);
                        }
                        let out = field.show(ui);
                        let text = out.shown.as_ref().and_then(Mixed::same).map(|text| text.as_ref().clone());
                        (out, text)
                    });
                    if let Some((out, text)) = line.inner {
                        rows.push((i, out, text));
                    }
                }
                rows
            })
            .inner
            .unwrap_or_default();
        let focused_row = rows.iter().find(|(_, out, _)| focus::is_focused(&ctx, out.response.id)).map(|(i, _, _)| *i);
        let index = focused_row.unwrap_or(active_row).min(d.nodes.len().saturating_sub(1));
        let buttons = pane_buttons(ui, &d.nodes, index);
        let mut actions = Vec::new();
        for (i, out, text) in &rows {
            for event in out.events.iter() {
                // A typing run that begins and commits in one pass is folded into Set.
                if let EditEvent::Commit { after, .. } | EditEvent::Set { after, .. } = event {
                    actions.push(LineAction { index: *i, text: Some(after.clone()), structure: None, take_focus: false });
                }
            }
            let row_shortcuts = if focused_row == Some(*i) { shortcuts.as_slice() } else { &[] };
            if out.submitted {
                // Enter commits the draft, then outline chords in the same batch apply to this row
                // (it has not moved yet), and only then is the line added after it.
                actions.push(LineAction { index: *i, text: text.clone(), structure: None, take_focus: false });
                for &command in row_shortcuts {
                    actions.push(LineAction { index: *i, text: None, structure: Some((command, *i)), take_focus: false });
                }
                actions.push(LineAction { index: *i, text: None, structure: Some(("smartArt.addNode", *i + 1)), take_focus: true });
            } else {
                let (structure, take_focus) = if let Some(&first) = row_shortcuts.first() {
                    (Some((first, *i)), false)
                } else if out.empty_backspace && d.nodes.get(*i).is_some_and(|node| node.text.is_empty()) && d.nodes.len() > 1 {
                    // TextField::update reports only Backspace on an already empty draft, not the deletion that empties it.
                    (Some(("smartArt.removeNode", i.saturating_sub(1))), true)
                } else {
                    (None, false)
                };
                if structure.is_some() {
                    actions.push(LineAction { index: *i, text: text.clone(), structure, take_focus });
                    for &command in row_shortcuts.iter().skip(1) {
                        actions.push(LineAction { index: *i, text: None, structure: Some((command, *i)), take_focus: false });
                    }
                }
            }
        }
        if let Some((command, fallback, take_focus)) = buttons {
            let text = rows.iter().find(|(i, _, _)| *i == index).and_then(|(_, _, text)| text.clone());
            actions.push(LineAction { index, text, structure: Some((command, fallback)), take_focus });
        }
        let requested_shown = requested_focus.is_some_and(|i| rows.iter().any(|(index, _, _)| *index == i));
        (actions, focused_row, requested_shown)
    });
    let actions = pane
        .settle(|_, (actions, focused_row, requested_shown)| {
            ctx.data_mut(|data| data.insert_temp(focus_key, focused_row.is_some()));
            if let Some(row) = *focused_row {
                app.ui.smartart_row = row;
            } else if !taken.is_empty() {
                // Focus ended outside the text pane, so the chords belong to whatever has focus.
                ctx.input_mut(|input| input.events.extend(taken.iter().cloned()));
            }
            if *requested_shown {
                app.smartart_focus = None;
            }
            std::mem::take(actions)
        })
        .unwrap_or_default();
    for action in actions {
        if let Some(text) = action.text
            && let Some(current) = texts.get_mut(action.index)
            && *current != text
        {
            if app.run("smartArt.setNodes", json!({"id": gid.0, "index": action.index, "text": text})).is_err() {
                continue;
            }
            *current = text;
        }
        let Some((command, fallback)) = action.structure else { continue };
        let mut params = json!({"id": gid.0, "index": action.index});
        if command == "smartArt.addNode" {
            params["position"] = json!("after");
        }
        if let Ok(result) = app.run(command, params) {
            let row = result.get("index").and_then(Value::as_u64).and_then(|index| usize::try_from(index).ok()).unwrap_or(fallback);
            app.ui.smartart_row = row;
            if action.take_focus {
                app.smartart_focus = Some(row);
            }
        }
    }
}
