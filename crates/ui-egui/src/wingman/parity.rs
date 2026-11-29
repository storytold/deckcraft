use super::*;
use std::collections::BTreeSet;

#[test]
fn ribbon_opens_a_writable_composer_and_sends_without_editing_the_document() {
    use egui_kittest::kittest::{NodeT, Queryable};
    let mut app = SlideApp::new(deckcraft_engine::Session::with_new(), crate::Services::default());
    app.ui.show_wingman = true;
    let before = app.target();
    let mut h =
        egui_kittest::Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1024.0, 768.0)).build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Wingman").click();
    h.run_steps(3);
    let canvas = h.state().canvas_rect.expect("the editor canvas stays visible");
    assert!(canvas.right() <= h.get_by_label("Wingman message").rect().left(), "the canvas cannot cover the dock");
    h.get_by_label("Wingman message").click();
    h.run_steps(2);
    h.get_by_label("Wingman message").type_text("/help");
    h.run_steps(2);
    assert_eq!(h.get_by_label("Wingman message").value().as_deref(), Some("/help"));
    let send = h.get_by_label("Send").rect();
    h.get_by_label("Send").hover();
    h.run_steps(1);
    let pointer =
        |pressed| egui::Event::PointerButton { pos: send.center(), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    h.event(pointer(true));
    h.run_steps(1);
    let at_press = h.get_by_label("Send").rect();
    h.event(pointer(false));
    h.run_steps(3);
    let at_release = h.get_by_label("Send").rect();
    let draft = h.get_by_label("Wingman message").value();
    assert_eq!(draft.unwrap_or_default(), "", "Send moved: before={send:?}, pressed={at_press:?}, released={at_release:?}");
    assert!(
        h.root()
            .children_recursive()
            .any(|node| { [node.accesskit_node().label(), node.value()].into_iter().flatten().any(|text| text.starts_with("References:")) }),
        "the transcript contains the local command's reply"
    );
    assert_eq!(h.state().target(), before, "typing into the dock never edits the document");
    h.get_by_label("Close Wingman").click();
    h.run_steps(2);
    assert!(h.query_by_label("Wingman message").is_none());
    assert!(h.get_by_label("Wingman").is_focused(), "closing returns the keyboard to the ribbon");
}

#[test]
fn command_index_matches_the_advertised_host_contract() {
    let host = SlideApp::new(deckcraft_engine::Session::with_new(), crate::Services::default());
    let tools = host.tools();
    let names: BTreeSet<_> = tools.iter().map(Tool::name).collect();
    assert_eq!(tools.len(), names.len(), "duplicate Wingman tool");
    let index = include_str!("../../../../docs/wingman-commands.md");
    let documented: BTreeSet<_> = index.lines().filter_map(|line| line.strip_prefix("| `")?.split_once("` |").map(|(name, _)| name)).collect();
    assert_eq!(names, documented, "update the command index with the editor contract");
    for (name, writes) in [("document_inspect", false), ("picture_useAttachment", true)] {
        assert_eq!(tools.iter().find(|tool| tool.name() == name).map(Tool::writes), Some(writes), "{name} access");
    }
}
