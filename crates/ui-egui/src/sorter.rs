//! Slide Sorter, Notes Page and the Outline pane.

use std::collections::HashSet;

use craft::behavior::{Selection, SelectionModel as _, keyed};
use craft::text::ui::notes::NotesEditor;
use craft::theme::{ControlSize, Mode};
use craft::ui::buttons::Button;
use craft::ui::contract::overlay::Anchor;
use craft::ui::contract::{
    Bind, BodyCx, CollectionEvent, Lazy, Pad, Props as _, ReorderRule, Scroll, Show as _, ShowCollection as _, ShowContainer as _, Sizing,
    ThemeScope, WordSetCx as _,
};
use craft::ui::display::{Picture, Shade, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::ThumbAspect;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::primitives::{ContentPainterCx, DocRun, DocText, PaintShape, StrokeWidth};
use craft::ui::runtime::commands::{CommandRef, CommandScope, CommandState, Commands as _, EditCommands};
use craft::ui::runtime::env::{Env, Label};
use craft::ui::style::{DataColor, FieldLook, Ink, SurfaceKind, TypeRole};
use craft::ui::text::TextField;
use craft::ui::tile_grid::{CaptionPlace, GridEvent, GridZoom, GroupHeads, PictureEdge, Tile, TileGrid, TileGroup, TileZoom};
use deckcraft_model::{Presentation, Section, SlideId};
use egui::{Color32, CornerRadius, Rect, Ui, UiBuilder, vec2};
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
        no_title: plain = "This slide has no title placeholder.";
        notes: plain = "Notes";
    }
}

/// The section menu's part in `SlideApp::pane_menu`, as the control protocol names it.
pub(crate) const SECTION_MENU: &str = "sorter-section";

/// Sorter-only state, independent of the document.
#[derive(Debug, Default)]
pub struct State {
    /// Fold keys follow a section's first slide across section moves; empty sections stay open.
    pub collapsed: HashSet<(u64, u32)>,
    /// A section whose title the next pass opens for editing, set by the automation interface.
    pub renaming: Option<usize>,
    /// The document and section the open section menu acts on. The menu closes when its index holds another section.
    pub menu_section: Option<(u64, Section)>,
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

/// Grid of slides with collapsible, editable and movable sections.
pub fn show(app: &mut SlideApp, ui: &mut Ui) {
    let Some(st) = app.session.active() else { return };
    let (uid, doc, cur) = (st.uid, st.doc.clone(), st.selection.slide);
    let lead = doc.slides.get(cur).map(|slide| Key::Slide(slide.id));
    let anchor = st.selection.range_anchor.map(|(first, _)| Key::Slide(first)).or(lead);
    // No selected slides (a new document) selects the current one.
    let selected =
        if st.selection.slides.is_empty() { lead.into_iter().collect() } else { st.selection.slides.iter().copied().map(Key::Slide).collect() };
    let mut selection = Selection::new(selected, lead, anchor);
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
            }
        }
        // The button stands off the window's edge, as production's 24 pt inset row.
        let add = Stack::new().pad(Pad::Roomy).show(ui, |ui, _| Button::new(words.add_section.clone()).show(ui).clicked());
        if add.inner == Some(true) {
            let _ = app.run("section.add", json!({"at": cur}));
        }
        let make_grid = || {
            TileGrid::new(words.sorter.clone())
                .id_salt(("sorter", uid))
                .caption(CaptionPlace::Below)
                .detail_line()
                .groups(&heads)
                .picture_edge(PictureEdge::Framed)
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
        if let Some(Key::Slide(id)) = out.response.menu.as_ref().map(|request| request.key) {
            crate::thumbs::slide_menu(ui, app, u64::from(id.0), opener, None);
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
                GridEvent::GroupMenu { group, .. } => {
                    if let Some(Key::Section(index)) = heads.get(group).map(|head| head.key) {
                        app.sorter.menu_section = doc.sections.get(index).map(|section| (uid, section.clone()));
                        app.pane_menu = Some((SECTION_MENU.into(), index as u64));
                    }
                }
                _ => {}
            }
        }
        // The grid reports a header's menu once, so the app holds the request until the menu closes. The control
        // protocol's `ui.contextMenu` asks for the same menu.
        if let Some(index) = app.pane_menu.as_ref().filter(|(part, _)| part == SECTION_MENU).and_then(|(_, index)| usize::try_from(*index).ok()) {
            let header =
                out.headers.iter().find(|(group, _)| heads.get(*group).is_some_and(|head| head.key == Key::Section(index))).map(|(_, rect)| *rect);
            section_menu(app, ui, index, opener, header, &words);
        }
    });
}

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

/// Shows the requested menu of section `index`, hanging from its `header`, until it closes.
fn section_menu(app: &mut SlideApp, ui: &mut Ui, index: usize, opener: &egui::Response, header: Option<Rect>, words: &SorterWords) {
    let Some(st) = app.session.active() else { return };
    let held = app.sorter.menu_section.as_ref();
    let Some(section) = st.doc.sections.get(index).filter(|section| held.is_some_and(|(uid, held)| *uid == st.uid && held == *section)) else {
        app.pane_menu = None;
        return;
    };
    let (name, current, count) = (section.name.clone(), st.selection.slide, st.doc.sections.len());
    let mut menu = Menu::context(words.section_menu.clone(), opener).id_salt(("sorter-section-menu", index)).open(Bind::given(true));
    if let Some(header) = header {
        menu = menu.anchor(Anchor::Rect(header));
    }
    let out = menu.show(ui, |ui, cx| {
        if MenuItem::new(words.rename_section.clone()).show(ui).ran {
            app.open_dialog("renameSection", json!({"index": index, "name": name}));
            cx.request_close();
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
    if out.closed.is_some() {
        app.pane_menu = None;
    }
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
                #[expect(clippy::disallowed_methods, reason = "a document colour, not chrome: no theme token names it")]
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
    let notes_rect = to_screen(notes_box);
    let mut edited = crate::notes::to_notes(&slide.notes);
    let mut notes_ui = ui.new_child(UiBuilder::new().id_salt(("notes-page-paper", uid, slide.id.0)).max_rect(notes_rect));
    // The notes box sits on the white printable page, so it reads in the light palette whatever the theme.
    let changed = Stack::new()
        .fill()
        .theme(ThemeScope::new().mode(Mode::Light))
        .show(&mut notes_ui, |ui, _| {
            NotesEditor::new(words.notes.clone(), &mut edited).id_salt(("notes-page", uid, slide.id.0)).zoom(k).show_at(ui, notes_rect).changed
        })
        .inner
        .unwrap_or(false);
    if changed {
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
                        Text::new((index + 1).to_string()).shade(Shade::Muted).show(ui);
                        // The slide marker is an outline, in the accent on the current slide.
                        Picture::painter(Label::Empty, ThumbAspect::new(7, 5), |cx, rect| {
                            cx.with_draw(|draw| {
                                let shape = PaintShape::Rect(rect, CornerRadius::ZERO);
                                let ink = if index == current { draw.role(|color| color.accent.solid) } else { draw.role(|color| color.text.muted) };
                                draw.stroke(&shape, StrokeWidth::Thin, ink);
                            });
                        })
                        .size(ControlSize::Sm)
                        .show(ui);
                        // A slide without a title placeholder still shows the title field, as every slide's first line.
                        let text = title.and_then(|title| title.text.as_ref()).map(|text| text.text()).unwrap_or_default();
                        let field = OutlineLine { key: (uid, slide.id.0), slide: index, shape: title.map(|title| title.id.0), title: true };
                        outline_field(app, ui, field, &text, &words);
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
                                let field = OutlineLine { key: (uid, slide.id.0), slide: index, shape: Some(shape.id.0), title: false };
                                outline_field(app, ui, field, &text, &words);
                            }
                        }
                    });
                });
            });
        }
    });
}

/// One editable line of the outline: a slide's title or one of its text shapes.
struct OutlineLine {
    /// The document and the slide's id.
    key: (u64, u32),
    slide: usize,
    /// The shape the text sets; `None` for the title of a slide without a title placeholder.
    shape: Option<u32>,
    title: bool,
}

/// Titles are single lines in a larger role than the body text, whose paragraphs wrap at the pane's width. Both are
/// set as running text, with no field box until they take focus.
fn outline_field(app: &mut SlideApp, ui: &mut Ui, line: OutlineLine, text: &str, words: &SorterWords) {
    let (title, label) = (line.title, if line.title { words.slide_title.clone() } else { words.slide_text.clone() });
    let field = TextField::new(label.clone(), Bind::given(text.to_owned()))
        .id_salt(("outline-field", line.key, line.shape, title))
        .placeholder(label)
        .look(FieldLook::Inline)
        .sizing(Sizing::FillWidth);
    let out = if title { field.role(TypeRole::BodyLarge) } else { field.wraps() }.show(ui);
    if out.response.gained_focus() {
        let _ = app.run("slide.go", json!({"index": line.slide}));
    }
    if let Some(edited) = out.events.committed().filter(|edited| edited.as_str() != text) {
        match line.shape {
            Some(id) => {
                let _ = app.run("text.set", json!({"id": id, "text": edited, "outline": !title}));
            }
            None => app.set_status(words.no_title.as_str().to_owned()),
        }
    }
}

#[cfg(test)]
pub(crate) mod ui_tests;
