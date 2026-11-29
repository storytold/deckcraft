//! Slide and master thumbnails, their selection, section actions and context menu.

use std::collections::{BTreeMap, HashMap};

use craft::behavior::{IconId, Selection, SelectionModel as _, keyed};
use craft::ui::contract::overlay::Anchor;
use craft::ui::contract::{
    Bind, BodyCx, CollectionEvent, Props as _, ReorderRule, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, WordSetCx as _,
};
use craft::ui::display::Divider;
use craft::ui::list::{List, ListRow, ThumbAspect, ThumbSize};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::commands::{CommandRef, CommandState, Commands as _, EditCommands};
use craft::ui::runtime::env::Env;
use craft::ui::tile_grid::{CaptionPlace, ColumnRule, GridEvent, HeaderScroll, PictureEdge, TailRow, Tile, TileGrid, TileGroup, TileMark};
use deckcraft_engine::Target;
use egui::{Response, Ui};
use serde_json::json;

use crate::SlideApp;
use crate::thumb_source::{self, DeckThumbs, ThumbKey};

// Slide ids occupy the u32 range; section headers and the action row cannot alias a slide.
const SECTION_KEYS: u64 = u32::MAX as u64 + 1;
const NEW_SLIDE: u64 = u64::MAX;

craft::ui::words! {
    struct ThumbWords {
        slides: plain = "Slides";
        masters: plain = "Masters";
        new_slide: plain = "+ New Slide";
        has_animation: plain = "Has animation or transition";
        slide_menu: plain = "Slide";
        section_menu: plain = "Section";
        layout: plain = "Layout";
        rename_section: plain = "Rename Section…";
        remove_section: plain = "Remove Section";
        // A menu label's `&` marks its mnemonic letter; `&&` is a literal ampersand.
        remove_section_slides: plain = "Remove Section && Slides";
        move_section_up: plain = "Move Section Up";
        move_section_down: plain = "Move Section Down";
        reset_slide: plain = "Reset Slide";
        format_background: plain = "Format Background…";
        show_slide: plain = "Show Slide";
        hide_slide: plain = "Hide Slide";
        master: template "panels.slideMaster" = "{name} Slide Master";
        slide: template "panels.slideNumber" = "Slide {number}";
        section: template "panels.sectionCount" = "{name} ({count})";
    }
}

/// Shows the slide grid or master tree inside the editor's thumbnail pane.
pub(crate) fn body(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>) {
    let Some(state) = app.session.active() else { return };
    if state.selection.target != Target::Slides {
        master_list(app, ui, cx);
        return;
    }
    let (doc, uid) = (state.doc.clone(), state.uid);
    let current = doc.slides.get(state.selection.slide).map(|slide| u64::from(slide.id.0));
    // PLAN: plan error: slide.selectSlides cannot round-trip the collection's range anchor.
    let mut selection = Selection::new(state.selection.slides.iter().map(|id| u64::from(id.0)).collect(), current, current);
    let words = cx.words::<ThumbWords>();
    let store = thumb_source::thumbnails(ui.ctx());
    let pictures = DeckThumbs::new(doc.clone(), app.ui.grayscale);
    let aspect = ThumbAspect::from_ratio((doc.slide_size.width / doc.slide_size.height) as f32);
    let index: HashMap<_, _> = doc.slides.iter().enumerate().map(|(at, slide)| (u64::from(slide.id.0), at)).collect();
    let mut starts = BTreeMap::new();
    for (si, section) in doc.sections.iter().enumerate() {
        if let Some(at) = section.slides.first().and_then(|id| index.get(&u64::from(id.0))) {
            starts.entry(*at).or_insert(si);
        }
    }
    let sections: Vec<_> = starts.into_iter().collect();
    // A section folds here as it does in the Slide Sorter: one fold state, kept by its first slide.
    let fold = |si: usize| doc.sections[si].slides.first().map(|id| (uid, id.0));
    let groups: Vec<_> = sections
        .iter()
        .enumerate()
        .map(|(gi, &(at, si))| {
            let end = sections.get(gi + 1).map_or(doc.slides.len(), |(at, _)| *at);
            let section = &doc.sections[si];
            let count = cx.format().integer(section.slides.len() as u64);
            let title = words.section.fill(&[("name", section.name.as_str()), ("count", count.as_str())]);
            let open = fold(si).is_none_or(|key| !app.sorter.collapsed.contains(&key));
            TileGroup::new(SECTION_KEYS + si as u64, at, end - at, title).open(open)
        })
        .collect();
    let tail = [TailRow::new(NEW_SLIDE, words.new_slide.clone())];
    let source = keyed(&doc.slides, |slide: &std::sync::Arc<deckcraft_model::Slide>| u64::from(slide.id.0));
    // Measuring does not consume app requests. A real pass takes the reveal once; a second pass only applies its own events.
    let reveal = if craft::ui::runtime::measure::active(ui.ctx()) { None } else { app.slide_reveal.take().map(|id| u64::from(id.0)) };
    cx.publish(EditCommands::SelectAll, CommandState::new().enabled(!doc.slides.is_empty()));
    let mut grid = TileGrid::new(words.slides.clone())
        .id_salt(("slides", uid))
        .column_rule(ColumnRule::FillRow)
        .caption(CaptionPlace::Start)
        .aspect((doc.slide_size.width / doc.slide_size.height) as f32)
        .picture_edge(PictureEdge::Framed)
        .groups(&groups)
        .collapsible()
        .header_scroll(HeaderScroll::WithTiles)
        .tail(&tail)
        .selection(Bind::given(selection.clone()))
        .reorder(ReorderRule::new());
    if let Some(key) = reveal {
        grid = grid.reveal(key);
    }
    let out = grid.show_items(ui, &source, &mut |key, _| {
        let slide = &doc.slides[index[key]];
        let number = cx.format().integer((index[key] + 1) as u64);
        let label = words.slide.fill(&[("number", &number)]);
        let mut tile = Tile::new(number)
            .caption(CaptionPlace::Start)
            .picture(aspect, thumb_source::picture(label, ThumbKey::Slide(slide.id), &store, &pictures));
        if slide.hidden {
            tile = tile.hidden();
        }
        if !slide.animations.is_empty() || slide.transition.as_ref().is_some_and(|transition| transition.kind != "none") {
            tile = tile.mark(TileMark::new(IconId::new("star_filled"), words.has_animation.clone()));
        }
        tile
    });
    for event in out.response.events {
        match event {
            CollectionEvent::Selection { change, .. } => {
                selection.apply(change);
                let mut ids: Vec<_> =
                    doc.slides.iter().map(|slide| u64::from(slide.id.0)).filter(|id| selection.contains(id) && Some(*id) != selection.lead).collect();
                ids.extend(selection.lead.filter(|id| selection.contains(id)));
                let _ = app.run("slide.selectSlides", json!({"ids": ids, "add": false}));
            }
            CollectionEvent::Picked { key, .. } => {
                let _ = app.run("slide.go", json!({"id": key}));
            }
            CollectionEvent::Activate(NEW_SLIDE) => {
                let _ = app.run("slide.new", json!({}));
            }
            CollectionEvent::Activate(key) => {
                if let Some(at) = doc.slides.iter().position(|slide| u64::from(slide.id.0) == key) {
                    app.start_show(at, false);
                }
            }
            CollectionEvent::Reorder(edit) => {
                // ui-contract/src/contract/items/drag.rs::own_move emits no reorder for an unchanged drop;
                // a click with no drag changes nothing.
                if let Some(movement) = edit.value() {
                    // The outline includes headers; slide.move counts only the slides left after removing every moved key.
                    let grid = TileGrid::new(words.slides.clone()).groups(&groups).collapsible().tail(&tail);
                    if let Some(movement) = grid.tile_reorder(&source, movement) {
                        let _ = app.run("slide.move", json!({"ids": movement.keys, "to": movement.to}));
                    }
                }
            }
            _ => {}
        }
    }
    // The board drains commands once. A Select All with the focus in the pane is delivered to the pane, which
    // declares it, and selects slides; app commands fall through to the same run path the editor root uses.
    while let Some((command, fired)) = cx.take_command::<EditCommands>() {
        if command == EditCommands::SelectAll && fired.target.is_some() {
            let _ = app.run("edit.selectAll", json!({"scope": "slides"}));
        } else {
            app.fire(ui.ctx(), &fired);
        }
    }
    for event in out.events {
        match event {
            GridEvent::GroupMenu { group, .. } => {
                if let Some((_, si)) = sections.get(group) {
                    app.pane_menu = Some(("thumbs-section".into(), *si as u64));
                }
            }
            GridEvent::GroupOpen { group, open } => {
                if let Some(key) = sections.get(group).and_then(|(_, si)| fold(*si)) {
                    if open {
                        app.sorter.collapsed.remove(&key);
                    } else {
                        app.sorter.collapsed.insert(key);
                    }
                }
            }
            _ => {}
        }
    }
    // Requests use the control protocol's parts (`ui.contextMenu`): a slide by its index, a section by its index. A
    // requested menu hangs from its row, as the context-menu key's does; a right click's hangs at the pointer.
    let row = |key: u64| out.response.shown.iter().find(|row| row.key == key).map(|row| Anchor::Rect(row.rect));
    let header = |si: usize| {
        out.headers.iter().find(|(group, _)| sections.get(*group).is_some_and(|(_, held)| *held == si)).map(|(_, rect)| Anchor::Rect(*rect))
    };
    let request = app.pane_menu.clone();
    if let Some((_, key)) = request.as_ref().filter(|(kind, _)| kind == "thumbs-section") {
        section_menu(ui, app, *key as usize, &out.response.response, header(*key as usize));
    } else if let Some(key) = request
        .as_ref()
        .filter(|(kind, _)| kind == "thumbs")
        .and_then(|(_, at)| usize::try_from(*at).ok().and_then(|at| doc.slides.get(at)))
        .map(|slide| u64::from(slide.id.0))
    {
        slide_menu(ui, app, key, &out.response.response, row(key));
    } else if let Some(key) = out.response.menu.as_ref().map(|request| request.key).filter(|key| *key < SECTION_KEYS) {
        slide_menu(ui, app, key, &out.response.response, None);
    }
}

/// Shows the menu for a slide id, preserving a selection that already contains it. `anchor` places a menu the control
/// protocol asked for.
pub(crate) fn slide_menu(ui: &mut Ui, app: &mut SlideApp, key: u64, opener: &Response, anchor: Option<Anchor>) {
    let Some(state) = app.session.active() else { return };
    let Some(at) = state.doc.slides.iter().position(|slide| u64::from(slide.id.0) == key) else {
        app.pane_menu = None;
        return;
    };
    let slide = &state.doc.slides[at];
    let hidden = slide.hidden;
    let layouts: Vec<_> =
        state.doc.masters.first().map(|master| master.layouts.iter().map(|layout| (layout.name.clone(), layout.id.0)).collect()).unwrap_or_default();
    let words = Env::of(ui).view().words::<ThumbWords>();
    let requested = app.pane_menu.as_ref().is_some_and(|(kind, held)| kind == "thumbs" && usize::try_from(*held).is_ok_and(|held| held == at));
    let mut menu = Menu::context(words.slide_menu.clone(), opener);
    if requested {
        menu = menu.open(Bind::given(true));
        if let Some(anchor) = anchor {
            menu = menu.anchor(anchor);
        }
    }
    let out = menu.show(ui, |ui, _| {
        if !craft::ui::runtime::measure::active(ui.ctx())
            && app
                .session
                .active()
                .is_some_and(|state| state.selection.slide != at && !state.selection.slides.iter().any(|id| u64::from(id.0) == key))
        {
            let _ = app.run("slide.go", json!({"id": key}));
        }
        for id in ["edit.cut", "edit.copy", "edit.paste"] {
            let _ = MenuItem::command(CommandRef::with_params(id, json!({"scope": "slides"}))).show(ui);
        }
        let _ = Divider::horizontal().show(ui);
        for id in ["slide.new", "slide.duplicate", "slide.delete"] {
            let _ = MenuItem::command(CommandRef::new(id)).show(ui);
        }
        let _ = Divider::horizontal().show(ui);
        let _ = MenuItem::command(CommandRef::with_params("section.add", json!({"at": at}))).show(ui);
        let _ = Menu::submenu_row(ui, words.layout.clone(), |ui, _| {
            for (name, id) in &layouts {
                let _ = MenuItem::command(CommandRef::with_params("slide.layout", json!({"layout": id}))).label(name.clone()).show(ui);
            }
        });
        // The registry's labels are the ribbon's ("Reset", the pane toggle); the slide menu names what they do to the slide.
        let _ = MenuItem::command(CommandRef::new("slide.reset")).label(words.reset_slide.clone()).show(ui);
        let pane = CommandRef::with_params("view.pane", json!({"pane": "background"}));
        let _ = MenuItem::command(pane).label(words.format_background.clone()).show(ui);
        let label = if hidden { words.show_slide.clone() } else { words.hide_slide.clone() };
        let _ = MenuItem::command(CommandRef::with_params("slide.hide", json!({"index": at}))).label(label).show(ui);
    });
    if out.closed.is_some() && requested {
        app.pane_menu = None;
    }
}

fn section_menu(ui: &mut Ui, app: &mut SlideApp, at: usize, opener: &Response, anchor: Option<Anchor>) {
    let Some(section) = app.session.active().and_then(|state| state.doc.sections.get(at)) else {
        app.pane_menu = None;
        return;
    };
    let name = section.name.clone();
    let words = Env::of(ui).view().words::<ThumbWords>();
    let mut menu = Menu::context(words.section_menu.clone(), opener).open(Bind::given(true));
    if let Some(anchor) = anchor {
        menu = menu.anchor(anchor);
    }
    let out = menu.show(ui, |ui, cx| {
        if MenuItem::new(words.rename_section.clone()).show(ui).ran {
            app.open_dialog("renameSection", json!({"index": at, "name": name}));
            cx.request_close();
        }
        for (label, id, params) in [
            (words.remove_section.clone(), "section.remove", json!({"index": at})),
            (words.remove_section_slides.clone(), "section.remove", json!({"index": at, "slides": true})),
            (words.move_section_up.clone(), "section.move", json!({"index": at, "to": at.saturating_sub(1)})),
            (words.move_section_down.clone(), "section.move", json!({"index": at, "to": at + 1})),
        ] {
            let _ = MenuItem::command(CommandRef::with_params(id, params)).label(label).show(ui);
        }
    });
    if out.closed.is_some() {
        app.pane_menu = None;
    }
}

fn master_list(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>) {
    let Some(state) = app.session.active() else { return };
    let doc = state.doc.clone();
    let uid = state.uid;
    let target = state.selection.target;
    let words = cx.words::<ThumbWords>();
    let store = thumb_source::thumbnails(ui.ctx());
    let pictures = DeckThumbs::new(doc.clone(), app.ui.grayscale);
    let aspect = ThumbAspect::from_ratio((doc.slide_size.width / doc.slide_size.height) as f32);
    let mut rows = Vec::new();
    for (mi, master) in doc.masters.iter().enumerate() {
        rows.push(((mi, None), words.master.fill(&[("name", &master.name)])));
        rows.extend(master.layouts.iter().enumerate().map(|(li, layout)| ((mi, Some(li)), layout.name.clone())));
    }
    let current = match target {
        Target::Master { master } => Some((master, None)),
        Target::Layout { master, layout } => Some((master, Some(layout))),
        _ => None,
    };
    let mut selection = current.map(Selection::single).unwrap_or_default();
    let source = keyed(&rows, |row: &((usize, Option<usize>), String)| row.0);
    let (store, pictures) = (&store, &pictures);
    // PLAN: plan error: List::new takes its source through show_items, not a second argument.
    let out = List::new(words.masters.clone())
        .id_salt(("masters", uid))
        .tree(true)
        .select(SelectMode::Single)
        .selection(Bind::given(selection.clone()))
        .show_items(ui, &source, &mut |&(master, layout), _| {
            let name = if let Some(layout) = layout {
                doc.masters[master].layouts[layout].name.clone()
            } else {
                words.master.fill(&[("name", &doc.masters[master].name)])
            };
            ListRow::new(name.clone()).tooltip(name).depth(usize::from(layout.is_some())).thumb_aspect(ThumbSize::Large, aspect, move |cx, rect| {
                thumb_source::paint(cx, rect, ThumbKey::Layout { master, layout }, store, pictures)
            })
        });
    for event in out.events {
        let pick = match event {
            CollectionEvent::Selection { change, .. } => {
                selection.apply(change);
                selection.lead.filter(|key| selection.contains(key))
            }
            CollectionEvent::Picked { key, .. } => Some(key),
            _ => None,
        };
        if let Some((master, layout)) = pick {
            let params = layout.map_or_else(|| json!({"master": master}), |layout| json!({"master": master, "layout": layout}));
            let _ = app.run("view.slideMaster", params);
        }
    }
}

#[cfg(test)]
mod tests {
    use craft::ui::runtime::env::WordSet as _;
    use deckcraft_engine::{DocState, Session};
    use egui::accesskit::Role;
    use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, Pos2, Rect, vec2};
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};

    use super::*;
    use crate::Services;
    use crate::test_harness::Framed;

<<<<<<< HEAD
    fn slides(count: usize) -> Result<Session, String> {
        let mut session = Session::with_new();
        for _ in 1..count {
            session.execute("slide.new", &json!({})).map_err(|error| error.to_string())?;
        }
        session.execute("slide.go", &json!({"index": 0})).map_err(|error| error.to_string())?;
        Ok(session)
    }

    fn editor(session: Session, height: f32) -> Harness<'static, Framed> {
        let mut h = crate::test_harness::harness_framed(
            session,
            Services::default(),
            Harness::builder().with_size(vec2(1200.0, height)).with_step_dt(1.0 / 60.0),
            |app, ui| {
=======
    fn harness() -> Harness<'static, SlideApp> {
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
            |ui, app: &mut SlideApp| {
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
                app.logic(ui.ctx());
                app.ui(ui);
                if ui.ctx().current_pass_index() == 0 {
                    ui.ctx().request_discard("exercise the editor with two passes in a frame");
                }
            },
        );
        h.run_steps(3);
        h
    }

    fn deck<'a>(h: &'a Harness<'_, Framed>) -> Result<&'a DocState, String> {
        h.state().session.active().ok_or_else(|| "the editor has no presentation".into())
    }

    fn tile(h: &Harness<'_, Framed>, number: usize) -> Rect {
        h.get_by_role_and_label(Role::ListItem, &number.to_string()).rect()
    }

    fn view(h: &Harness<'_, Framed>) -> Rect {
        h.get_by_role_and_label(Role::ListBox, ThumbWords::english().slides.as_str()).rect()
    }

    /// A command jump reveals once; another pass or an unchanged current slide never fights a user's wheel.
    #[test]
    fn navigating_slides_keeps_the_current_thumbnail_visible() -> Result<(), String> {
        let mut h = editor(slides(30)?, 800.0);
        h.state_mut().run("slide.go", json!({"index": 29}))?;
        h.run_steps(12);
        let jumped = tile(&h, 30);
        assert!(view(&h).contains_rect(jumped), "the command reveals the last tile inside the grid");
        let visible = h
            .query_all_by_role(Role::ListItem)
            .find_map(|node| {
                let rect = node.rect();
                node.accesskit_node()
                    .label()
                    .and_then(|label| label.parse::<usize>().ok())
                    .filter(|number| *number < 30 && view(&h).contains_rect(rect))
            })
            .ok_or("a neighbour of the last tile is visible")?;
        let before = tile(&h, visible);
        h.state_mut().run("slide.go", json!({"index": visible - 1}))?;
        h.run_steps(12);
        assert_eq!(tile(&h, visible), before, "revealing an in-view slide leaves the view still");
        h.hover_at(view(&h).center());
        h.event(Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, 40_000.0),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: MouseWheelSource::Wheel,
        });
        h.run_steps(12);
        let first = tile(&h, 1);
        assert!(view(&h).contains_rect(first), "the user's scroll reaches the first slide");
        assert!(h.query_by_role_and_label(Role::ListItem, &visible.to_string()).is_none_or(|node| !view(&h).contains_rect(node.rect())));
        h.run_steps(12);
        assert_eq!(tile(&h, 1), first, "the unchanged current slide does not undo that scroll");
        assert_eq!(deck(&h)?.selection.slide, visible - 1);
        Ok(())
    }

    /// A section's disclosure folds its slides out of the pane and back, and the Slide Sorter keeps the same fold.
    #[test]
    fn a_section_folds_here_and_in_the_sorter() -> Result<(), String> {
        let mut session = slides(4)?;
        for (at, name) in [(0, "Opening"), (2, "Closing")] {
            session.execute("section.add", &json!({"at": at, "name": name})).map_err(|error| error.to_string())?;
        }
        let mut h = editor(session, 1600.0);
        let header = h
            .query_all_by_role(Role::Heading)
            .find(|node| node.accesskit_node().label().is_some_and(|label| label.starts_with("Closing")))
            .ok_or("the second section's header")?
            .rect();
        let toggle = |h: &mut Harness<'static, Framed>| {
            let at = Pos2::new(header.left() + header.height() / 2.0, header.center().y);
            h.hover_at(at);
            h.run_steps(1);
            for pressed in [true, false] {
                h.event(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
                h.run_steps(1);
            }
            h.run_steps(3);
        };
        let shown = |h: &Harness<'static, Framed>, number: usize| h.query_by_role_and_label(Role::ListItem, &number.to_string()).is_some();
        toggle(&mut h);
        assert!(shown(&h, 2) && !shown(&h, 3) && !shown(&h, 4), "folding hides only that section's slides");
        assert!(!h.state().sorter.collapsed.is_empty(), "the sorter keeps the fold");
        toggle(&mut h);
        assert!(shown(&h, 3) && shown(&h, 4), "unfolding shows them again");
        Ok(())
    }

    /// A slide menu the control protocol asks for hangs from that slide's tile, as the context-menu key's does, not
    /// from the whole pane.
    #[test]
    fn a_requested_slide_menu_hangs_from_its_tile() -> Result<(), String> {
        let mut h = editor(slides(4)?, 900.0);
        h.state_mut().pane_menu = Some(("thumbs".into(), 1));
        h.run_steps(4);
        let menu = h.get_by_role_and_label(Role::Menu, ThumbWords::english().slide_menu.as_str()).rect();
        let (row, next) = (tile(&h, 2), tile(&h, 3));
        assert!(menu.top() >= row.top() && menu.top() < next.top(), "the menu {menu:?} opens at the second tile {row:?}");
        Ok(())
    }

    /// A section menu the control protocol asks for hangs from that section's header, not from the whole pane.
    #[test]
    fn a_requested_section_menu_hangs_from_its_header() -> Result<(), String> {
        let mut session = slides(4)?;
        for (at, name) in [(0, "Opening"), (2, "Closing")] {
            session.execute("section.add", &json!({"at": at, "name": name})).map_err(|error| error.to_string())?;
        }
        let mut h = editor(session, 900.0);
        let at = deck(&h)?.doc.sections.iter().position(|section| section.name == "Closing").ok_or("the second section")?;
        h.state_mut().pane_menu = Some(("thumbs-section".into(), at as u64));
        h.run_steps(4);
        let menu = h.get_by_role_and_label(Role::Menu, ThumbWords::english().section_menu.as_str()).rect();
        let (above, below) = (tile(&h, 2), tile(&h, 3));
        assert!(menu.top() >= above.bottom() && menu.top() < below.bottom(), "the menu {menu:?} opens at the header between {above:?} and {below:?}");
        Ok(())
    }

    /// The slide menu names its rows for the slide, not by the ribbon labels of their commands, and a section menu row
    /// shows its ampersand instead of taking it as a mnemonic marker.
    #[test]
    fn the_pane_menus_name_their_rows_as_written() -> Result<(), String> {
        let words = ThumbWords::english();
        let item = |h: &Harness<'_, Framed>, wanted: &dyn Fn(&str) -> bool| {
            h.query_all_by_role(Role::MenuItem).any(|node| node.accesskit_node().label().is_some_and(|label| wanted(&label)))
        };
        let mut h = editor(slides(2)?, 900.0);
        h.state_mut().pane_menu = Some(("thumbs".into(), 0));
        h.run_steps(4);
        for row in [&words.reset_slide, &words.format_background] {
            assert!(item(&h, &|label| label == row.as_str()), "the slide menu has a row named {row:?}");
        }
        let mut session = slides(2)?;
        session.execute("section.add", &json!({"at": 0, "name": "Opening"})).map_err(|error| error.to_string())?;
        let mut h = editor(session, 900.0);
        h.state_mut().pane_menu = Some(("thumbs-section".into(), 0));
        h.run_steps(4);
        assert!(item(&h, &|label| label.contains(" & ")), "the section menu shows its ampersand");
        Ok(())
    }

    /// A header counts in the grid's destination, but never in the engine's slide order.
    #[test]
    fn slides_move_dest_counts_without_the_moved_slides() -> Result<(), String> {
        let mut session = slides(4)?;
        session.execute("section.add", &json!({"at": 0, "name": "Sequence"})).map_err(|error| error.to_string())?;
        let mut h = editor(session, 1600.0);
        let before: Vec<_> = deck(&h)?.doc.slides.iter().map(|slide| slide.id).collect();
        let undo = deck(&h)?.history.undo.len();
        let (first, second) = (tile(&h, 1), tile(&h, 2));
        h.hover_at(first.center());
        h.run_steps(1);
        h.drag_at(first.center());
        h.run_steps(1);
        let to = Pos2::new(second.right() - second.width() / 8.0, second.bottom() - second.height() / 8.0);
        for step in 1..=6 {
            h.hover_at(first.center() + (to - first.center()) * (step as f32 / 6.0));
            h.run_steps(1);
        }
        h.drop_at(to);
        h.run_steps(3);
<<<<<<< HEAD
        let after: Vec<_> = deck(&h)?.doc.slides.iter().map(|slide| slide.id).collect();
        // An interior destination prevents the engine's end clamp from hiding an extra header in the index.
        let expected = [before[1], before[0], before[2], before[3]];
        assert_eq!(after, expected, "moving A after B under the header keeps it before C");
        assert_eq!(deck(&h)?.history.undo.len(), undo + 1, "the second pass must not repeat the drop");
        h.state_mut().run("edit.undo", json!({}))?;
        assert_eq!(deck(&h)?.doc.slides.iter().map(|slide| slide.id).collect::<Vec<_>>(), before);
        Ok(())
=======
        let last = h.state().session.active().unwrap().doc.slides.len() - 1;
        assert_eq!(thumbs_scroll(&h), 0.0, "the pane starts at the top");

        // Jump to the last slide: the pane follows and reveals it.
        h.state_mut().session.execute("slide.go", &json!({"index": last})).unwrap();
        h.run_steps(120); // the scroll eases in over several frames
        let jumped = thumbs_scroll(&h);
        assert!(jumped > 100.0, "the pane scrolled to the last slide, offset {jumped}");

        // One slide up was already on screen after that scroll: the pane holds still.
        h.state_mut().session.execute("slide.go", &json!({"index": last - 1})).unwrap();
        h.run_steps(120);
        let held = thumbs_scroll(&h);
        assert!((held - jumped).abs() < 1.0, "no re-scroll for a visible slide: {jumped} -> {held}");
    }

    /// A tall window, so every thumbnail of a small deck is on screen.
    fn tall_harness(slides: usize) -> (Harness<'static, SlideApp>, Vec<u32>) {
        let mut s = Session::with_new();
        while s.doc().unwrap().doc.slides.len() < slides {
            s.execute("slide.new", &json!({})).unwrap();
        }
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1200.0, 1600.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(
                |ui, app: &mut SlideApp| {
                    app.logic(ui.ctx());
                    app.ui(ui);
                },
                SlideApp::new(s, Services::default()),
            );
        h.run_steps(3);
        let ids = order(&h);
        (h, ids)
    }

    fn order(h: &Harness<'_, SlideApp>) -> Vec<u32> {
        h.state().session.active().unwrap().doc.slides.iter().map(|s| s.id.0).collect()
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    }

    /// Equal slide ids in a new presentation cannot accept a drag from the old grid's document scope.
    #[test]
    fn a_slide_drag_does_not_follow_into_another_presentation() -> Result<(), String> {
        let mut h = editor(slides(3)?, 1600.0);
        let snapshot = |app: &SlideApp| {
            app.session
                .documents()
                .iter()
                .map(|state| (state.uid, state.doc.slides.iter().map(|slide| slide.id).collect::<Vec<_>>(), state.history.undo.len()))
                .collect::<Vec<_>>()
        };
        let original = snapshot(h.state());
        let first = tile(&h, 1);
        let last = tile(&h, 3);
        h.hover_at(first.center());
        h.run_steps(1);
        h.drag_at(first.center());
        h.run_steps(1);
        h.hover_at(last.center());
        h.run_steps(1);
        h.state_mut().run("file.new", json!({}))?;
        for _ in 1..3 {
            h.state_mut().run("slide.new", json!({}))?;
        }
        h.state_mut().run("slide.go", json!({"index": 0}))?;
        let mut before = snapshot(h.state());
        before[..original.len()].clone_from_slice(&original);
        h.run_steps(3);
        let last = tile(&h, 3);
        let to = Pos2::new(last.right() - last.width() / 8.0, last.bottom() - last.height() / 8.0);
        h.hover_at(to);
        h.run_steps(1);
        h.drop_at(to);
        h.run_steps(3);
        assert_eq!(snapshot(h.state()), before, "neither presentation changes order or gains an undo step");
        Ok(())
    }
}
