impl crate::SlideApp {
    /// The color scheme of the current slide, whose background the Format Background pane shows:
    /// its master's theme with the slide's color map. Falls back to the first master's.
    pub(crate) fn background_color_scheme(&self) -> crate::panels::fillui::EditedScheme {
        use crate::panels::fillui::EditedScheme;
        use deckcraft_model::resolve::Ctx;
        self.session
            .active()
            .and_then(|d| d.current_slide().and_then(|s| Ctx::for_slide(&d.doc, s)))
            .map(|c| EditedScheme { shown: c.scheme, raw: c.master.theme.colors.clone(), map: c.color_map })
            .unwrap_or_else(|| EditedScheme::plain(self.color_scheme()))
    }

    /// Returns the current presentation colour scheme.
    pub(crate) fn color_scheme(&self) -> deckcraft_color::ColorScheme {
        self.session.active().and_then(|d| d.doc.masters.first().map(|m| m.scheme())).unwrap_or_else(|| deckcraft_model::Theme::default().colors)
    }

    /// The color scheme of the page being edited: the scheme of the master a slide uses, with its
    /// color map, or of the master or layout open in Slide Master view. Falls back to the first
    /// master's. The map stays separate from the theme colors, so only `bg1`, `tx1`, `bg2` and
    /// `tx2` follow it.
    pub(crate) fn edited_color_scheme(&self) -> crate::panels::fillui::EditedScheme {
        use crate::panels::fillui::EditedScheme;
        use deckcraft_engine::Target;
        use deckcraft_model::resolve::Ctx;
        let of_master = |m: &deckcraft_model::Master| EditedScheme { shown: m.scheme(), raw: m.theme.colors.clone(), map: m.color_map.clone() };
        let of_ctx = |c: Ctx| EditedScheme { shown: c.scheme, raw: c.master.theme.colors.clone(), map: c.color_map };
        let edited = self.session.active().and_then(|d| {
            let doc = &d.doc;
            match d.selection.target {
                Target::Slides => doc.slides.get(d.selection.slide).and_then(|s| Ctx::for_slide(doc, s)).map(of_ctx),
                Target::Master { master } => doc.masters.get(master).map(|m| of_master(m)),
                Target::Layout { master, layout } => {
                    doc.masters.get(master).and_then(|m| m.layouts.get(layout).map(|l| of_ctx(Ctx::for_layout(doc, m, l))))
                }
                t @ (Target::Handout | Target::NotesMaster) => deckcraft_engine::page_master(doc, t).map(|m| of_master(m)),
            }
        });
        edited.unwrap_or_else(|| match self.session.active().and_then(|d| d.doc.masters.first()) {
            Some(m) => of_master(m),
            None => EditedScheme::plain(deckcraft_model::Theme::default().colors),
        })
    }
}
