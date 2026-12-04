use craft::behavior::{Selection, SelectionChange, keyed};
use craft::ui::contract::{Bind, CollectionEvent, Props as _, SelectMode, ShowCollection as _};
use craft::ui::list::ThumbSize;
use craft::ui::runtime::env::Env;
use craft::ui::tile_grid::{CaptionPlace, Tile, TileGrid};

/// Shows preview tiles and returns only a change of the selected preset.
pub(crate) fn preset_grid<K: Clone + Eq + std::hash::Hash + Send + Sync + 'static>(
    ui: &mut egui::Ui,
    label: &str,
    presets: &[(K, craft::ui::runtime::env::Label)],
    current: Option<K>,
    aspect: craft::ui::list::ThumbAspect,
    paint: impl Fn(&craft::ui::primitives::ContentPainterCx<'_>, egui::Rect, &K),
) -> Option<K> {
    let env = Env::of(ui);
    let presets: Vec<_> = presets.iter().map(|(key, label)| (key.clone(), env.view().resolve(label))).collect();
    let selection = current.map(Selection::single).unwrap_or_default();
    let source = keyed(&presets, |(key, _)| key.clone()).with_text(|(_, label)| label.as_str().into());

    let out = TileGrid::new(label.to_owned())
        .natural_height(true)
        .caption(CaptionPlace::None)
        .select(SelectMode::Single)
        .natural_height(true)
        .thumb_size(ThumbSize::Small)
        .natural_height(true)
        .selection(Bind::given(selection))
        .show_items(ui, &source, &mut |key, item| {
            let label = presets[item.at].1.clone();
            let paint = &paint;
            let key = key.clone();
            Tile::new(label.clone()).tooltip(label).thumb(aspect, move |cx, rect| paint(cx, rect, &key))
        });

    out.response
        .events
        .into_iter()
        .filter_map(|event| match event {
            CollectionEvent::Selection { change: SelectionChange::Set(keys), .. } => keys.into_iter().next(),
            CollectionEvent::Selection { change: SelectionChange::Toggle(key), .. } => Some(key),
            CollectionEvent::Selection { change: SelectionChange::Clear, .. } => None,
            _ => None,
        })
        .next_back()
}
