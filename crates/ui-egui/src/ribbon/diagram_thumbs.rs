use craft::ui::primitives::{Revision, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails};
use deckcraft_model::{DiagramNode, Presentation};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// The SmartArt layout thumbnail source.
pub(crate) struct DiagramThumbs<'a> {
    doc: &'a Arc<Presentation>,
    slide: usize,
    style: &'a str,
    colors: &'a str,
    nodes: Option<&'a [DiagramNode]>,
}

impl ThumbSource<u64> for DiagramThumbs<'_> {
    fn revision_guard(&self, _: &u64, _: &ThumbRequest) -> Option<Arc<dyn std::any::Any + Send + Sync>> {
        // A weak lease prevents an allocation address from being reused while its pixels remain cached.
        Some(Arc::new(Arc::downgrade(self.doc)))
    }

    fn revision(&self, key: &u64, _: &ThumbRequest) -> Revision {
        // Presentation snapshots include the master's theme, slide colour map and media context.
        Revision::of(&(key, Arc::as_ptr(self.doc).addr(), self.slide))
    }
    fn render(&self, key: &u64, request: &ThumbRequest) -> ThumbRender {
        let Some((kind, outline)) = deckcraft_engine::cmd::smartart::LAYOUTS
            .iter()
            .find_map(|(kind, _)| [false, true].into_iter().find(|outline| self.key(kind, *outline) == *key).map(|outline| (*kind, outline)))
        else {
            return ThumbRender::Blank;
        };
        let Some(slide) = self.doc.slides.get(self.slide).or_else(|| self.doc.slides.first()) else {
            return ThumbRender::Blank;
        };
        let mut slide = slide.as_ref().clone();
        let graphic = deckcraft_engine::cmd::smartart::preview(kind, self.style, self.colors, if outline { self.nodes } else { None });
        let id = graphic.id;
        slide.shapes = vec![graphic];
        match deckcraft_render::render_shape(self.doc, &slide, id, f64::from(request.side) / 336.0) {
            Some(image) => ThumbRender::Ready(crate::textures::to_color_image(&image, false)),
            None => ThumbRender::Blank,
        }
    }
}

/// Returns the shared layout thumbnail store.
pub(crate) fn thumbnails(ctx: &egui::Context) -> Thumbnails<u64> {
    Thumbnails::in_context(ctx, "deckcraft.diagrams", ThumbnailOptions::new())
}

impl<'a> DiagramThumbs<'a> {
    /// Creates this pass's source with the active document's rendering context and diagram look.
    pub(crate) fn new(doc: &'a Arc<Presentation>, slide: usize, style: &'a str, colors: &'a str, nodes: Option<&'a [DiagramNode]>) -> Self {
        Self { doc, slide, style, colors, nodes }
    }

    /// Keys the layout by its style, colours, outline and every drawn node field.
    pub(crate) fn key(&self, kind: &str, outline: bool) -> u64 {
        let mut hash = DefaultHasher::new();
        (kind, self.style, self.colors, outline).hash(&mut hash);
        if outline {
            self.nodes.is_some().hash(&mut hash);
            if let Some(nodes) = self.nodes {
                nodes.len().hash(&mut hash);
                for node in nodes {
                    (&node.text, node.level, node.picture, node.assistant, &node.title).hash(&mut hash);
                }
            }
        }
        hash.finish()
    }
}
