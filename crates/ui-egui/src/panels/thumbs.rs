//! Slide and master thumbnails, their selection, section actions and context menu.

use std::collections::{BTreeMap, HashMap};

use craft::behavior::{IconId, Selection, SelectionModel as _, keyed};
use craft::ui::contract::overlay::Anchor;
use craft::ui::contract::{
    Bind, BodyCx, CollectionEvent, Props as _, ReorderRule, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, WordSetCx as _,
};
use craft::ui::display::Divider;
use craft::ui::list::{List, ListRow, ThumbAspect, ThumbPoints, ThumbSize};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::commands::{CommandRef, CommandState, Commands as _, EditCommands};
use craft::ui::runtime::env::{Env, Label};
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
    // No selected slides (a new document) selects the current one.
    let selected = if state.selection.slides.is_empty() {
        current.into_iter().collect()
    } else {
        state.selection.slides.iter().map(|id| u64::from(id.0)).collect()
    };
    let mut selection = Selection::new(selected, current, current);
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
    let out = menu.show(ui, |ui, cx| {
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
        let _ = MenuItem::command(CommandRef::new("slide.reset")).label(tl!("Reset Slide")).show(ui);
        let pane = CommandRef::with_params("view.pane", json!({"pane": "background"}));
        let _ = MenuItem::command(pane).label(tl!("Format Background…")).show(ui);
        // The row toggles every selected slide, as the ribbon's toggle does, so it reads "Show Slide" only when every
        // slide it targets is already hidden; a mixed selection hides. The targets are the engine's `slide.hide` ones.
        // It stays a plain item: that command's checked state follows the current slide alone, so borrowing it would
        // stamp a selection-wide row with one slide's on/off mark, against the label here.
        let all_hidden = app.session.active().is_some_and(|state| {
            let sel = &state.selection;
            let mut targets: Vec<usize> = sel.slides.iter().filter_map(|id| state.doc.slide_index(*id)).collect();
            if targets.is_empty() {
                targets.push(sel.slide);
            }
            targets.iter().all(|at| state.doc.slides.get(*at).is_some_and(|slide| slide.hidden))
        });
        let label = if all_hidden { words.show_slide.clone() } else { words.hide_slide.clone() };
        if MenuItem::new(label).show(ui).ran {
            let _ = app.run("slide.hide", json!({}));
            cx.request_close();
        }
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
        if MenuItem::new(tl!("Rename Section…")).show(ui).ran {
            app.open_dialog("renameSection", json!({"index": at, "name": name}));
            cx.request_close();
        }
        for (label, id, params) in [
            (Label::from(tl!("Remove Section")), "section.remove", json!({"index": at})),
            (Label::from(tl!("Remove Section & Slides").replace('&', "&&")), "section.remove", json!({"index": at, "slides": true})),
            (Label::from(tl!("Move Section Up")), "section.move", json!({"index": at, "to": at.saturating_sub(1)})),
            (Label::from(tl!("Move Section Down")), "section.move", json!({"index": at, "to": at + 1})),
        ] {
            let _ = MenuItem::command(CommandRef::with_params(id, params)).label(label).show(ui);
        }
    });
    if out.closed.is_some() {
        app.pane_menu = None;
    }
}

fn master_thumb_size(points: f32) -> (ThumbPoints, f32) {
    let size = ThumbPoints::new(points as u16);
    let scale = if points.is_finite() && points > ThumbPoints::MAX as f32 { points / size.get() as f32 } else { 1.0 };
    (size, scale)
}

fn master_list(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>) {
    let Some(state) = app.session.active() else { return };
    let doc = state.doc.clone();
    let uid = state.uid;
    let target = state.selection.target;
    let words = cx.words::<ThumbWords>();
    let store = thumb_source::thumbnails(ui.ctx());
    let pictures = DeckThumbs::new(doc.clone(), app.ui.grayscale);
    let ratio = (doc.slide_size.width / doc.slide_size.height) as f32;
    let aspect = ThumbAspect::from_ratio(ratio);
    // Leave room for the tree disclosure, indentation and thumbnail frame at narrow pane widths.
    let ratio = if ratio.is_finite() && ratio > 0.0 { ratio } else { 1.0 };
    let points = (((ui.available_width() - 64.0).max(0.0) / ratio) + 8.0).floor();
    let (size, scale) = master_thumb_size(points);
    // ThumbPoints caps the base size at 100; scale by the requested width so wide panes keep growing.
    let size = ThumbSize::Custom(size);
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
            ListRow::new(name.clone()).tooltip(name).depth(usize::from(layout.is_some())).thumbnails_only().thumb_scale(scale).thumb_aspect(
                size,
                aspect,
                move |cx, rect| thumb_source::paint(cx, rect, ThumbKey::Layout { master, layout }, store, pictures),
            )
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
    use egui::{Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, Pos2, Rect, vec2};
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};

    use super::*;
    use crate::Services;
    use crate::test_harness::Framed;

    #[test]
    fn master_thumbnail_widths_grow_beyond_the_shared_cap() {
        assert_eq!(master_thumb_size(8.0), (ThumbPoints::new(12), 1.0));
        assert_eq!(master_thumb_size(12.0), (ThumbPoints::new(12), 1.0));
        assert_eq!(master_thumb_size(80.0), (ThumbPoints::new(80), 1.0));
        assert_eq!(master_thumb_size(240.0), (ThumbPoints::new(100), 2.4));
        assert_eq!(master_thumb_size(400.0), (ThumbPoints::new(100), 4.0));
        assert_eq!(master_thumb_size(f32::INFINITY), (ThumbPoints::new(u16::MAX), 1.0));
        assert_eq!(master_thumb_size(f32::NAN), (ThumbPoints::new(12), 1.0));
    }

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

    // The platform clips each item to its viewport, even reducing an offscreen tile to
    // an edge of the list. Check the whole laid-out tile against the visible list.
    fn fully_visible_tile(h: &Harness<'_, Framed>, number: usize) -> Option<Rect> {
        let label = number.to_string();
        let node = h.query_by_role_and_label(Role::ListItem, &label)?;
        let layout = crate::test_harness::layout_rect(&h.ctx, node);
        view(h).contains_rect(layout).then_some(layout)
    }

    /// Master thumbnails retain their accessible names and hierarchy while fitting the resized pane.
    #[test]
    fn master_pane_thumbnails_keep_names_and_select_layouts() -> Result<(), String> {
        let mut session = slides(2)?;
        session.execute("view.slideMaster", &json!({"master": 0})).map_err(|error| error.to_string())?;
        let mut h = editor(session, 900.0);
        let master = &deck(&h)?.doc.masters[0];
        let master_name = ThumbWords::english().master.fill(&[("name", &master.name)]).to_string();
        let layout_name = master.layouts.first().ok_or("the master has a layout")?.name.clone();
        let master_rect = h.get_by_role_and_label(Role::TreeItem, &master_name).rect();
        let layout_rect = h.get_by_role_and_label(Role::TreeItem, &layout_name).rect();
        fn paints_name(shape: &egui::Shape, name: &str, row: Rect) -> bool {
            match shape {
                egui::Shape::Text(text) => text.galley.job.text == name && row.contains(text.pos),
                egui::Shape::Vec(shapes) => shapes.iter().any(|shape| paints_name(shape, name, row)),
                _ => false,
            }
        }
        for (name, row) in [(&master_name, master_rect), (&layout_name, layout_rect)] {
            assert!(!h.output().shapes.iter().any(|shape| paints_name(&shape.shape, name, row)), "the row does not paint its name");
        }
        assert!(master_rect.height() > 60.0 && layout_rect.height() > 60.0, "both rows show large thumbnails");
        assert!(layout_rect.top() > master_rect.top(), "the layout remains under its master");
        h.get_by_role_and_label(Role::TreeItem, &layout_name).click();
        h.run_steps(3);
        assert_eq!(deck(&h)?.selection.target, Target::Layout { master: 0, layout: 0 });
        h.state_mut().ui.thumbs_width = 320.0;
        h.run_steps(5);
        let wide = h.get_by_role_and_label(Role::TreeItem, &layout_name).rect();
        h.state_mut().ui.thumbs_width = 410.0;
        h.run_steps(5);
        let wider = h.get_by_role_and_label(Role::TreeItem, &layout_name).rect();
        assert!(wider.height() > wide.height(), "the preview grows when pane width exceeds the 100-point base cap");
        assert_eq!(deck(&h)?.selection.target, Target::Layout { master: 0, layout: 0 });

        h.key_press(Key::ArrowUp);
        h.run_steps(3);
        assert_eq!(deck(&h)?.selection.target, Target::Master { master: 0 });
        let resized_layout = h.get_by_role_and_label(Role::TreeItem, &layout_name).rect();
        let old_bottom = resized_layout.top() + wide.height();
        assert!(resized_layout.bottom() > old_bottom, "the newly exposed part of the layout row remains after selecting the master");
        let at = Pos2::new(resized_layout.center().x, (old_bottom + resized_layout.bottom()) / 2.0);
        assert!(resized_layout.contains(at) && h.ctx.content_rect().contains(at), "the click is inside the newly exposed visible row");
        h.hover_at(at);
        h.run_steps(1);
        for pressed in [true, false] {
            h.event(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            h.run_steps(1);
        }
        h.run_steps(3);
        assert_eq!(deck(&h)?.selection.target, Target::Layout { master: 0, layout: 0 });

        h.state_mut().ui.thumbs_width = 120.0;
        h.run_steps(5);
        let narrow = h.get_by_role_and_label(Role::TreeItem, &layout_name).rect();
        assert!(narrow.height() < layout_rect.height(), "the thumbnail shrinks with the pane");
        assert_eq!(deck(&h)?.selection.target, Target::Layout { master: 0, layout: 0 });
        h.key_press(Key::ArrowUp);
        h.run_steps(3);
        assert_eq!(deck(&h)?.selection.target, Target::Master { master: 0 });
        h.key_press(Key::ArrowDown);
        h.run_steps(3);
        assert_eq!(deck(&h)?.selection.target, Target::Layout { master: 0, layout: 0 });
        Ok(())
    }

    fn scroll_to_first_thumbnail(h: &mut Harness<'_, Framed>) -> Result<Rect, String> {
        h.hover_at(view(h).center());
        h.event(Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, 40_000.0),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: MouseWheelSource::Wheel,
        });
        h.run_steps(12);
        fully_visible_tile(h, 1).ok_or_else(|| "the user's scroll did not reveal the first slide".into())
    }

    /// A command jump reveals once; another pass or an unchanged current slide never fights a user's wheel.
    #[test]
    fn navigating_slides_keeps_the_current_thumbnail_visible() -> Result<(), String> {
        let mut h = editor(slides(30)?, 800.0);
        h.state_mut().run("slide.go", json!({"index": 29}))?;
        h.run_steps(12);
        assert!(fully_visible_tile(&h, 30).is_some(), "the command reveals the last tile inside the grid");
        let (visible, before) = h
            .query_all_by_role(Role::ListItem)
            .filter_map(|node| node.accesskit_node().label()?.parse::<usize>().ok())
            .filter(|number| *number < 30)
            .find_map(|number| fully_visible_tile(&h, number).map(|rect| (number, rect)))
            .ok_or("a neighbour of the last tile is visible")?;
        h.state_mut().run("slide.go", json!({"index": visible - 1}))?;
        h.run_steps(12);
        assert_eq!(fully_visible_tile(&h, visible), Some(before), "revealing an in-view slide leaves the view still");
        let first = scroll_to_first_thumbnail(&mut h)?;
        assert!(fully_visible_tile(&h, visible).is_none(), "the user's scroll moves slide {visible} out of view");
        h.run_steps(12);
        assert_eq!(fully_visible_tile(&h, 1), Some(first), "the unchanged current slide does not undo that scroll");
        assert_eq!(deck(&h)?.selection.slide, visible - 1);
        Ok(())
    }

    #[test]
    fn find_reveals_the_active_thumbnail_and_wraps_without_moving_field_focus() -> Result<(), String> {
        let mut session = slides(36)?;
        let first = 17;
        let last = 35;
        for index in [first, last] {
            session.execute("slide.go", &json!({"index": index})).map_err(|error| error.to_string())?;
            session.execute("insert.textBox", &json!({"rect": [90, 90, 480, 95], "text": "Marigold"})).map_err(|error| error.to_string())?;
        }
        session.execute("slide.go", &json!({"index": first})).map_err(|error| error.to_string())?;
        let mut h = editor(session, 800.0);
        scroll_to_first_thumbnail(&mut h)?;
        assert_eq!(deck(&h)?.selection.slide, first);
        assert!(fully_visible_tile(&h, first + 1).is_none(), "the active slide's thumbnail is offscreen");

        h.key_press_modifiers(Modifiers::COMMAND, Key::F);
        h.run_steps(4);
        assert!(h.get_by_role_and_label(Role::TextInput, "Find what:").is_focused(), "the keyboard shortcut focuses Find");
        h.event(Event::Text("Marigold".into()));
        h.run_steps(2);

        for index in [first, last, first] {
            h.key_press(Key::Enter);
            h.run_steps(12);
            assert_eq!(deck(&h)?.selection.slide, index);
            assert!(fully_visible_tile(&h, index + 1).is_some(), "Find reveals slide {}", index + 1);
            assert!(h.get_by_role_and_label(Role::TextInput, "Find what:").is_focused(), "the thumbnail reveal leaves focus in Find");
        }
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

    /// The slide menu's Hide/Show row acts on every selected slide, as the ribbon's toggle does: a mixed selection
    /// hides, and one click covers the whole selection in a single undo step (deckcraft#2553).
    #[test]
    fn the_slide_menu_hides_and_shows_every_selected_slide() -> Result<(), String> {
        let words = ThumbWords::english();
        let mut h = editor(slides(4)?, 900.0);
        h.state_mut().run("slide.hide", json!({"index": 0, "hidden": true}))?;
        h.state_mut().run("slide.selectRange", json!({"from": 0, "to": 2}))?;
        h.run_steps(3);
        // A half-hidden selection offers to hide, as the engine's all-hidden toggle does.
        h.state_mut().pane_menu = Some(("thumbs".into(), 0));
        h.run_steps(4);
        assert!(h.query_by_label(words.show_slide.as_str()).is_none(), "a mixed selection reads Hide Slide");
        let undo = deck(&h)?.history.undo.len();
        h.get_by_label(words.hide_slide.as_str()).click();
        h.run_steps(3);
        let flags: Vec<bool> = deck(&h)?.doc.slides.iter().map(|slide| slide.hidden).collect();
        assert_eq!(flags, [true, true, true, false], "the click hides every selected slide, not only the one it opened on");
        assert_eq!(deck(&h)?.history.undo.len(), undo + 1, "hiding a whole selection is one undo step");
        h.state_mut().pane_menu = Some(("thumbs".into(), 0));
        h.run_steps(4);
        h.get_by_label(words.show_slide.as_str()).click();
        h.run_steps(3);
        let flags: Vec<bool> = deck(&h)?.doc.slides.iter().map(|slide| slide.hidden).collect();
        assert_eq!(flags, [false, false, false, false], "a second click shows the whole selection again");
        Ok(())
    }

    /// The slide menu's Hide/Show row names a selection-wide action, so it carries no on/off mark: the bare command's
    /// checked state follows only the current slide, and that would contradict the row whenever a mixed selection is
    /// led by a hidden slide.
    #[test]
    fn the_slide_menu_hide_row_carries_no_single_slide_toggle() -> Result<(), String> {
        let words = ThumbWords::english();
        let mut h = editor(slides(4)?, 900.0);
        h.state_mut().run("slide.hide", json!({"index": 0, "hidden": true}))?;
        // A backward range makes the hidden slide 0 the current one, leading a selection that is only half hidden.
        h.state_mut().run("slide.selectRange", json!({"from": 2, "to": 0}))?;
        assert_eq!(deck(&h)?.selection.slide, 0, "the range's end is the current slide");
        h.run_steps(3);
        h.state_mut().pane_menu = Some(("thumbs".into(), 0));
        h.run_steps(4);
        let row = h.get_by_label(words.hide_slide.as_str());
        assert_eq!(row.accesskit_node().toggled(), None, "a selection-wide row shows no current slide's mark");
        let undo = deck(&h)?.history.undo.len();
        row.click();
        h.run_steps(3);
        let flags: Vec<bool> = deck(&h)?.doc.slides.iter().map(|slide| slide.hidden).collect();
        assert_eq!(flags, [true, true, true, false], "the label it showed is what the click did");
        assert_eq!(deck(&h)?.history.undo.len(), undo + 1, "the whole selection flips in one undo step");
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
        let after: Vec<_> = deck(&h)?.doc.slides.iter().map(|slide| slide.id).collect();
        // An interior destination prevents the engine's end clamp from hiding an extra header in the index.
        let expected = [before[1], before[0], before[2], before[3]];
        assert_eq!(after, expected, "moving A after B under the header keeps it before C");
        assert_eq!(deck(&h)?.history.undo.len(), undo + 1, "the second pass must not repeat the drop");
        h.state_mut().run("edit.undo", json!({}))?;
        assert_eq!(deck(&h)?.doc.slides.iter().map(|slide| slide.id).collect::<Vec<_>>(), before);
        Ok(())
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

    #[test]
    fn find_opens_only_the_folded_section_containing_the_match() -> Result<(), String> {
        let mut session = slides(24)?;
        let section_start = 10;
        let matched = 12;
        let other = 18;
        for (at, name) in [(0, "Opening"), (section_start, "Matches"), (other, "Other slides")] {
            session.execute("section.add", &json!({"at": at, "name": name})).map_err(|error| error.to_string())?;
        }
        session.execute("slide.go", &json!({"index": matched})).map_err(|error| error.to_string())?;
        session.execute("insert.textBox", &json!({"rect": [90, 90, 480, 95], "text": "Marigold"})).map_err(|error| error.to_string())?;
        session.execute("slide.go", &json!({"index": matched - 1})).map_err(|error| error.to_string())?;
        // An imported file's section lists can omit a slide; the pane still folds it with the section above.
        let presentation = std::sync::Arc::make_mut(&mut session.doc_mut().map_err(|error| error.to_string())?.doc);
        let unlisted = presentation.slides[matched].id;
        for section in &mut presentation.sections {
            section.slides.retain(|id| *id != unlisted);
        }

        let mut h = editor(session, 800.0);
        let doc = deck(&h)?;
        let matched_fold = (doc.uid, doc.doc.slides[section_start].id.0);
        let other_fold = (doc.uid, doc.doc.slides[other].id.0);
        h.state_mut().sorter.collapsed.extend([matched_fold, other_fold]);
        h.state_mut().run("slide.next", json!({}))?;
        h.run_steps(12);
        assert_eq!(deck(&h)?.selection.slide, matched);
        assert!(h.state().sorter.collapsed.contains(&matched_fold), "ordinary slide navigation leaves the section folded");
        assert!(h.query_by_role_and_label(Role::ListItem, &(matched + 1).to_string()).is_none());

        h.key_press_modifiers(Modifiers::COMMAND, Key::F);
        h.run_steps(4);
        assert!(h.get_by_role_and_label(Role::TextInput, "Find what:").is_focused());
        h.event(Event::Text("Marigold".into()));
        h.run_steps(2);
        h.key_press(Key::Enter);
        h.run_steps(12);

        assert_eq!(deck(&h)?.selection.slide, matched);
        assert!(fully_visible_tile(&h, matched + 1).is_some(), "Find reveals the matched slide's thumbnail");
        assert!(!h.state().sorter.collapsed.contains(&matched_fold));
        assert!(h.state().sorter.collapsed.contains(&other_fold), "the unrelated section remains folded");
        assert!(h.get_by_role_and_label(Role::TextInput, "Find what:").is_focused());
        Ok(())
    }
}
