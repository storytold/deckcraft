/// Returns the shared font catalogue.
#[allow(dead_code)] // P3(ribbon-w6): rb.A18
pub fn catalog() -> &'static std::sync::Arc<craft::font_catalog::Catalog> {
    todo!("rb.A18")
}

/// Returns the presentation theme font rows.
#[allow(dead_code)] // P3(ribbon-w6): rb.A18
pub fn theme_font_rows(app: &crate::SlideApp) -> Vec<craft::font_manager::picker::HostFontRow> {
    let _ = app;
    todo!("rb.A18")
}
