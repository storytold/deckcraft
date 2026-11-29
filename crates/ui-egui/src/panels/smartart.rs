use craft::behavior::{EditEvent, Mixed};
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Gap, Props as _, Show as _, ShowContainer as _, Sizing};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::runtime::focus::FocusRequest;
use craft::ui::text::TextField;

use super::{SlideApp, Ui, Value, json};

struct LineAction {
    index: usize,
    text: Option<String>,
    structure: Option<(&'static str, usize)>,
}

/// SmartArt Text Pane: one line per node, indented by level. Enter adds a line after, Tab and
/// Shift+Tab demote and promote, Backspace in an empty line removes it.
pub(super) fn smartart(app: &mut SlideApp, ui: &mut Ui) {
    let Some((gid, d)) = app.session.active().and_then(deckcraft_engine::cmd::smartart::selected) else {
        Text::new("Select a Diagram graphic to edit its text.").show(ui);
        return;
    };
<<<<<<< HEAD
    let mut texts: Vec<String> = d.nodes.iter().map(|node| node.text.clone()).collect();
    let requested_focus = app.smartart_focus;
    let active_row = app.ui.smartart_row;
    let mut pane = Stack::new().sizing(Sizing::FillWidth).gap(Gap::Row).show(ui, |ui, _| {
        let rows = Stack::new()
            .sizing(Sizing::FillWidth)
            .gap(Gap::Tight)
            .show(ui, |ui, _| {
                Text::new("Type your text here").shade(Shade::Muted).show(ui);
                let mut rows = Vec::with_capacity(d.nodes.len());
                for (i, node) in d.nodes.iter().enumerate() {
                    let line = Row::new().indent(node.level).id_salt((gid.0, i)).show(ui, |ui, _| {
                        Text::new("•").show(ui);
                        let mut field = TextField::new("Diagram text", Bind::given(node.text.clone()))
                            .id_salt((gid.0, i))
                            .placeholder("Diagram text")
                            .sizing(Sizing::FillWidth)
                            .submits()
                            .tab_reports()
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
        let focused_row = rows.iter().find(|(_, out, _)| out.response.has_focus()).map(|(i, _, _)| *i);
        let index = focused_row.unwrap_or(active_row).min(d.nodes.len().saturating_sub(1));
        let buttons = Row::new()
            .show(ui, |ui, _| {
                let add = Button::new("+ Add").show(ui).clicked();
                let remove = Button::new("Remove").show(ui).clicked();
                if remove && !d.nodes.is_empty() {
                    Some(("smartArt.removeNode", index.saturating_sub(1)))
                } else if add {
                    Some(("smartArt.addNode", index + 1))
                } else {
                    None
                }
            })
            .inner
            .flatten();
        let mut actions = Vec::new();
        for (i, out, text) in &rows {
            for event in out.events.iter() {
                // A typing run that begins and commits in one pass is folded into Set.
                if let EditEvent::Commit { after, .. } | EditEvent::Set { after, .. } = event {
                    actions.push(LineAction { index: *i, text: Some(after.clone()), structure: None });
                }
            }
            let structure = if out.submitted {
                Some(("smartArt.addNode", *i + 1))
            } else if let Some(demote) = out.tab {
                Some((if demote { "smartArt.demote" } else { "smartArt.promote" }, *i))
            } else if out.empty_backspace && d.nodes.get(*i).is_some_and(|node| node.text.is_empty()) && d.nodes.len() > 1 {
                // TextField::update reports only Backspace on an already empty draft, not the deletion that empties it.
                Some(("smartArt.removeNode", i.saturating_sub(1)))
            } else {
                None
            };
            if structure.is_some() {
                actions.push(LineAction { index: *i, text: text.clone(), structure });
=======
    let texts: Vec<String> = d.nodes.iter().map(|n| n.text.clone()).collect();
    let focused_any = crate::framework::widget_has_keyboard(ui.ctx()) || app.ui.smartart_focus.is_some();
    if app.ui.smartart_drafts.0 != gid.0 || app.ui.smartart_drafts.1.len() != texts.len() || !focused_any {
        app.ui.smartart_drafts = (gid.0, texts.clone());
    }
    let mut drafts = std::mem::take(&mut app.ui.smartart_drafts.1);
    let mut action: Option<(&str, Value)> = None;
    let mut commit: Option<usize> = None;
    let mut focus_row: Option<usize> = None;
    ui.label(egui::RichText::new("Type your text here").color(Tokens::get(ui.ctx()).text_dim));
    ui.add_space(4.0);
    for (i, node) in d.nodes.iter().enumerate() {
        let Some(draft) = drafts.get_mut(i) else { break };
        let id = egui::Id::unique(("smartart_line", gid.0, i));
        ui.horizontal(|ui| {
            ui.add_space(16.0 * node.level as f32);
            ui.label("•");
            // The line keeps Tab for its own command; Escape leaves it.
            let te = egui::TextEdit::singleline(draft).id(id).hint_text("Diagram text").desired_width(f32::INFINITY).lock_focus(true);
            let r = ui.add(te);
            if app.ui.smartart_focus == Some(i) {
                r.request_focus();
                app.ui.smartart_focus = None;
            }
            if r.gained_focus() || r.has_focus() {
                app.ui.smartart_row = i;
            }
            if r.has_focus() {
                let back = ui.input(|inp| inp.key_pressed(egui::Key::Backspace));
                if back && draft.is_empty() && texts.get(i).is_some_and(String::is_empty) && d.nodes.len() > 1 {
                    action = Some(("smartArt.removeNode", json!({"index": i})));
                    focus_row = Some(i.saturating_sub(1));
                }
                let (tab, shift) = ui.input(|inp| (inp.key_pressed(egui::Key::Tab), inp.modifiers.shift));
                if tab {
                    action = Some((if shift { "smartArt.promote" } else { "smartArt.demote" }, json!({"index": i})));
                    focus_row = Some(i);
                    commit = Some(i);
                }
            }
            if r.lost_focus() {
                if ui.input(|inp| inp.key_pressed(egui::Key::Enter)) {
                    action = Some(("smartArt.addNode", json!({"index": i, "position": "after"})));
                    focus_row = Some(i + 1);
                }
                commit = Some(i);
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
            }
        }
        if buttons.is_some() {
            let text = rows.iter().find(|(i, _, _)| *i == index).and_then(|(_, _, text)| text.clone());
            actions.push(LineAction { index, text, structure: buttons });
        }
        let requested_shown = requested_focus.is_some_and(|i| rows.iter().any(|(index, _, _)| *index == i));
        (actions, focused_row, requested_shown)
    });
    let actions = pane
        .settle(|_, (actions, focused_row, requested_shown)| {
            if let Some(row) = *focused_row {
                app.ui.smartart_row = row;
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
            app.smartart_focus = Some(row);
        }
    }
}
