//! Design tab and masters: themes, colours, fonts, backgrounds, slide size, header & footer,
//! Slide Master view.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use deckcraft_color::ColorScheme;
use deckcraft_geom::Size;
use deckcraft_model::text::{Run, RunKind, TextBody};
use deckcraft_model::theme::{FontScheme, Theme, builtin_color_schemes, builtin_font_schemes, builtin_format_schemes, builtin_themes};
use deckcraft_model::{Background, Fill, Master, MasterId, MediaId, MediaItem, PhType, Presentation, Shape, ShapeId, defaults};
use serde_json::{Value, json};

use super::{
    CommandSpec, NO_ID_SPACE, always, bad, bool_or, bool_param, cmd, color_param, color_value, f64_param, has_doc, has_slide, ok, opt_usize_param,
    rect_param, str_param, usize_param, with_param,
};
use crate::{DocState, Result, Session, Target, media_refs};

mod colors;
mod master_view;
mod slide_background;
mod slide_setup;

use colors::{colors, effects, fonts, variant, variants};
use master_view::{
    close_master, delete_layout, handout_placeholders, handout_view, in_handout, in_notes_master, insert_layout, insert_placeholder, master_view,
    notes_placeholders, notes_view, placeholders, preserve, rename_layout,
};
pub use master_view::{handout_placeholder, notes_placeholder};
use slide_background::{background, hide_bg_graphics};
// PLAN: assumed slide_setup::SLIDE_SIZE_RANGE: RangeInclusive<f64> (dialogs-w8)
pub use slide_setup::{SLIDE_SIZE_RANGE, civil, date_field_text, today};
use slide_setup::{ShapeScale, cell_default_sizes, header_footer, scale_shapes, slide_size};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("design.theme", "Themes", ["Design", "Themes"], None, "{name} (see design.themes) | {opened: true}", has_doc, theme),
        cmd!(
            "design.browseTheme",
            "Browse for Themes…",
            ["Design", "Themes"],
            None,
            "{path} | {name, data: base64} — apply a .pptx or .potx's slide master and layouts (slides move to the matching layouts), or a .thmx's theme",
            has_doc,
            browse_theme
        ),
        cmd!(
            query "design.themes",
            "Theme Gallery",
            [],
            None,
            "{} → built-in themes and schemes, and opened colour and font schemes for the current master, if any",
            always,
            themes
        ),
        cmd!(
            "design.colors",
            "Colors",
            ["Design", "Variants"],
            None,
            "{} opens Create New Theme Colors | {name} | {opened: true} | {colors: {dk1|lt1|dk2|lt2|accent1..6|hlink|folHlink: #RRGGBB}}",
            has_doc,
            colors
        ),
        cmd!("design.variant", "Variants", ["Design", "Variants"], None, "{index: 0..3} (see design.variants)", has_doc, variant),
        cmd!(query "design.variants", "Variant Gallery", [], None, "{} → the current theme's four colour variants and which is applied", has_doc, variants),
        cmd!(
            "design.fonts",
            "Fonts",
            ["Design", "Variants"],
            None,
            "{} opens Create New Theme Fonts | {name} | {opened: true} | {major, minor}",
            has_doc,
            fonts
        ),
        cmd!("design.effects", "Effects", ["Design", "Variants"], None, "{name} (see design.themes)", has_doc, effects),
        cmd!(
            "design.background",
            "Format Background",
            ["Design", "Customize"],
            None,
            "{color? | gradient? | picture?: base64 | pattern? | style?: 1..12 | reset?, all?: bool, index?, transparency?: 0..1, pictureProps?: {tile?, offsetX?, offsetY?: pt, scaleX?, scaleY?: 0.01..10, align?, mirror?, stretch?: [l,t,r,b], rotateWithShape?}, copy?: bool}",
            has_slide,
            background
        ),
        cmd!("design.hideBackgroundGraphics", "Hide Background Graphics", ["Format Background"], None, "{hide?: bool}", has_slide, hide_bg_graphics),
        cmd!(
            "design.slideSize",
            "Slide Size",
            ["Design", "Customize"],
            None,
            "{preset: widescreen|standard|…, orientation?: portrait|landscape, scale?: maximize|ensureFit|none} | {w: pt, h: pt, orientation?: portrait|landscape, scale?: maximize|ensureFit|none}",
            has_doc,
            slide_size
        ),
        cmd!(
            "design.headerFooter",
            "Header and Footer…",
            ["Insert", "Text"],
            None,
            "{date?: bool, dateText?: fixed text, slideNumber?: bool, footer?: bool, footerText?, hideOnTitle?: bool, all?: bool (default true)}",
            has_doc,
            header_footer
        ),
        cmd!(noundo "view.slideMaster", "Slide Master", ["View", "Master Views"], None, "{master?: index, layout?: index, toggle?: bool}", has_doc, master_view),
        cmd!(
            "view.handoutMaster",
            "Handout Master",
            ["View", "Master Views"],
            None,
            "{toggle?: bool} (creates the handout master with header, date, footer and page number if the deck has none)",
            has_doc,
            handout_view
        ),
        cmd!(
            "handout.placeholders",
            "Handout Placeholders",
            ["Handout Master", "Placeholders"],
            None,
            "{header?: bool, date?: bool, footer?: bool, pageNumber?: bool} (show or hide each)",
            in_handout,
            handout_placeholders
        ),
        cmd!(
            "view.notesMaster",
            "Notes Master",
            ["View", "Master Views"],
            None,
            "{toggle?: bool} (creates the notes master with header, date, slide image, notes body, footer and page number if the deck has none)",
            has_doc,
            notes_view
        ),
        cmd!(
            "notes.placeholders",
            "Notes Placeholders",
            ["Notes Master", "Placeholders"],
            None,
            "{header?, date?, slideImage?, body?, footer?, pageNumber?: bool} (show or hide each)",
            in_notes_master,
            notes_placeholders
        ),
        cmd!(noundo "view.closeMaster", "Close Master View", ["Slide Master", "Close"], None, "{}", has_doc, close_master),
        cmd!("master.insertLayout", "Insert Layout", ["Slide Master", "Edit Master"], None, "{name?}", has_doc, insert_layout),
        cmd!("master.renameLayout", "Rename Layout", ["Slide Master", "Edit Master"], None, "{name, master?, layout?}", has_doc, rename_layout),
        cmd!("master.deleteLayout", "Delete Layout", ["Slide Master", "Edit Master"], None, "{master?, layout?}", has_doc, delete_layout),
        cmd!(
            "master.insertPlaceholder",
            "Insert Placeholder",
            ["Slide Master", "Master Layout"],
            None,
            "{kind: content|text|picture|chart|table|media, rect?: [x,y,w,h]}",
            has_doc,
            insert_placeholder
        ),
        cmd!("master.preserve", "Preserve", ["Slide Master", "Edit Master"], None, "{preserve?: bool}", has_doc, preserve),
        cmd!(
            "master.placeholders",
            "Layout Placeholders",
            ["Slide Master", "Edit Master"],
            None,
            "{title?: bool, footers?: bool}",
            has_doc,
            placeholders
        ),
    ]
}

/// Theme data from an opened presentation, independent of later saves and Undo history.
#[derive(Clone, Debug)]
pub(crate) struct OpenedTheme {
    master: MasterId,
    master_name: String,
    theme: Theme,
    color_map: Vec<(String, String)>,
    media: Vec<MediaItem>,
    show_in_theme_gallery: bool,
}

impl OpenedTheme {
    fn is_current(&self, doc: &Presentation, master: &Master) -> bool {
        if self.master_name != master.name || self.color_map != master.color_map {
            return false;
        }
        if self.theme == master.theme {
            return self.media.iter().all(|saved| doc.media(saved.id).is_some_and(|item| same_theme_media(saved, item)));
        }
        if self.media.is_empty() || self.theme.name != master.theme.name {
            return false;
        }

        // Restored pictures can have different ids. Compare the content of corresponding
        // references before using their current ids to compare the rest of the theme.
        let mut current_ids = Vec::new();
        media_refs::visit::theme(&master.theme, &mut |id| current_ids.push(*id));
        let mut current_ids = current_ids.into_iter();
        let mut theme = self.theme.clone();
        let mut media_match = true;
        media_refs::visit_mut::theme(&mut theme, &mut |id| {
            let Some(current) = current_ids.next() else {
                media_match = false;
                return;
            };
            let saved = self.media.iter().find(|item| item.id == *id);
            media_match &= saved.map_or(*id == current, |saved| doc.media(current).is_some_and(|item| same_theme_media(saved, item)));
            *id = current;
        });
        media_match && theme == master.theme
    }
}

fn same_theme_media(a: &MediaItem, b: &MediaItem) -> bool {
    a.content_type == b.content_type && a.link == b.link && a.data == b.data
}

impl DocState {
    /// The master whose theme the Design theme action will change.
    pub fn design_master(&self) -> Option<&Master> {
        self.doc.masters.get(master_index(&self.doc, &self.selection)).map(AsRef::as_ref)
    }

    /// The opened theme for the current master, and whether it is already applied.
    pub fn opened_design_theme(&self) -> Option<(&Theme, bool)> {
        let master = self.design_master()?;
        let opened = self.opened_theme(master.id).filter(|opened| opened.show_in_theme_gallery)?;
        Some((&opened.theme, opened.is_current(&self.doc, master)))
    }

    /// The palette and font scheme captured when the current master was opened.
    pub fn opened_design_schemes(&self) -> Option<(&ColorScheme, &FontScheme)> {
        let opened = self.opened_theme(self.design_master()?.id)?;
        Some((&opened.theme.colors, &opened.theme.fonts))
    }

    fn opened_theme(&self, master: MasterId) -> Option<&OpenedTheme> {
        self.opened_themes.iter().find(|theme| theme.master == master)
    }
}

pub(super) fn remember_opened_themes(st: &mut DocState) {
    let builtins = builtin_themes();
    st.opened_themes = st
        .doc
        .masters
        .iter()
        .map(|m| {
            let mut ids = BTreeSet::new();
            media_refs::visit::theme(&m.theme, &mut |id| {
                ids.insert(*id);
            });
            OpenedTheme {
                master: m.id,
                master_name: m.name.clone(),
                theme: m.theme.clone(),
                color_map: m.color_map.clone(),
                media: ids.into_iter().filter_map(|id| st.doc.media(id).cloned()).collect(),
                show_in_theme_gallery: !m.color_map.is_empty() || !builtins.contains(&m.theme),
            }
        })
        .collect();
}

fn apply_opened_theme(s: &mut Session) -> Result<Value> {
    let st = s.active().ok_or_else(|| bad("design.theme", "no presentation"))?;
    let master = st.design_master().ok_or_else(|| bad("design.theme", "no master"))?;
    let opened = st
        .opened_theme(master.id)
        .filter(|opened| opened.show_in_theme_gallery)
        .ok_or_else(|| bad("design.theme", "no opened theme for this master"))?;
    let response = json!({"theme": opened.theme.name});
    if !opened.is_current(&st.doc, master) {
        let opened = opened.clone();
        s.edit(|doc, sel| {
            // Compression can remove an unused theme asset. A later paste can reuse its id.
            let mut remap = HashMap::new();
            for mut item in opened.media {
                if doc.media(item.id).is_some_and(|existing| same_theme_media(&item, existing)) {
                    continue;
                }
                if let Some(reuse) = doc.media.iter().find(|existing| same_theme_media(&item, existing)) {
                    remap.insert(item.id, reuse.id);
                    continue;
                }
                if doc.media(item.id).is_some() {
                    let id = MediaId(doc.alloc_id().ok_or_else(|| bad("design.theme", NO_ID_SPACE))?);
                    remap.insert(item.id, id);
                    item.id = id;
                }
                doc.next_id = doc.next_id.max(item.id.0);
                doc.media.push(item);
            }
            let mut theme = opened.theme;
            if !remap.is_empty() {
                media_refs::visit_mut::theme(&mut theme, &mut |id| {
                    if let Some(new) = remap.get(id) {
                        *id = *new;
                    }
                });
            }
            let mi = master_index(doc, sel);
            let m = Arc::make_mut(doc.masters.get_mut(mi).ok_or_else(|| bad("design.theme", "no master"))?);
            m.theme = theme;
            m.name = opened.master_name;
            m.color_map = opened.color_map;
            Ok(())
        })?;
    }
    Ok(response)
}

fn theme(s: &mut Session, p: &Value) -> Result<Value> {
    if bool_or(p, "opened", false) {
        return apply_opened_theme(s);
    }
    let name = str_param(p, "name").ok_or_else(|| bad("design.theme", "missing `name`"))?;
    let t =
        builtin_themes().into_iter().find(|t| t.name.eq_ignore_ascii_case(name)).ok_or_else(|| bad("design.theme", format!("no theme `{name}`")))?;
    s.edit(|doc, sel| {
        let mi = master_index(doc, sel);
        let m = doc.masters.get_mut(mi).ok_or_else(|| bad("design.theme", "no master"))?;
        let m = Arc::make_mut(m);
        m.theme = t.clone();
        m.name = t.name.clone();
        m.color_map = vec![];
        Ok(())
    })?;
    Ok(json!({"theme": name}))
}

fn browse_theme(s: &mut Session, p: &Value) -> Result<Value> {
    let bytes = if let Some(data) = str_param(p, "data") {
        super::base64_decode(data).ok_or_else(|| bad("design.browseTheme", "invalid base64 `data`"))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let path = str_param(p, "path").ok_or_else(|| bad("design.browseTheme", "give `path` or `data`"))?;
            crate::io::read_file(path).map_err(crate::EngineError::Other)?
        }
        #[cfg(target_arch = "wasm32")]
        return Err(bad("design.browseTheme", "give `data`"));
    };
    if !deckcraft_pptx::sniff(&bytes) {
        return Err(bad("design.browseTheme", "not a theme or PowerPoint file"));
    }
    // A presentation or template brings its slide master and layouts, as in PowerPoint; a .thmx
    // (its main part is a theme, not a presentation) brings the theme alone.
    if let Ok(src) = super::file::open_presentation("theme.pptx", &bytes)
        && src.masters.first().is_some_and(|m| !m.layouts.is_empty())
    {
        return apply_master(s, &src);
    }
    let (theme, media) = deckcraft_pptx::import_theme(&bytes).map_err(|e| bad("design.browseTheme", e.to_string()))?;
    let name = theme.name.clone();
    s.edit(|doc, sel| {
        // The theme's pictures (format-scheme blip fills) get ids of this deck.
        let mut map = std::collections::HashMap::new();
        for m in &media {
            let id = doc.add_media(&m.name, &m.content_type, m.data.as_ref().clone()).ok_or_else(|| bad("design.browseTheme", NO_ID_SPACE))?;
            map.insert(m.id.0, id.0);
        }
        let theme = if map.is_empty() { theme.clone() } else { remap_media_ids(&theme, &map)? };
        let mi = master_index(doc, sel);
        let m = Arc::make_mut(doc.masters.get_mut(mi).ok_or_else(|| bad("design.browseTheme", "no master"))?);
        m.theme = theme;
        m.color_map = vec![];
        Ok(())
    })?;
    Ok(json!({"theme": name}))
}

/// Design › Browse for Themes… with a `.pptx` / `.potx`: its first master and layouts replace the
/// master the current slide uses (a preserved master stays beside it), stretched to this deck's
/// slide size. Each slide on it moves to the new layout with the same name, else the same kind,
/// keeping its content as Layout does.
fn apply_master(s: &mut Session, src: &Presentation) -> Result<Value> {
    let from = src.masters.first().ok_or_else(|| bad("design.browseTheme", "no master"))?;
    let theme = from.theme.name.clone();
    s.edit(|doc, sel| {
        let mi = master_index(doc, sel);
        let old = doc.masters.get(mi).cloned().ok_or_else(|| bad("design.browseTheme", "no master"))?;
        let (mut media, mut layouts) = Default::default();
        let mut m = super::reuse::import_master("design.browseTheme", doc, src, from, &mut media, &mut layouts)?;
        let (sx, sy) = (doc.slide_size.width / src.slide_size.width.max(1.0), doc.slide_size.height / src.slide_size.height.max(1.0));
        if (sx - 1.0).abs() > 1e-9 || (sy - 1.0).abs() > 1e-9 {
            let cell_sizes = cell_default_sizes(&m.other_style, &doc.default_text_style);
            scale_shapes(&mut m.shapes, ShapeScale { sx, sy, k: 1.0, table_k: 1.0, cell_sizes, ox: 0.0, oy: 0.0 });
            for l in &mut m.layouts {
                scale_shapes(&mut l.shapes, ShapeScale { sx, sy, k: 1.0, table_k: 1.0, cell_sizes, ox: 0.0, oy: 0.0 });
            }
        }
        let moves: Vec<(usize, deckcraft_model::LayoutId)> =
            doc.slides.iter().enumerate().filter_map(|(i, sl)| old.layout(sl.layout).and_then(|l| matching_layout(&m, l)).map(|l| (i, l))).collect();
        let layouts = m.layouts.len();
        if old.preserve {
            doc.masters.insert(mi, Arc::new(m));
        } else if let Some(slot) = doc.masters.get_mut(mi) {
            *slot = Arc::new(m);
        }
        for (i, l) in &moves {
            super::slide::apply_layout(doc, *i, *l)?;
        }
        // The source deck's slides do not come along, so its slide ids would name unrelated slides here.
        // The links the shared styles keep (web pages, other decks) move into the slides that now use
        // this master first, so removing the slide links from the styles does not take them along.
        let (none, mut lost) = (Default::default(), 0);
        let ours: Vec<_> = doc.masters.get(mi).map(|m| m.layouts.iter().map(|l| l.id).collect()).unwrap_or_default();
        let users: Vec<usize> = (0..doc.slides.len()).filter(|&i| ours.contains(&doc.slides[i].layout)).collect();
        let mut copies: Vec<deckcraft_model::Slide> = users.iter().map(|&i| doc.slides[i].as_ref().clone()).collect();
        super::reuse::localize_master_links(doc, mi, &mut copies, &none);
        for (i, sl) in users.into_iter().zip(copies) {
            doc.slides[i] = Arc::new(sl);
        }
        super::reuse::relink_master(doc, mi, &none, &mut lost);
        if let Target::Layout { master, .. } = sel.target {
            sel.target = Target::Master { master };
        }
        sel.shapes.clear();
        sel.text = None;
        Ok(json!({"theme": theme, "layouts": layouts, "slides": moves.len(), "lostLinks": lost}))
    })
}

/// The layout of `m` a slide on `from` moves to: same name, else same kind (not for custom
/// layouts), else Title and Content, else the first.
fn matching_layout(m: &deckcraft_model::Master, from: &deckcraft_model::Layout) -> Option<deckcraft_model::LayoutId> {
    use deckcraft_model::LayoutType;
    let ls = &m.layouts;
    ls.iter()
        .find(|l| !from.name.is_empty() && l.name.trim().eq_ignore_ascii_case(from.name.trim()))
        .or_else(|| ls.iter().find(|l| from.kind != LayoutType::Custom && l.kind == from.kind))
        .or_else(|| ls.iter().find(|l| l.kind == LayoutType::TitleAndContent))
        .or_else(|| ls.first())
        .map(|l| l.id)
}

/// `theme` with every `media` id field rewritten through `map` (format-scheme picture fills).
fn remap_media_ids(theme: &deckcraft_model::theme::Theme, map: &std::collections::HashMap<u32, u32>) -> Result<deckcraft_model::theme::Theme> {
    fn rec(v: &mut Value, map: &std::collections::HashMap<u32, u32>, depth: usize) {
        if depth > 64 {
            return;
        }
        match v {
            Value::Object(o) => {
                for (k, x) in o.iter_mut() {
                    if k == "media"
                        && let Some(n) = x.as_u64().and_then(|n| u32::try_from(n).ok())
                        && let Some(new) = map.get(&n)
                    {
                        *x = json!(new);
                    } else {
                        rec(x, map, depth + 1);
                    }
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|x| rec(x, map, depth + 1)),
            _ => {}
        }
    }
    let mut v = serde_json::to_value(theme).map_err(|e| bad("design.browseTheme", e.to_string()))?;
    rec(&mut v, map, 0);
    serde_json::from_value(v).map_err(|e| bad("design.browseTheme", e.to_string()))
}

fn master_index(doc: &Presentation, sel: &crate::Selection) -> usize {
    match sel.target {
        Target::Master { master } | Target::Layout { master, .. } => master,
        Target::Slides | Target::Handout | Target::NotesMaster => {
            doc.slides.get(sel.slide).and_then(|s| doc.masters.iter().position(|m| m.layout(s.layout).is_some())).unwrap_or(0)
        }
    }
}

fn themes(s: &mut Session, _p: &Value) -> Result<Value> {
    let opened = s.active().and_then(|st| {
        let (colors, fonts) = st.opened_design_schemes()?;
        // `theme` is present only when `design.theme {opened: true}` can restore the whole theme.
        let theme = st.opened_design_theme().map(|(theme, applied)| json!({"name": theme.name, "applied": applied}));
        Some(json!({
            "colorScheme": colors.name,
            "fontScheme": {"name": fonts.name, "major": fonts.major.latin, "minor": fonts.minor.latin},
            "theme": theme,
        }))
    });
    Ok(json!({
        "themes": builtin_themes().iter().map(|t| json!({"name": t.name, "major": t.fonts.major.latin, "minor": t.fonts.minor.latin, "colors": t.colors.colors.iter().map(|c| format!("#{}", c.hex())).collect::<Vec<_>>()})).collect::<Vec<_>>(),
        "colorSchemes": builtin_color_schemes().iter().map(|c| c.name.clone()).collect::<Vec<_>>(),
        "fontSchemes": builtin_font_schemes().iter().map(|f| json!({"name": f.name, "major": f.major.latin, "minor": f.minor.latin})).collect::<Vec<_>>(),
        "effectSchemes": builtin_format_schemes().iter().map(|f| f.name.clone()).collect::<Vec<_>>(),
        "opened": opened,
    }))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod browse_theme_tests;

#[cfg(test)]
mod master_view_tests;

/// A master view whose shown state is shared by commands and the ribbon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MasterView {
    /// Any master view.
    Slide,
    /// The handout master view.
    Handout,
    /// The notes master view.
    Notes,
}
/// Reports whether the requested master view is shown, or false without a document.
pub fn master_view_shown(s: &Session, which: MasterView) -> bool {
    s.active().is_some_and(|st| match which {
        MasterView::Slide => st.selection.target != Target::Slides,
        MasterView::Handout => st.selection.target == Target::Handout,
        MasterView::Notes => st.selection.target == Target::NotesMaster,
    })
}

#[cfg(test)]
mod opened_theme_tests {
    use super::{Arc, Session, json};
    use deckcraft_model::style::PictureFill;
    use deckcraft_model::{Fill, Shape, ShapeId, ShapeKind, Xfrm, defaults, theme::builtin_themes};

    #[test]
    fn opened_themes_belong_to_their_masters_and_documents() {
        let mut session = Session::new();
        let mut doc = deckcraft_model::defaults::new_presentation(None);
        let original = doc.clone();
        let mut second =
            super::super::reuse::import_master("test", &mut doc, &original, &original.masters[0], &mut Default::default(), &mut Default::default())
                .unwrap();
        second.theme.name = "Second master".into();
        doc.masters.push(Arc::new(second));
        let swatch = b"<svg xmlns='http://www.w3.org/2000/svg'/>";
        let picture = doc.add_media("swatch.svg", "image/svg+xml", swatch.to_vec()).unwrap();
        let first = Arc::make_mut(&mut doc.masters[0]);
        first.theme.name = "Ember".into();
        first.theme.format.fills.push(Fill::Picture(PictureFill { media: picture, ..Default::default() }));
        let opened = first.theme.clone();
        let index = super::super::file::add_opened(&mut session, "Themes.pptx", None, doc);

        session.execute("design.theme", &json!({"name": "Ember"})).unwrap();
        let state = session.active().unwrap();
        let builtin = builtin_themes().into_iter().find(|t| t.name == "Ember").unwrap();
        assert_eq!(state.design_master().unwrap().theme, builtin);
        assert_eq!(state.opened_design_theme(), Some((&opened, false)));
        let choices = session.execute("design.themes", &json!({})).unwrap();
        assert_eq!(choices["opened"]["theme"], json!({"name": "Ember", "applied": false}));

        // Emulate removal of an unused format-scheme asset after changing and saving the theme.
        session
            .edit(|doc, _| {
                doc.media.retain(|item| item.id != picture);
                Ok(())
            })
            .unwrap();
        super::super::file::mark_saved(&mut session, None).unwrap();
        session.execute("view.slideMaster", &json!({"master": 1})).unwrap();
        assert_eq!(session.active().unwrap().opened_design_theme().unwrap().0.name, "Second master");
        session.execute("design.theme", &json!({"opened": true})).unwrap();
        let state = session.active().unwrap();
        assert_eq!(state.design_master().unwrap().theme.name, "Second master");
        assert_eq!(state.doc.masters[0].theme, builtin);

        session.execute("view.slideMaster", &json!({"master": 0})).unwrap();
        session.execute("design.theme", &json!({"opened": true})).unwrap();
        let state = session.active().unwrap();
        assert_eq!(state.opened_design_theme(), Some((&opened, true)));
        assert_eq!(state.doc.masters[1].theme.name, "Second master");
        assert_eq!(state.doc.media(picture).unwrap().data.as_slice(), swatch);
        let choices = session.execute("design.themes", &json!({})).unwrap();
        assert_eq!(choices["opened"]["theme"], json!({"name": "Ember", "applied": true}));

        session.execute("file.new", &json!({})).unwrap();
        assert!(session.active().unwrap().opened_design_theme().is_none());
        assert!(session.execute("design.theme", &json!({"opened": true})).is_err());
        session.set_active(index);
        assert_eq!(session.active().unwrap().opened_design_theme(), Some((&opened, true)));
    }

    #[test]
    fn restoring_an_opened_theme_keeps_a_picture_pasted_under_its_old_media_id() {
        let swatch = b"<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'/>";
        let pasted_picture = b"<svg xmlns='http://www.w3.org/2000/svg' width='8' height='8'/>";
        let mut doc = defaults::new_presentation(None);
        let id = doc.add_media("swatch.svg", "image/svg+xml", swatch.to_vec()).unwrap();
        let theme = &mut Arc::make_mut(&mut doc.masters[0]).theme;
        theme.name = "Embedded swatch".into();
        let swatch_fill = Fill::Picture(PictureFill { media: id, ..Default::default() });
        theme.format.fills.push(swatch_fill.clone());
        theme.format.bg_fills.push(swatch_fill);
        let mut session = Session::new();
        super::super::file::add_opened(&mut session, "Themes.pptx", None, doc);

        session.execute("design.theme", &json!({"name": "Ember"})).unwrap();
        // Model the removal of the unused asset after a picture edit releases its last reference.
        session
            .edit(|doc, _| {
                doc.media.retain(|item| item.id != id);
                Ok(())
            })
            .unwrap();
        let mut other = Session::with_new();
        other
            .edit(|doc, sel| {
                let media = doc.add_media("pasted.svg", "image/svg+xml", pasted_picture.to_vec()).unwrap();
                assert_eq!(media, id);
                let shape = ShapeId(doc.alloc_id().unwrap());
                Arc::make_mut(&mut doc.slides[0]).shapes.push(Shape {
                    id: shape,
                    kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
                    xfrm: Some(Xfrm::new(10.0, 10.0, 40.0, 40.0)),
                    ..Default::default()
                });
                sel.shapes = vec![shape];
                Ok(())
            })
            .unwrap();
        other.execute("edit.copy", &json!({})).unwrap();
        session.clipboard = other.clipboard.clone();
        session.execute("edit.paste", &json!({})).unwrap();
        let before = session.active().unwrap().doc.clone();
        assert_eq!(before.media(id).unwrap().data.as_slice(), pasted_picture);

        session.execute("design.theme", &json!({"opened": true})).unwrap();
        let state = session.active().unwrap();
        let restored = state.doc.clone();
        let format = &state.design_master().unwrap().theme.format;
        let Some(Fill::Picture(fill)) = format.fills.last() else { panic!("missing theme swatch") };
        assert_ne!(fill.media, id);
        assert_eq!(format.bg_fills.last(), format.fills.last());
        assert_eq!(restored.media(fill.media).unwrap().data.as_slice(), swatch);
        assert_eq!(restored.media(id).unwrap().data.as_slice(), pasted_picture);
        assert_eq!(restored.slides, before.slides);
        assert!(state.opened_design_theme().unwrap().1);

        session.execute("design.theme", &json!({"opened": true})).unwrap();
        assert!(Arc::ptr_eq(&session.active().unwrap().doc, &restored));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.active().unwrap().doc, before);
    }

    #[test]
    fn restoring_an_opened_theme_reuses_equivalent_media_under_a_different_id() {
        let swatch = b"<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'/>";
        let mut doc = defaults::new_presentation(None);
        let original = doc.add_media("swatch.svg", "image/svg+xml", swatch.to_vec()).unwrap();
        let theme = &mut Arc::make_mut(&mut doc.masters[0]).theme;
        theme.name = "Embedded swatch".into();
        let fill = Fill::Picture(PictureFill { media: original, ..Default::default() });
        theme.format.fills.push(fill.clone());
        theme.format.bg_fills.push(fill);
        let mut session = Session::new();
        super::super::file::add_opened(&mut session, "Themes.pptx", None, doc);
        session.execute("design.theme", &json!({"name": "Ember"})).unwrap();
        let mut replacement = original;
        session
            .edit(|doc, _| {
                doc.media.retain(|item| item.id != original);
                replacement = doc.add_media("reused.svg", "image/svg+xml", swatch.to_vec()).unwrap();
                Ok(())
            })
            .unwrap();
        assert_ne!(original, replacement);
        let before = session.active().unwrap().doc.clone();
        session.execute("design.theme", &json!({"opened": true})).unwrap();
        let state = session.active().unwrap();
        let format = &state.design_master().unwrap().theme.format;
        let Some(Fill::Picture(fill)) = format.fills.last() else { panic!("missing theme swatch") };
        assert_eq!(fill.media, replacement);
        assert_eq!(format.bg_fills.last(), format.fills.last());
        assert_eq!(state.doc.media.len(), before.media.len());
        assert!(state.opened_design_theme().unwrap().1);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.active().unwrap().doc, before);
    }

    #[test]
    fn restoring_an_opened_scheme_uses_the_current_master_and_leaves_the_other_scheme_alone() {
        let mut session = Session::new();
        let mut doc = deckcraft_model::defaults::new_presentation(None);
        let original = doc.clone();
        let first = &original.masters[0].theme;
        let mut second =
            super::super::reuse::import_master("test", &mut doc, &original, &original.masters[0], &mut Default::default(), &mut Default::default())
                .unwrap();
        second.theme.colors.name = "Imported palette".into();
        second.theme.fonts.name = "Imported fonts".into();
        second.theme.fonts.major.scripts.push(deckcraft_model::theme::ScriptFont { script: "Arab".into(), typeface: "Test Arabic".into() });
        let saved_fonts = second.theme.fonts.clone();
        doc.masters.push(Arc::new(second));
        super::super::file::add_opened(&mut session, "Schemes.pptx", None, doc);

        // A built-in theme needs no extra Themes tile, but its opened font scheme is still available.
        assert!(session.active().unwrap().opened_design_theme().is_none());
        assert_eq!(session.active().unwrap().opened_design_schemes(), Some((&first.colors, &first.fonts)));
        session.execute("view.slideMaster", &json!({"master": 1})).unwrap();
        session.execute("design.colors", &json!({"name": "Ocean"})).unwrap();
        session.execute("design.fonts", &json!({"name": "Inter"})).unwrap();
        let before = session.active().unwrap().design_master().unwrap().theme.clone();
        let choices = session.execute("design.themes", &json!({})).unwrap();
        assert_eq!(choices["opened"]["colorScheme"], "Imported palette");
        assert_eq!(choices["opened"]["fontScheme"]["name"], "Imported fonts");
        assert_eq!(choices["opened"]["theme"]["applied"], false);

        session.execute("design.fonts", &json!({"opened": true})).unwrap();
        let state = session.active().unwrap();
        let theme = &state.design_master().unwrap().theme;
        assert_eq!(theme.fonts, saved_fonts);
        assert_eq!(theme.colors, before.colors);
        assert_eq!(state.doc.masters[0].theme, *first);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.active().unwrap().design_master().unwrap().theme, before);

        session.execute("file.new", &json!({})).unwrap();
        assert!(session.execute("design.fonts", &json!({"opened": true})).is_err());
        assert!(session.execute("design.colors", &json!({"opened": true})).is_err());
    }
}
