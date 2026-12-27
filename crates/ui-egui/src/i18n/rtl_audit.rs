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
        run(&mut h, "app.backstage", json!({"on": false}));
        mirrored(&h, page.id());
    }

    for view in ["view.outline", "view.sorter", "view.notesPage", "view.slideMaster", "view.closeMaster", "view.normal"] {
        run(&mut h, view, json!({}));
    }
    mirrored(&h, "after the views");

    let typed = ["paragraph", "tabs", "hyperlink", "customShow", "find", "spelling", "about", "preferences", "accessibility"];
    for dialog in crate::dialogs::FORMS.iter().map(|(id, _)| *id).chain(typed) {
        h.state_mut().open_dialog(dialog, json!({}));
        h.run_steps(3);
        for _ in 0..3 {
            if crate::dialogs::open_keys(&h.ctx).is_empty() {
                break;
            }
            h.key_press(egui::Key::Escape);
            h.run_steps(3);
        }
        assert!(crate::dialogs::open_keys(&h.ctx).is_empty(), "{dialog} closes");
    }
    mirrored(&h, "after the dialogs");

    run(&mut h, "view.newWindow", json!({"on": true}));
    run(&mut h, "view.newWindow", json!({"on": false}));
    run(&mut h, "show.start", json!({}));
    run(&mut h, "show.end", json!({}));
    mirrored(&h, "after the slide show");
    set_current(Lang::EN);
}
