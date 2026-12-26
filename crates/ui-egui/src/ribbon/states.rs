//! App-scope checked states shared by command surfaces.

use craft::ui::runtime::commands::{CommandRef, CommandState, CommandStates};
use deckcraft_engine::ToolKind;
use deckcraft_engine::cmd::design::{MasterView, master_view_shown};
use serde_json::{Value, json};

use crate::state::Brightness;
use crate::{SlideApp, ViewMode};

/// Publishes the ribbon's checked states and document-dependent app actions.
pub(crate) fn publish(app: &mut SlideApp, states: &mut CommandStates) {
    let format = fmt_state(app);
    for (id, key) in [
        ("format.bold", "bold"),
        ("format.italic", "italic"),
        ("format.underline", "underline"),
        ("format.strikethrough", "strike"),
        ("format.superscript", "superscript"),
        ("format.subscript", "subscript"),
        ("format.bullets", "bullets"),
        ("format.numbering", "numbering"),
    ] {
        checked(states, id.into(), format[key].as_bool().unwrap_or(false));
    }
    if let Some(rtl) = format["rtl"].as_bool() {
        for (on, checked_value) in [(true, rtl), (false, !rtl)] {
            checked(states, CommandRef::with_params("format.rtl", json!({"on": on})), checked_value);
        }
    }
    for (id, align) in [("format.alignLeft", "l"), ("format.alignCenter", "ctr"), ("format.alignRight", "r"), ("format.justify", "just")] {
        checked(states, id.into(), format["align"].as_str() == Some(align));
    }

    // Every tool toggle the ribbon shows states whether it is the current tool, not only the current one.
    let current = &app.session.tool.kind;
    let draw = super::draw::tools().into_iter().chain(super::draw::pens()).map(|(_, _, kind)| (kind, false));
    for (kind, toggle) in draw.chain(super::table::draw_borders().map(|(_, _, kind)| (kind, true))) {
        checked(states, tool_ref(&kind, toggle), &kind == current);
    }
    for toggle in [false, true] {
        checked(states, tool_ref(current, toggle), true);
    }
    for (id, mode) in [
        ("view.normal", ViewMode::Normal),
        ("view.outline", ViewMode::Outline),
        ("view.sorter", ViewMode::Sorter),
        ("view.notesPage", ViewMode::NotesPage),
    ] {
        checked(states, id.into(), app.ui.view == mode);
    }
    for (id, which) in [("view.slideMaster", MasterView::Slide), ("view.handoutMaster", MasterView::Handout), ("view.notesMaster", MasterView::Notes)]
    {
        checked(states, CommandRef::with_params(id, json!({"toggle": true})), master_view_shown(&app.session, which));
    }
    for (id, on) in [
        ("app.home", app.backstage_open()),
        ("format.painter", app.session.painter.is_some()),
        ("animation.painter", app.session.anim_painter.is_some()),
        ("animation.preview", app.anim_preview_active()),
        ("slide.hide", app.session.active().and_then(|st| st.current_slide()).is_some_and(|slide| slide.hidden)),
        ("show.presenter", app.ui.presenter_view),
        ("view.ruler", app.ui.ruler),
        ("view.gridlines", app.ui.gridlines),
        ("view.guides", app.ui.guides),
        ("view.notes", app.ui.notes),
        ("view.grayscale", app.ui.grayscale),
        ("view.dark", app.ui.brightness == Brightness::Dark),
        ("view.newWindow", app.doc_window.is_some()),
    ] {
        checked(states, id.into(), on);
    }
    if app.presenter_disabled {
        states.set("show.presenter", CommandState::new().enabled(false));
    }
    for n in [1, 2, 3, 4, 6, 9] {
        checked(states, CommandRef::with_params("view.handoutPerPage", json!({"n": n})), app.ui.handout_per_page == n);
    }

    let has_doc = app.session.active().is_some();
    for id in ["app.find", "show.start"] {
        states.set(id, CommandState::new().enabled(has_doc));
    }
    states.set(
        CommandRef::with_params("view.pane", json!({"pane": "comments", "toggle": true})),
        CommandState::new().enabled(has_doc).checked(app.ui.pane.as_deref() == Some("comments")),
    );
}

fn checked(states: &mut CommandStates, command: CommandRef, on: bool) {
    // An exact parameter row must retain the eligibility its bare command supplied.
    let state = states.get(&command).or_else(|| states.get(&CommandRef::new(&command.id))).cloned().unwrap_or_default();
    states.set(command, state.checked(on));
}

/// The command reference shared by a tool control and its checked-state publisher.
pub(crate) fn tool_ref(kind: &ToolKind, toggle: bool) -> CommandRef {
    let mut params = serde_json::to_value(kind).unwrap_or_default();
    if toggle {
        params["toggle"] = json!(true);
    }
    CommandRef::with_params("tool.set", params)
}

/// The effective formatting at the selection, or an empty object without a selection.
pub fn fmt_state(app: &mut SlideApp) -> Value {
    if app.session.active().is_none_or(|d| d.selection.shapes.is_empty() && d.selection.text.is_none()) {
        return json!({});
    }
    app.session.execute("format.state", &json!({})).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use deckcraft_engine::{Session, Target};
    use egui::accesskit::{Role, Toggled};
    use egui_kittest::kittest::{NodeT, Queryable};
    use serde_json::json;

    use crate::{Services, test_harness::harness};

    #[test]
    fn home_text_direction_menu_sets_rtl_and_ltr_paragraphs() -> deckcraft_engine::Result<()> {
        let mut h = harness(Session::with_new(), Services::default());
        let title = h.state().session.doc()?.current_slide().unwrap().shapes[0].id.0;
        h.state_mut().session.execute("text.edit", &json!({"id": title}))?;
        h.state_mut().session.execute("text.insert", &json!({"text": "Retrait 2024 (سنة) فقط"}))?;
        h.run_steps(3);
        let format = h.state_mut().session.execute("format.state", &json!({}))?;
        assert!(format["rtl"].is_null());

        h.get_by_role_and_label(Role::Button, "Text Direction").click();
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(Role::MenuItem, "Right-to-left paragraph").accesskit_node().toggled(), None);
        assert_eq!(h.get_by_role_and_label(Role::MenuItem, "Left-to-right paragraph").accesskit_node().toggled(), None);
        h.get_by_role_and_label(Role::MenuItem, "Left-to-right paragraph").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Text Direction").click();
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(Role::MenuItemCheckBox, "Right-to-left paragraph").accesskit_node().toggled(), Some(Toggled::False));
        assert_eq!(h.get_by_role_and_label(Role::MenuItemCheckBox, "Left-to-right paragraph").accesskit_node().toggled(), Some(Toggled::True));
        h.get_by_role_and_label(Role::MenuItemCheckBox, "Right-to-left paragraph").click();
        h.run_steps(3);
        assert_eq!(h.state().session.doc()?.current_slide().unwrap().shapes[0].text.as_ref().unwrap().paragraphs[0].props.rtl, Some(true));
        h.get_by_role_and_label(Role::Button, "Text Direction").click();
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(Role::MenuItemCheckBox, "Right-to-left paragraph").accesskit_node().toggled(), Some(Toggled::True));
        assert_eq!(h.get_by_role_and_label(Role::MenuItemCheckBox, "Left-to-right paragraph").accesskit_node().toggled(), Some(Toggled::False));
        h.get_by_role_and_label(Role::MenuItemCheckBox, "Right-to-left paragraph").click();
        h.run_steps(3);
        assert_eq!(h.state().session.doc()?.current_slide().unwrap().shapes[0].text.as_ref().unwrap().paragraphs[0].props.rtl, Some(true));
        h.get_by_role_and_label(Role::Button, "Text Direction").click();
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(Role::MenuItemCheckBox, "Right-to-left paragraph").accesskit_node().toggled(), Some(Toggled::True));
        assert_eq!(h.get_by_role_and_label(Role::MenuItemCheckBox, "Left-to-right paragraph").accesskit_node().toggled(), Some(Toggled::False));
        h.get_by_role_and_label(Role::MenuItemCheckBox, "Left-to-right paragraph").click();
        h.run_steps(3);
        assert_eq!(h.state().session.doc()?.current_slide().unwrap().shapes[0].text.as_ref().unwrap().paragraphs[0].props.rtl, Some(false));
        h.get_by_role_and_label(Role::Button, "Text Direction").click();
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(Role::MenuItemCheckBox, "Right-to-left paragraph").accesskit_node().toggled(), Some(Toggled::False));
        assert_eq!(h.get_by_role_and_label(Role::MenuItemCheckBox, "Left-to-right paragraph").accesskit_node().toggled(), Some(Toggled::True));
        h.state_mut().session.execute("edit.undo", &json!({}))?;
        h.run_steps(3);
        assert_eq!(h.state().session.doc()?.current_slide().unwrap().shapes[0].text.as_ref().unwrap().paragraphs[0].props.rtl, Some(true));
        assert_eq!(h.get_by_role_and_label(Role::MenuItemCheckBox, "Right-to-left paragraph").accesskit_node().toggled(), Some(Toggled::True));
        assert_eq!(h.get_by_role_and_label(Role::MenuItemCheckBox, "Left-to-right paragraph").accesskit_node().toggled(), Some(Toggled::False));
        Ok(())
    }

    #[test]
    fn a_toggle_shows_checked_while_the_state_it_changes_holds() -> deckcraft_engine::Result<()> {
        let mut h = harness(Session::with_new(), Services::default());
        h.ctx.on_end_pass(
            "ribbon checked states across passes",
            Arc::new(|ui| {
                if ui.ctx().current_pass_index() == 0 {
                    ui.ctx().request_discard("publish checked states again in the same frame");
                }
            }),
        );
        h.get_by_role_and_label(Role::Tab, "View").click();
        h.run_steps(3);
        let off = h.get_by_role_and_label(Role::Button, "Slide Master").accesskit_node().toggled();
        assert_eq!(off, Some(Toggled::False));
        h.get_by_role_and_label(Role::Button, "Slide Master").click();
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(Role::Button, "Slide Master").accesskit_node().toggled(), Some(Toggled::True));
        assert_ne!(h.state().session.doc()?.selection.target, Target::Slides);
        h.get_by_role_and_label(Role::Button, "Slide Master").click();
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(Role::Button, "Slide Master").accesskit_node().toggled(), off);
        assert_eq!(h.state().session.doc()?.selection.target, Target::Slides);

        h.get_by_role_and_label(Role::Tab, "Draw").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Black Pen").click();
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(Role::Button, "Black Pen").accesskit_node().toggled(), Some(Toggled::True));
        assert_eq!(h.get_by_role_and_label(Role::Button, "Select").accesskit_node().toggled(), off);
        Ok(())
    }
}
