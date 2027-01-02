//! Title bar, ribbon tabs and the ribbon card with every tab's groups.

use craft::menu::ribbon::{RibbonBody, RibbonFit, RibbonLook};
use craft::menu::{Ribbon, RibbonMenuRequest, RibbonTab};
use craft::ui::contract::{Bind, BodyCx, Show as _};
use craft::ui::menu::MenuItem;
use craft::ui::runtime::commands;
use deckcraft_engine::Target;
use deckcraft_model::ShapeKind;
use egui::Ui;
use serde_json::{Value, json};

use crate::SlideApp;
use crate::icons::Icon;

mod animations;
mod arrange;
mod chart;
mod design;
pub(crate) mod diagram_thumbs;
mod draw;
pub(crate) mod fonts;
mod galleries;
mod home;
mod insert;
mod masters;
mod picture_format;
mod playback;
pub mod qat;
mod review;
mod shape_format;
mod slide_show;
mod smartart;
pub(crate) mod states;
mod table;
mod title_bar;
mod transitions;
mod view;

use animations::animations;
use chart::chart_design;
use design::design;
pub use design::paint_theme_tile;
use draw::draw;
pub use galleries::{cref_param, preset_outline};
pub(crate) use galleries::{diagram_layout_selection, diagram_layout_tiles};
use home::home;
use insert::insert;
use masters::{handout_master, notes_master, slide_master};
use picture_format::picture_format;
use playback::playback;
use review::review;
use shape_format::shape_format;
use slide_show::{record, slide_show};
use smartart::smartart_design;
pub use states::fmt_state;
use table::{table_design, table_layout};
pub use title_bar::title_bar;
use transitions::transitions;
pub(crate) use view::ZoomPick;
use view::view;

const ELEMENT_CONTEXTUAL_TABS: [&str; 7] = ["Shape Format", "Picture Format", "Table Design", "Layout", "Chart Design", DIAGRAM_TAB_ID, "Playback"];

/// Which contextual tabs apply to the selection.
fn contextual(app: &SlideApp) -> Vec<&'static str> {
    let mut v = vec![];
    let Some(st) = app.session.active() else { return v };
    if st.selection.target == Target::Handout {
        v.push("Handout Master");
    } else if st.selection.target == Target::NotesMaster {
        v.push("Notes Master");
    } else if st.selection.target != Target::Slides {
        v.push("Slide Master");
    }
    let shapes = st.selected_shapes();
    if shapes.iter().any(|s| matches!(s.kind, ShapeKind::Shape | ShapeKind::Group { .. } | ShapeKind::Connector { .. }))
        || st.selection.text.is_some()
    {
        v.push("Shape Format");
    }
    if shapes.iter().any(|s| matches!(s.kind, ShapeKind::Picture { .. })) {
        v.push("Picture Format");
    }
    if shapes.iter().any(|s| matches!(s.kind, ShapeKind::Table(_))) || st.selection.text.as_ref().is_some_and(|t| t.cell.is_some()) {
        v.push("Table Design");
        v.push("Layout");
    }
    if deckcraft_engine::cmd::smartart::selected(st).is_some() {
        v.push(DIAGRAM_TAB_ID);
    }
    if shapes.iter().any(|s| matches!(s.kind, ShapeKind::Chart(_))) {
        v.push("Chart Design");
    }
    if shapes.iter().any(|s| matches!(s.kind, ShapeKind::Media(_))) {
        v.push("Playback");
    }
    // Keep the currently open element-specific contextual tab (e.g. Picture Format) open while
    // switching slides with nothing selected yet, so editing pictures across many slides stays in
    // Picture Format until another element type (like a shape) or another tab is selected.
    if shapes.is_empty()
        && st.selection.text.is_none()
        && let Some(&sticky) = ELEMENT_CONTEXTUAL_TABS.iter().find(|&&t| t == app.ui.tab)
    {
        if sticky == "Table Design" || sticky == "Layout" {
            for tab in ["Table Design", "Layout"] {
                if !v.contains(&tab) {
                    v.push(tab);
                }
            }
        } else if !v.contains(&sticky) {
            v.push(sticky);
        }
    }
    v
}

// This is an existing saved/control-channel key, not the displayed label.
const DIAGRAM_TAB_ID: &str = "SmartArt Design";

fn tab_label(id: &str) -> &str {
    if id == DIAGRAM_TAB_ID { "Diagram Design" } else { id }
}

const TABS: [&str; 10] = ["Home", "Insert", "Draw", "Design", "Transitions", "Animations", "Slide Show", "Record", "Review", "View"];

/// A ribbon tab's stable identity, independent of its displayed words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TabKey {
    /// Opens the backstage without replacing the saved document tab.
    File,
    /// A saved document tab key.
    Tab(&'static str),
}

struct TabEntry {
    key: TabKey,
    label: &'static str,
    contextual: bool,
}

// PLAN: plan error: RibbonTab fields are private; tab entries own static keys, labels and contextual roles for both consumers.
fn tab_entries(app: &SlideApp) -> Vec<TabEntry> {
    std::iter::once(TabEntry { key: TabKey::File, label: "File", contextual: false })
        .chain(TABS.into_iter().map(|id| TabEntry { key: TabKey::Tab(id), label: tab_label(id), contextual: false }))
        .chain(contextual(app).into_iter().map(|id| TabEntry { key: TabKey::Tab(id), label: tab_label(id), contextual: true }))
        .collect()
}

fn current_key(app: &SlideApp) -> TabKey {
    tab_entries(app)
        .into_iter()
        .find_map(|entry| match entry.key {
            TabKey::Tab(id) if id == app.ui.tab => Some(entry.key),
            _ => None,
        })
        .unwrap_or(TabKey::Tab(TABS[0]))
}

/// The standard tabs followed by the selection's contextual tabs, with saved keys intact.
pub(crate) fn tabs(app: &SlideApp) -> Vec<RibbonTab<TabKey>> {
    tab_entries(app)
        .into_iter()
        .map(|entry| {
            // `entry.key` is the tab's saved id; only its caption follows the interface language.
            let tab = RibbonTab::new(entry.key, tl!(entry.label));
            if entry.contextual { tab.contextual() } else { tab }
        })
        .collect()
}

fn ribbon_id() -> egui::Id {
    // This host belongs to the root window; another window needs its own explicit owner.
    egui::Id::unique((egui::ViewportId::ROOT, "deckcraft.ribbon"))
}

struct QatPick {
    remove: bool,
    id: String,
    params: Value,
    label: String,
    icon: String,
}

fn qat_menu(ui: &mut Ui, request: &RibbonMenuRequest, _cx: &mut BodyCx<'_>, items: &[qat::QatItem], pick: &mut Option<QatPick>) {
    let Some(cmd) = &request.command else { return };
    let remove = items.iter().any(|item| item.same(&cmd.id, &cmd.params));
    let label = if remove { "Remove from Quick Access Toolbar" } else { "Add to Quick Access Toolbar" };
    if MenuItem::new(tl!(label)).show(ui).ran {
        let resolved = commands::resolve(ui.ctx(), cmd.clone());
        let icon = resolved
            .icon
            .as_deref()
            .and_then(Icon::from_name)
            .or_else(|| qat::common().into_iter().find(|item| item.id == cmd.id).and_then(|item| Icon::from_name(&item.icon)))
            .unwrap_or(Icon::More);
        *pick = Some(QatPick {
            remove,
            id: cmd.id.clone(),
            params: cmd.params.clone(),
            // The catalogue's English label: a command's state may title it in the interface language.
            label: resolved.catalog_label.as_deref().unwrap_or(&resolved.label).replace('\n', " "),
            icon: icon.name().into(),
        });
    }
}

/// Tab row and the ribbon card.
pub fn show(app: &mut SlideApp, ui: &mut Ui) {
    let current = current_key(app);
    if let TabKey::Tab(id) = current
        && app.ui.tab != id
    {
        app.ui.tab = id.into();
    }
    let tabs = tabs(app);
    let mut collapsed = app.ui.ribbon_collapsed;
    let qat_items = app.ui.qat.clone();
    let mut pick = None;
    let mut menu = |ui: &mut Ui, request: &RibbonMenuRequest, cx: &mut BodyCx<'_>| qat_menu(ui, request, cx, &qat_items, &mut pick);
    let output = Ribbon::new("Ribbon", &tabs, Bind::given(current))
        .id(ribbon_id())
        .look(RibbonLook::new(30, 17).tabs(3).row(22).arrow(10).one_line(8).body(RibbonBody::Card).untitled().fit(RibbonFit::Scroll))
        .minimised(Bind::bound(&mut collapsed))
        .context_menu(&mut menu)
        .show(ui, |row, key| match key {
            TabKey::Tab("Home") => home(app, row),
            TabKey::Tab("Insert") => insert(app, row),
            TabKey::Tab("Draw") => draw(app, row),
            TabKey::Tab("Design") => design(app, row),
            TabKey::Tab("Transitions") => transitions(app, row),
            TabKey::Tab("Animations") => animations(app, row),
            TabKey::Tab("Slide Show") => slide_show(app, row),
            TabKey::Tab("Record") => record(app, row),
            TabKey::Tab("Review") => review(app, row),
            TabKey::Tab("View") => view(app, row),
            TabKey::Tab("Shape Format") => shape_format(app, row),
            TabKey::Tab("Picture Format") => picture_format(app, row),
            TabKey::Tab("Table Design") => table_design(app, row),
            TabKey::Tab("Layout") => table_layout(app, row),
            TabKey::Tab("Chart Design") => chart_design(app, row),
            TabKey::Tab(DIAGRAM_TAB_ID) => smartart_design(app, row),
            TabKey::Tab("Playback") => playback(app, row),
            TabKey::Tab("Slide Master") => slide_master(app, row),
            TabKey::Tab("Handout Master") => handout_master(app, row),
            TabKey::Tab("Notes Master") => notes_master(app, row),
            TabKey::File | TabKey::Tab(_) => {}
        });
    if collapsed != app.ui.ribbon_collapsed {
        app.ui.ribbon_collapsed = collapsed;
    }
    if let Some(pick) = pick {
        if pick.remove {
            let _ = qat::command(app, &json!({"remove": pick.id, "params": pick.params}));
        } else {
            // A ribbon caption is an English interface string, not the caller's own text, so the
            // toolbar shows it in the current language.
            let _ = qat::add(app, &pick.id, &pick.params, Some((pick.label, false)), Icon::from_name(&pick.icon));
        }
    }
    // A click on a tab comes back as the shown tab; `picked` is the overflow menu's choice.
    if let Some(key) = output.picked.or(output.shown) {
        match key {
            TabKey::File => app.open_backstage(crate::backstage::Page::Home),
            TabKey::Tab(id) => app.ui.tab = id.into(),
        }
    }
}

/// Reads the shown root ribbon row's scroll authority, including pending jumps.
pub(crate) fn scroll_position(app: &SlideApp, ctx: &egui::Context) -> craft::behavior::ScrollPos {
    if app.show.is_some() || app.backstage.is_some() || app.session.active().is_none() {
        return craft::behavior::ScrollPos::default();
    }
    Ribbon::<TabKey>::scroll_position(ctx, ribbon_id(), &current_key(app))
}

#[cfg(test)]
mod master_layout_tests;

#[cfg(test)]
mod align_tests;

#[cfg(test)]
mod drawtable_tests;

#[cfg(test)]
mod inktoshape_tests;

#[cfg(test)]
mod picture_styles_tests;

#[cfg(test)]
mod popup_tests;

#[cfg(test)]
mod record_tests;

#[cfg(test)]
mod height_tests {
    use deckcraft_engine::Session;
    use egui_kittest::kittest::{NodeT, Queryable};
    use serde_json::json;

    use super::{TabKey, tab_entries};

    /// Every tab, contextual ones included, keeps the ribbon one height, so the canvas below never moves on a tab switch.
    #[test]
    fn every_tab_keeps_the_ribbon_one_height() {
        for insert in [("shape.insert", json!({"preset": "rect", "rect": [100, 100, 200, 100]})), ("insert.table", json!({"rows": 3, "cols": 3}))] {
            let mut session = Session::with_new();
            session.execute(insert.0, &insert.1).unwrap();
            let mut h = crate::test_harness::harness_with(
                session,
                crate::Services::default(),
                egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
                |_| {},
            );
            h.run_steps(3);
            let ribbon = |h: &egui_kittest::Harness<'_, crate::SlideApp>| h.get_by_role_and_label(egui::accesskit::Role::Group, "Ribbon").rect();
            let home = ribbon(&h);
            let tabs: Vec<_> =
                tab_entries(h.state()).into_iter().filter_map(|entry| if let TabKey::Tab(id) = entry.key { Some(id) } else { None }).collect();
            assert!(tabs.len() > 10, "the standard tabs and the selection's contextual tabs");
            for id in tabs {
                h.state_mut().ui.tab = id.into();
                h.run_steps(3);
                let shown = ribbon(&h);
                assert_eq!((shown.top(), shown.bottom()), (home.top(), home.bottom()), "{id} keeps Home's ribbon height");
            }
            // The master views' own tabs, whose placeholder groups stack the most check boxes.
            for (view, tab) in [("view.slideMaster", "Slide Master"), ("view.handoutMaster", "Handout Master"), ("view.notesMaster", "Notes Master")]
            {
                h.state_mut().session.execute(view, &json!({})).unwrap();
                h.state_mut().ui.tab = tab.into();
                h.run_steps(3);
                let selected = h.get_by_role_and_label(egui::accesskit::Role::Tab, tab).accesskit_node().is_selected();
                assert_eq!(selected, Some(true), "{tab} is the shown tab, not a fallback to Home");
                let shown = ribbon(&h);
                assert_eq!((shown.top(), shown.bottom()), (home.top(), home.bottom()), "{tab} keeps Home's ribbon height");
                h.state_mut().session.execute("view.closeMaster", &json!({})).unwrap();
            }
        }
    }
}

#[cfg(test)]
mod feature_name_tests {
    use deckcraft_engine::Session;
    use egui_kittest::kittest::{NodeT, Queryable};
    use serde_json::json;

    #[test]
    fn diagram_tab_keeps_its_saved_identity() {
        let mut session = Session::with_new();
        session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        session.execute("insert.smartArt", &json!({"kind": "process", "items": ["Plan", "Build"]})).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut h = crate::test_harness::harness_with(
            session,
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
            |p| p.control = Some(craft::automation::control::ControlChannel::new(rx)),
        );
        let saved = "SmartArt Design";
        let (request, reply) = craft::automation::control::ControlRequest::new("ui.set", json!({"tab": saved}));
        tx.send(request).unwrap();
        h.run_steps(3);
        let response = reply.try_recv().expect("the tab request was answered");
        assert!(response["ok"].as_bool().unwrap_or(false), "{response}");
        let tab = h.get_by_role_and_label(egui::accesskit::Role::Tab, "Diagram Design");
        assert!(tab.accesskit_node().is_selected().unwrap_or(false), "the saved key must select the renamed tab");
        assert_eq!(h.state().ui.tab, saved, "display words must not replace the saved key");
    }
}

#[cfg(test)]
mod sticky_tab_tests {
    use deckcraft_engine::Session;
    use serde_json::json;

    use super::contextual;

    #[test]
    fn active_element_contextual_tab_stays_across_empty_selection_and_yields_on_new_shape() {
        let session = Session::with_new();
        let mut h = crate::test_harness::harness_with(
            session,
            crate::Services::default(),
            egui_kittest::Harness::builder().with_size(egui::vec2(1440.0, 900.0)),
            |_| {},
        );
        h.state_mut().ui.tab = "Picture Format".into();
        assert!(contextual(h.state()).contains(&"Picture Format"));

        // Table Design and Layout travel together as a pair.
        h.state_mut().ui.tab = "Table Design".into();
        let table_tabs = contextual(h.state());
        assert!(table_tabs.contains(&"Table Design"));
        assert!(table_tabs.contains(&"Layout"));

        // Selecting a regular shape replaces the sticky tab with that shape's contextual tab.
        h.state_mut().ui.tab = "Picture Format".into();
        h.state_mut().session.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100]})).unwrap();
        let shape_tabs = contextual(h.state());
        assert!(shape_tabs.contains(&"Shape Format"));
        assert!(!shape_tabs.contains(&"Picture Format"));
    }
}
