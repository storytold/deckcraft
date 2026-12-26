impl crate::SlideApp {
    /// Returns the current presentation colour scheme.
    pub(crate) fn color_scheme(&self) -> deckcraft_color::ColorScheme {
        self.session.active().and_then(|d| d.doc.masters.first().map(|m| m.scheme())).unwrap_or_else(|| deckcraft_model::Theme::default().colors)
    }
    /// The colour scheme of the slide being edited, through its own master and colour map: what its text
    /// colours resolve against. [`Self::color_scheme`] is the first master's, which differs in a deck with
    /// several masters.
    pub(crate) fn slide_color_scheme(&self) -> deckcraft_color::ColorScheme {
        self.session
            .active()
            .and_then(|d| d.current_slide().and_then(|slide| deckcraft_model::resolve::Ctx::for_slide(&d.doc, slide)).map(|ctx| ctx.scheme))
            .unwrap_or_else(|| self.color_scheme())
    }
}
