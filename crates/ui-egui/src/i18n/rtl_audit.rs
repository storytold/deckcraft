#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};

use super::*;
use crate::test_harness::harness;
use crate::{Services, SlideApp};

fn run(h: &mut Harness<'_, SlideApp>, command: &str, params: Value) {
    h.state_mut().run(command, params).unwrap_or_else(|e| panic!("{command}: {e}"));
    h.run_steps(3);
}

fn mirrored(h: &Harness<'_, SlideApp>, at: &str) {
    let tab = h.get_by_role_and_label(Role::Tab, "Insert").rect();
    assert!(tab.center().x > h.ctx.content_rect().center().x, "{at}: the ribbon tabs run from the right");
    let slide = h.state().canvas_view.quad(craft::behavior::kurbo::Rect::new(0.0, 0.0, 100.0, 100.0));
    assert!(slide[0].x < slide[1].x, "{at}: the slide is not mirrored");
}

#[test]
fn every_tab_dialog_pane_and_view_lays_out_right_to_left() {
    use_fixture("ar", "@id\tlanguage.name\tالعربية\n");
    let mut session = Session::with_new();
    session.execute("insert.table", &json!({"rows": 2, "cols": 2})).unwrap();
    let mut h = harness(session, Services::default());
    run(&mut h, "app.language", json!({"language": "ar"}));

    for tab in ["Home", "Insert", "Draw", "Design", "Transitions", "Animations", "Slide Show", "Record", "Review", "View", "Table Design", "Layout"] {
        run(&mut h, "view.tab", json!({"tab": tab}));
        mirrored(&h, tab);
    }
    run(&mut h, "view.tab", json!({"tab": "Home"}));

    for pane in ["format", "background", "animation", "selection", "comments", "designer", "smartart", "thesaurus", "revisions"] {
        run(&mut h, "view.pane", json!({"pane": pane}));
        mirrored(&h, pane);
    }
    run(&mut h, "view.pane", json!({}));

    for page in crate::backstage::Page::ALL {
        run(&mut h, "app.backstage", json!({"page": page.id()}));
        // The backstage side menu sits on the right.
        let nav = h.get_all_by_label("Save As").map(|n| n.rect().center().x).fold(f32::MIN, f32::max);
        assert!(nav > h.ctx.content_rect().center().x, "{}: the backstage navigation is on the right", page.id());
        run(&mut h, "app.backstage", json!({"on": false}));
    }

    for view in ["view.outline", "view.sorter", "view.notesPage", "view.slideMaster", "view.closeMaster", "view.normal"] {
        run(&mut h, view, json!({}));
        let tab = h.get_by_role_and_label(Role::Tab, "Home").rect();
        assert!(tab.center().x > h.ctx.content_rect().center().x, "{view}: the ribbon tabs run from the right");
    }

    let mut footers = 0;
    let title = h.state().session.active().and_then(|d| d.current_slide()).map(|s| s.shapes[0].id.0).unwrap();
    let typed = ["paragraph", "tabs", "hyperlink", "customShow", "find", "spelling", "about", "preferences", "accessibility"];
    for dialog in crate::dialogs::FORMS.iter().map(|(id, _)| *id).chain(typed) {
        // Some dialogs, such as Tabs, only open while text is being edited.
        run(&mut h, "text.edit", json!({"id": title}));
        h.state_mut().open_dialog(dialog, json!({}));
        h.run_steps(3);
        assert!(crate::dialogs::top_dialog(&h.ctx).is_some(), "{dialog} opens");
        // The Cancel button in the dialog footer moves to the left half.
        for cancel in h.query_all_by_label("Cancel") {
            assert!(cancel.rect().center().x < h.ctx.content_rect().center().x, "{dialog}: the footer is mirrored");
            footers += 1;
        }
        for _ in 0..3 {
            if crate::dialogs::top_dialog(&h.ctx).is_none() {
                break;
            }
            h.key_press(egui::Key::Escape);
            h.run_steps(3);
        }
        assert!(crate::dialogs::top_dialog(&h.ctx).is_none(), "{dialog} closes");
    }
    assert!(footers > 0, "no dialog footer was checked");
    mirrored(&h, "after the dialogs");

    run(&mut h, "view.newWindow", json!({"on": true}));
    run(&mut h, "view.newWindow", json!({"on": false}));
    run(&mut h, "show.start", json!({}));
    run(&mut h, "show.end", json!({}));
    mirrored(&h, "after the slide show");
    set_current(Lang::EN);
}
