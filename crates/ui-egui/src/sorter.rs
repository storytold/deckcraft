//! Slide Sorter, Notes Page and the Outline pane.

use std::collections::HashSet;

use craft::behavior::{Selection, SelectionModel as _, keyed};
use craft::text::ui::notes::NotesEditor;
use craft::ui::buttons::Button;
use craft::ui::contract::{
    Bind, BodyCx, CollectionEvent, Lazy, Pad, Props as _, ReorderRule, Scroll, Show as _, ShowCollection as _, ShowContainer as _, Sizing,
    WordSetCx as _,
};
use craft::ui::display::{Picture, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::ThumbAspect;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::primitives::{ContentPainterCx, DocRun, DocText, PaintShape, StrokeWidth};
use craft::ui::runtime::commands::{CommandRef, CommandScope, CommandState, Commands as _, EditCommands};
use craft::ui::runtime::env::{Env, Label};
use craft::ui::style::{DataColor, Ink, SurfaceKind};
use craft::ui::text::TextField;
use craft::ui::tile_grid::{CaptionPlace, GridEvent, GridZoom, GroupHeads, Tile, TileGrid, TileGroup, TileZoom};
use deckcraft_model::{Presentation, SlideId};
use egui::{Color32, CornerRadius, Rect, Ui, vec2};
use serde_json::json;

use crate::SlideApp;
use crate::thumb_source::{self, DeckThumbs, ThumbKey};

craft::ui::words! {
    /// Words shared by the Sorter, Outline and Notes Page.
    struct SorterWords {
        sorter: plain = "Slide Sorter";
        add_section: plain = "Add Section";
        section_menu: plain = "Section";
        rename_section: plain = "Rename Section…";
        remove_section: plain = "Remove Section";
        // A menu label's `&` marks its mnemonic letter; `&&` is a literal ampersand.
        remove_slides: plain = "Remove Section && Slides";
        move_up: plain = "Move Section Up";
        move_down: plain = "Move Section Down";
        slide: template "deckcraft.sorterSlide" = "Slide {number}";
        transition: template "deckcraft.sorterTransition" = "★ {kind}";
        slide_title: plain = "Slide title";
        slide_text: plain = "Slide text";
        notes: plain = "Notes";
    }
}

/// Sorter-only state, independent of the document.
#[derive(Debug, Default)]
pub struct State {
    /// Fold keys follow a section's first slide across section moves; empty sections stay open.
    pub collapsed: HashSet<(u64, u32)>,
    /// A section whose title the next pass opens for editing, set by the automation interface.
    pub renaming: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Slide(SlideId),
    Section(usize),
}

/// One section's slides, in the section's order, then any slide that belongs to none.
fn groups(doc: &Presentation) -> Vec<(Option<usize>, Vec<usize>)> {
    if doc.sections.is_empty() {
        return vec![(None, (0..doc.slides.len()).collect())];
    }
    let mut seen = vec![false; doc.slides.len()];
    let mut out = Vec::with_capacity(doc.sections.len() + 1);
    for (si, sec) in doc.sections.iter().enumerate() {
        let mut slides = Vec::with_capacity(sec.slides.len());
        for id in &sec.slides {
            if let Some(i) = doc.slide_index(*id)
                && let Some(flag) = seen.get_mut(i)
                && !*flag
            {
                *flag = true;
                slides.push(i);
            }
        }
        out.push((Some(si), slides));
    }
    let rest: Vec<usize> = seen.iter().enumerate().filter(|(_, on)| !**on).map(|(i, _)| i).collect();
    if !rest.is_empty() {
        out.push((None, rest));
    }
    out
}

<<<<<<< HEAD
/// Grid of slides with collapsible, editable and movable sections.
=======
struct Header<'a> {
    uid: u64,
    index: usize,
    name: &'a str,
    count: usize,
    first: Option<u32>,
}

/// Render one slide-sorter section header, handle its collapse/drag interactions, and return the
/// occupied rectangle.
fn section_header(app: &mut SlideApp, ui: &mut Ui, h: &Header<'_>) -> Rect {
    let t = Tokens::get(ui.ctx());
    let width = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
    let resp = ui.interact(r, ui.scope_id().with(("sorter-section", h.uid, h.index)), Sense::click_and_drag());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, h.name));
    let open = h.first.is_none_or(|id| !app.sorter.collapsed.contains(&(h.uid, id)));
    let dragging = app.sorter.drag.is_some_and(|(from, _)| from == h.index);
    let bg = if dragging {
        t.selected
    } else if resp.hovered() {
        t.hover
    } else {
        t.card
    };
    let painter = ui.painter_at(r);
    painter.rect_filled(r, CornerRadius::same(4), bg);
    let chev = Rect::from_center_size(pos2(r.min.x + 20.0, r.center().y), vec2(24.0, 24.0));
    let cresp = ui.interact(chev, ui.scope_id().with(("sorter-fold", h.uid, h.index)), Sense::click());
    let fold = format!("{} {}", if open { "Collapse" } else { "Expand" }, h.name);
    cresp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &fold));
    icons::paint(&painter, chev.shrink(4.0), if open { Icon::ChevronDown } else { Icon::ChevronRight }, t.text_dim, h.first.is_none());
    let renaming = app.sorter.renaming.clone().filter(|(uid, index, _)| *uid == h.uid && *index == h.index).map(|(_, _, text)| text);
    let name_rect = Rect::from_min_max(pos2(r.min.x + 40.0, r.min.y + 4.0), pos2(r.max.x - 56.0, r.max.y - 4.0));
    if let Some(mut buf) = renaming {
        let edit_id = ui.scope_id().with(("sorter-rename", h.uid, h.index));
        let out =
            ui.put(name_rect, egui::TextEdit::singleline(&mut buf).id(edit_id).hint_text("Name").font(theme::bold(13.0)).margin(vec2(4.0, 2.0)));
        let already = app.sorter.rename_started;
        if !already {
            out.request_focus();
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit_id) {
                let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(buf.chars().count()));
                state.cursor.set_char_range(Some(all));
                state.store(ui.ctx(), edit_id);
            }
            app.sorter.rename_started = true;
        }
        let (enter, esc) = (ui.input(|i| i.key_pressed(egui::Key::Enter)), crate::framework::escape_pressed(ui.ctx()));
        // The frame that asks for focus has not had it yet; committing then would cancel the rename.
        if already && (out.lost_focus() || enter || esc) {
            app.sorter.renaming = None;
            app.sorter.rename_started = false;
            let trimmed = buf.trim();
            if !esc && !trimmed.is_empty() && trimmed != h.name {
                let _ = app.run("section.rename", json!({"index": h.index, "name": trimmed}));
            }
        } else if let Some((_, _, text)) = app.sorter.renaming.as_mut() {
            *text = buf;
        }
    } else {
        painter.text(pos2(name_rect.min.x, r.center().y), Align2::LEFT_CENTER, h.name, theme::bold(13.0), t.text);
    }
    painter.text(pos2(r.max.x - 16.0, r.center().y), Align2::RIGHT_CENTER, format!("({})", h.count), theme::font(12.0), t.text_dim);
    if cresp.clicked()
        && let Some(id) = h.first
    {
        let key = (h.uid, id);
        if open {
            app.sorter.collapsed.insert(key);
        } else {
            app.sorter.collapsed.remove(&key);
        }
    } else if resp.double_clicked() && app.sorter.renaming.is_none() {
        app.sorter.renaming = Some((h.uid, h.index, h.name.to_string()));
        app.sorter.rename_started = false;
    }
    let on_chevron = resp.interact_pointer_pos().is_some_and(|p| chev.contains(p));
    if resp.drag_started() && !on_chevron && app.sorter.renaming.is_none() {
        app.sorter.drag = Some((h.index, h.index));
        app.thumb_drag = None;
    }
    let index = h.index;
    let name = h.name.to_string();
    resp.context_menu(|ui| {
        if ui.button("Rename Section…").clicked() {
            let mut d = crate::dialogs::Dialog::new("renameSection");
            d.params = json!({"index": index, "name": name});
            app.dialog = Some(d);
            ui.close();
        }
        if ui.button("Add Section").clicked() {
            if let Some(at) = app.session.active().map(|st| st.selection.slide) {
                let _ = app.run("section.add", json!({"at": at}));
            }
            ui.close();
        }
        if ui.button("Remove Section").clicked() {
            let _ = app.run("section.remove", json!({"index": index}));
            ui.close();
        }
        if ui.button("Remove Section & Slides").clicked() {
            let _ = app.run("section.remove", json!({"index": index, "slides": true}));
            ui.close();
        }
        if ui.button("Move Section Up").clicked() {
            let _ = app.run("section.move", json!({"index": index, "to": index.saturating_sub(1)}));
            ui.close();
        }
        if ui.button("Move Section Down").clicked() {
            let _ = app.run("section.move", json!({"index": index, "to": index + 1}));
            ui.close();
        }
    });
    r
}

struct Grid<'a> {
    doc: &'a Presentation,
    indices: &'a [usize],
    cur: usize,
    multi: &'a [SlideId],
    tw: f32,
    th: f32,
}

/// One section's thumbnails. Returns whether a thumbnail is still being drawn.
fn place_slides(app: &mut SlideApp, ui: &mut Ui, g: &Grid<'_>, budget: &mut u32, rects: &mut Vec<(usize, Rect)>) -> bool {
    let t = Tokens::get(ui.ctx());
    let ppp = ui.ctx().pixels_per_point();
    let cols = ((ui.available_width() - 32.0) / (g.tw + 36.0)).floor().max(1.0) as usize;
    let mut need_more = false;
    let rows = g.indices.len().div_ceil(cols);
    for row in 0..rows {
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            for c in 0..cols {
                let Some(&i) = g.indices.get(row * cols + c) else { break };
                let (cell, resp) = ui.allocate_exact_size(vec2(g.tw + 36.0, g.th + 36.0), Sense::click_and_drag());
                let label = format!("Slide {}", i + 1);
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
                let img = crate::textures::device_pixel_rect(Rect::from_min_size(cell.min + vec2(18.0, 8.0), vec2(g.tw, g.th)), ppp);
                rects.push((i, cell));
                let p = ui.painter();
                // Only cells in view (plus a little margin) ask for a thumbnail, so a deck bigger
                // than the thumbnail cache does not evict its own thumbnails forever (#969).
                let near = ui.clip_rect().expand2(vec2(0.0, 2.0 * cell.height())).intersects(cell);
                let tex =
                    if near { app.textures.thumb(ui.ctx(), g.doc, i, (img.width() * ppp).round() as u32, app.ui.grayscale, budget) } else { None };
                match tex {
                    Some(tex) => {
                        p.image(tex.id(), img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    None => {
                        p.rect_filled(img, CornerRadius::ZERO, Color32::WHITE);
                        need_more |= near;
                    }
                }
                let id = g.doc.slides.get(i).map(|s| s.id);
                let selected = i == g.cur || id.is_some_and(|id| g.multi.contains(&id));
                p.rect_stroke(
                    img.expand(if selected { 2.0 } else { 0.0 }),
                    CornerRadius::same(3),
                    Stroke::new(if selected { 3.0 } else { 1.0 }, if selected { t.accent } else { t.border }),
                    egui::StrokeKind::Outside,
                );
                p.text(pos2(img.min.x, img.max.y + 12.0), Align2::LEFT_CENTER, format!("{}", i + 1), theme::font(12.0), t.text_dim);
                if let Some(tr) = g.doc.slides.get(i).and_then(|s| s.transition.as_ref()).filter(|tr| tr.kind != "none") {
                    p.text(pos2(img.max.x, img.max.y + 12.0), Align2::RIGHT_CENTER, format!("★ {}", tr.kind), theme::font(10.5), t.text_faint);
                }
                if resp.clicked() {
                    let (shift, add) = ui.input(|inp| (inp.modifiers.shift, inp.modifiers.command));
                    if shift {
                        let _ = app.run("slide.selectRange", json!({"to": i, "add": add}));
                    } else if add {
                        if let Some(id) = id {
                            let _ = app.run("slide.selectSlides", json!({"ids": [id.0], "add": true}));
                        }
                    } else {
                        let _ = app.run("slide.go", json!({"index": i}));
                    }
                }
                if resp.double_clicked() {
                    let _ = app.run("slide.go", json!({"index": i}));
                    app.ui.view = crate::ViewMode::Normal;
                }
                if resp.drag_started() && app.sorter.drag.is_none() {
                    crate::thumbs::start_slide_drag(app, i);
                }
                resp.context_menu(|ui| crate::thumbs::slide_menu(app, ui, i));
            }
        });
    }
    need_more
}

/// Grid of slides; click selects, double-click opens in Normal view, drag reorders.
/// With sections, each one is a bar: add, rename, collapse, and drag the whole section.
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
pub fn show(app: &mut SlideApp, ui: &mut Ui) {
    let Some(st) = app.session.active() else { return };
    let (uid, doc, cur) = (st.uid, st.doc.clone(), st.selection.slide);
    let lead = doc.slides.get(cur).map(|slide| Key::Slide(slide.id));
    let anchor = st.selection.range_anchor.map(|(first, _)| Key::Slide(first)).or(lead);
    let mut selection = Selection::new(st.selection.slides.iter().copied().map(Key::Slide).collect(), lead, anchor);
    let mut keys = Vec::with_capacity(doc.slides.len());
    let mut heads = Vec::with_capacity(doc.sections.len());
    for (section, slides) in groups(&doc) {
        if let Some(index) = section {
            let section = &doc.sections[index];
            let open = section.slides.first().is_none_or(|id| !app.sorter.collapsed.contains(&(uid, id.0)));
            heads.push(
                TileGroup::new(Key::Section(index), keys.len(), slides.len(), section.name.clone()).detail(slides.len().to_string()).open(open),
            );
        }
        keys.extend(slides.iter().map(|&index| Key::Slide(doc.slides[index].id)));
    }
<<<<<<< HEAD
    let source = keyed(&keys, |key: &Key| *key);
    let thumbs = thumb_source::thumbnails(ui.ctx());
    let pictures = DeckThumbs::new(doc.clone(), app.ui.grayscale);
    let mut zoom = f64::from(app.ui.sorter_zoom);
    let aspect = (doc.slide_size.width / doc.slide_size.height.max(1.0)) as f32;
    // PLAN: assumed SlideApp::slide_reveal: Option<SlideId> (shell-w11).
    let reveal = app.slide_reveal.take().map(Key::Slide);
    Stack::new().id_salt(("sorter-scope", uid)).command_scope(CommandScope::new("sorter")).fill().show(ui, |ui, cx| {
        let words = cx.words::<SorterWords>();
        cx.publish(EditCommands::SelectAll, CommandState::new().enabled(!keys.is_empty()));
        while let Some((command, fired)) = cx.take_command::<EditCommands>() {
            if command == EditCommands::SelectAll {
                let _ = app.run("edit.selectAll", json!({"scope": "slides"}));
            } else {
                let _ = app.run(&fired.command.id, fired.command.params);
=======
    let doc = st.doc.clone();
    let cur = st.selection.slide;
    let multi = st.selection.slides.clone();
    let zoom = app.ui.sorter_zoom.clamp(0.5, 3.0);
    let grouped = groups(&doc);
    // Behind the thumbnails, which take the presses: the document's Tab stop and key target.
    app.document_behind(ui, ui.available_rect_before_wrap());
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            if ui.add(egui::Button::new("Add Section").stroke(Stroke::new(1.0, t.border))).clicked() {
                let _ = app.run("section.add", json!({"at": cur}));
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
            }
        }
        if Button::new(words.add_section.clone()).show(ui).clicked() {
            let _ = app.run("section.add", json!({"at": cur}));
        }
        let make_grid = || {
            TileGrid::new(words.sorter.clone())
                .id_salt(("sorter", uid))
                .caption(CaptionPlace::Below)
                .detail_line()
                .groups(&heads)
                .group_heads(GroupHeads::Titled)
                .collapsible()
                .can_rename_groups()
                .can_move_groups()
                .reorder(ReorderRule::new())
                .aspect(aspect)
        };
        let mut grid = make_grid()
            .zoom(GridZoom::Bound(Bind::bound(&mut zoom), TileZoom::bounded(0.5, 3.0, 0.1, 1.0)))
            .selection(Bind::given(selection.clone()));
        if let Some(key) = reveal {
            grid = grid.reveal(key);
        }
        let out = grid.show_items(ui, &source, &mut |key, _| {
            let label = match *key {
                Key::Slide(id) => doc.slide_index(id).map(|index| (index + 1).to_string()).unwrap_or_else(|| id.0.to_string()),
                Key::Section(index) => doc.sections.get(index).map(|section| section.name.clone()).unwrap_or_default(),
            };
            let mut tile = Tile::new(label);
            if let Key::Slide(id) = *key
                && let Some(index) = doc.slide_index(id)
            {
                let slide = &doc.slides[index];
                tile = tile.picture(
                    ThumbAspect::from_ratio(aspect),
                    thumb_source::picture(words.slide.fill(&[("number", &(index + 1).to_string())]), ThumbKey::Slide(id), &thumbs, &pictures),
                );
                if let Some(transition) = slide.transition.as_ref().filter(|transition| transition.kind != "none") {
                    tile = tile.detail(words.transition.fill(&[("kind", &transition.kind)]));
                }
                if slide.hidden {
                    tile = tile.hidden();
                }
            }
            tile
        });
        app.ui.sorter_zoom = zoom as f32;
        let opener = &out.response.response;
        if let Some(index) = app.sorter.renaming.take() {
            craft::ui::contract::request_rename(ui.ctx(), opener.id, &Key::Section(index));
        }
        // PLAN: plan error: panels-w2 must retain pointer GroupMenu requests in CollectionResponse::menu; grid.rs emits them outside the collection menu lifecycle.
        if let Some(request) = &out.response.menu {
            match request.key {
                Key::Slide(id) => crate::thumbs::slide_menu(ui, app, u64::from(id.0), opener, None),
                Key::Section(index) => section_menu(app, ui, index, opener, &words),
            }
        }
        for event in out.response.events {
            match event {
                CollectionEvent::Selection { change, .. } => {
                    selection.apply(change);
                    select_slides(app, &doc, &selection);
                }
                CollectionEvent::Picked { key: Key::Slide(id), .. } => {
                    let _ = app.run("slide.go", json!({"id": id.0}));
                }
                CollectionEvent::Activate(Key::Slide(id)) => {
                    let _ = app.run("slide.go", json!({"id": id.0}));
                    let _ = app.run("view.normal", json!({}));
                }
                CollectionEvent::Reorder(edit) => {
                    if let Some(movement) = edit.value()
                        && let Some(movement) = make_grid().tile_reorder(&source, movement)
                    {
                        // In [hA,A,hB,B,C], A after C has outline to=4 and tile to=2.
                        let ids: Vec<_> = movement
                            .keys
                            .iter()
                            .filter_map(|key| match key {
                                Key::Slide(id) => Some(id.0),
                                Key::Section(_) => None,
                            })
                            .collect();
                        let _ = app.run("slide.move", json!({"ids": ids, "to": movement.to}));
                    }
                }
                _ => {}
            }
        }
        for event in out.events {
            match event {
                GridEvent::GroupOpen { group, open } => {
                    if let Some(Key::Section(index)) = heads.get(group).map(|head| head.key)
                        && let Some(first) = doc.sections[index].slides.first()
                    {
                        if open {
                            app.sorter.collapsed.remove(&(uid, first.0));
                        } else {
                            app.sorter.collapsed.insert((uid, first.0));
                        }
                    }
                }
                GridEvent::GroupRenamed { group, title, .. } => {
                    if let Some(Key::Section(index)) = heads.get(group).map(|head| head.key) {
                        let _ = app.run("section.rename", json!({"index": index, "name": title}));
                    }
                }
                GridEvent::GroupMoved { group, to, .. } => {
                    if let Some(Key::Section(index)) = heads.get(group).map(|head| head.key) {
                        let _ = app.run("section.move", json!({"index": index, "to": to}));
                    }
                }
                _ => {}
            }
        }
    });
}

<<<<<<< HEAD
fn select_slides(app: &mut SlideApp, doc: &Presentation, selection: &Selection<Key>) {
    let selected: HashSet<_> = selection.items.iter().copied().collect();
    let mut ids: Vec<_> = doc.slides.iter().filter(|slide| selected.contains(&Key::Slide(slide.id))).map(|slide| slide.id.0).collect();
    if let Some(Key::Slide(lead)) = selection.lead
        && let Some(at) = ids.iter().position(|id| *id == lead.0)
    {
        ids.remove(at);
        ids.push(lead.0);
    }
    let anchor = match selection.anchor {
        Some(Key::Slide(anchor)) => Some(anchor.0),
        _ => None,
    };
    let _ = app.run("slide.selectSlides", json!({"ids": ids, "add": false, "anchor": anchor}));
}

fn section_menu(app: &mut SlideApp, ui: &mut Ui, index: usize, opener: &egui::Response, words: &SorterWords) {
=======
/// Notes Page: the slide on top and its notes underneath, on a page.
pub fn notes_page(app: &mut SlideApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let avail = ui.available_rect_before_wrap();
    ui.painter().rect_filled(avail, CornerRadius::ZERO, t.canvas);
    if app.session.active().is_some() {
        app.document_widget(ui, avail, Sense::click());
    }
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    let Some(st) = app.session.active() else { return };
    let Some(section) = st.doc.sections.get(index) else { return };
    let (name, current, count) = (section.name.clone(), st.selection.slide, st.doc.sections.len());
    Menu::context(words.section_menu.clone(), opener).id_salt(("sorter-section-menu", index)).show(ui, |ui, _| {
        if MenuItem::new(words.rename_section.clone()).show(ui).ran {
            app.open_dialog("renameSection", json!({"index": index, "name": name}));
        }
        for (label, command, params, enabled) in [
            (words.add_section.clone(), "section.add", json!({"at": current}), true),
            (words.remove_section.clone(), "section.remove", json!({"index": index}), true),
            (words.remove_slides.clone(), "section.remove", json!({"index": index, "slides": true}), true),
            (words.move_up.clone(), "section.move", json!({"index": index, "to": index.saturating_sub(1)}), index > 0),
            (words.move_down.clone(), "section.move", json!({"index": index, "to": index + 1}), index + 1 < count),
        ] {
            MenuItem::command(CommandRef::with_params(command, params)).label(label).enabled(enabled).show(ui);
        }
    });
}

/// Notes Page: a slide and its editable notes on a Letter page.
pub fn notes_page(app: &mut SlideApp, ui: &mut Ui) {
    let Some(st) = app.session.active() else { return };
    let (doc, index, uid) = (st.doc.clone(), st.selection.slide, st.uid);
    let Some(slide) = doc.slides.get(index) else { return };
    let env = Env::of(ui);
    let words = env.words::<SorterWords>();
    let avail = ui.available_rect_before_wrap();
    let room = avail.shrink(env.tokens.space.pad.regular);
    let height = room.height().max(0.0).min(room.width().max(0.0) * 11.0 / 8.5);
    let page = Rect::from_center_size(avail.center(), vec2(height * 8.5 / 11.0, height));
    let k = page.width() / 612.0;
    let paper = (612.0, 792.0);
    let to_screen = |rect: deckcraft_geom::Rect| {
        Rect::from_min_max(page.min + vec2(rect.x0 as f32 * k, rect.y0 as f32 * k), page.min + vec2(rect.x1 as f32 * k, rect.y1 as f32 * k))
    };
    let (slide_box, notes_box) = deckcraft_engine::pdf::notes_frames(&doc, paper);
    let painter = ContentPainterCx::new(ui.painter_at(avail), &env, Ink::OnPanel);
    painter.with_draw(|draw| {
        draw.fill(&PaintShape::Rect(avail, CornerRadius::ZERO), draw.role(|color| color.surface.canvas));
        let [x, y] = env.tokens.elevation.knob.offset;
        draw.fill(&PaintShape::Rect(page.translate(vec2(x, y)), CornerRadius::ZERO), draw.role(|color| color.surface.shadow));
        draw.data_fill(&PaintShape::Rect(page, CornerRadius::ZERO), DataColor::new(Color32::WHITE));
        if let Some(master) = doc.notes_master.as_deref() {
            for piece in deckcraft_engine::pdf::master_text_pieces(&doc, master, paper, index + 1) {
                let size = piece.size as f32 * k;
                let at = page.min + vec2(piece.at.0 as f32 * k, piece.at.1 as f32 * k - size * 0.8);
                let color = DataColor::new(Color32::from_rgba_unmultiplied(piece.color.r, piece.color.g, piece.color.b, piece.color.a));
                let runs = [DocRun::new(piece.text.as_str(), craft::ui::fonts::FontRef::proportional(), size, color)];
                draw.doc(Rect::from_min_max(at, page.max), &DocText::new(&runs));
            }
        }
    });
    let thumbs = thumb_source::thumbnails(ui.ctx());
    let source = DeckThumbs::new(doc.clone(), app.ui.grayscale);
    thumb_source::picture(words.slide.fill(&[("number", &(index + 1).to_string())]), ThumbKey::Slide(slide.id), &thumbs, &source)
        .show_at(ui, to_screen(slide_box));
    painter.with_draw(|draw| {
        draw.stroke(&PaintShape::Rect(to_screen(slide_box), CornerRadius::ZERO), StrokeWidth::Thin, draw.role(|color| color.line.frame));
    });
    let mut edited = crate::notes::to_notes(&slide.notes);
    let out = NotesEditor::new(words.notes.clone(), &mut edited).id_salt(("notes-page", uid, slide.id.0)).zoom(k).show_at(ui, to_screen(notes_box));
    if out.changed {
        let body = crate::notes::apply(&slide.notes, &edited);
        let _ = app.run("slide.notes", json!({"body": body, "index": index, "coalesce": true}));
    }
}

/// Editable slide titles and body text inside the editor's Outline pane.
pub(crate) fn outline_body(app: &mut SlideApp, ui: &mut Ui, cx: &mut BodyCx<'_>) {
    let Some(st) = app.session.active() else { return };
    let (uid, doc, current) = (st.uid, st.doc.clone(), st.selection.slide);
    let words = cx.words::<SorterWords>();
    Stack::new().id_salt(("outline", uid)).surface(SurfaceKind::Panel).pad(Pad::Regular).scroll(Scroll::vertical()).fill().show(ui, |ui, _| {
        for (index, slide) in doc.slides.iter().enumerate() {
            let title = slide.shapes.iter().find(|shape| shape.ph_type().is_some_and(|kind| kind.is_title()));
            let body: Vec<_> = slide
                .shapes
                .iter()
                .filter(|shape| !shape.ph_type().is_some_and(|kind| kind.is_title() || kind.is_footer_kind()))
                .filter(|shape| shape.text.as_ref().is_some_and(|text| !text.is_empty()))
                .collect();
            // PLAN: plan error: Lazy::new has no estimate-free form; the first extent of an unshown row has no framework value.
            let _ = Lazy::new(("outline", uid, slide.id.0), 0.0).show(ui, |ui| {
                Stack::new().fill_width().show(ui, |ui, _| {
                    Row::new().fill_width().show(ui, |ui, _| {
                        Text::new((index + 1).to_string()).show(ui);
                        Picture::painter(Label::Empty, ThumbAspect::new(4, 3), |cx, rect| {
                            cx.with_draw(|draw| {
                                let shape = PaintShape::Rect(rect, CornerRadius::ZERO);
                                if index == current {
                                    draw.fill(&shape, draw.role(|color| color.accent.solid));
                                } else {
                                    draw.stroke(&shape, StrokeWidth::Thin, draw.role(|color| color.line.frame));
                                }
                            });
                        })
                        .show(ui);
                        if let Some(title) = title {
                            let text = title.text.as_ref().map(|text| text.text()).unwrap_or_default();
                            // PLAN: plan error: TextField has no title type role or weight prop for the Outline title.
                            outline_field(app, ui, (uid, title.id.0), index, &text, words.slide_title.clone(), false);
                        }
                    });
                    Stack::new().indent(2).fill_width().show(ui, |ui, _| {
                        for shape in &body {
                            if let Some(text) = &shape.text {
                                let text = text
                                    .paragraphs
                                    .iter()
                                    .map(|paragraph| format!("{}{}", "\t".repeat(paragraph.level as usize), paragraph.text()))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                outline_field(app, ui, (uid, shape.id.0), index, &text, words.slide_text.clone(), true);
                            }
                        }
                    });
                });
            });
        }
    });
}

fn outline_field(app: &mut SlideApp, ui: &mut Ui, key: (u64, u32), slide: usize, text: &str, label: Label, multiline: bool) {
    let mut field =
        TextField::new(label.clone(), Bind::given(text.to_owned())).id_salt(("outline-field", key)).placeholder(label).sizing(Sizing::FillWidth);
    if multiline {
        field = field.lines(text.lines().count().max(1));
    }
    let out = field.show(ui);
    if out.response.gained_focus() {
        let _ = app.run("slide.go", json!({"index": slide}));
    }
    if let Some(edited) = out.events.committed().filter(|edited| edited.as_str() != text) {
        let _ = app.run("text.set", json!({"id": key.1, "text": edited}));
    }
}

#[cfg(test)]
pub(crate) mod ui_tests;
