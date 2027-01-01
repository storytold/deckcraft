use craft::behavior::kurbo::{Point, Rect, Vec2};
use craft::behavior::{Axis, EditEvent};
use craft::theme::Rgba;
use craft::ui::canvas::{CanvasSpace, Guide, GuideKey, GuideLine};
use craft::ui::canvas_controls::{CanvasGrid, GridCrowding, GuideReadout, Guides};
use craft::ui::contract::{Bind, Show as _};
use craft::ui::style::DataColor;
use deckcraft_engine::ToolKind;
use deckcraft_model::DrawGuide;
use serde_json::json;

use crate::SlideApp;

/// The drawing guides' ink: one see-through mid grey in every theme, so a guide reads on any slide.
const GUIDE_INK: Rgba = Rgba([120, 120, 120, 170]);

/// The grid's ink: a faint black in every theme, light over the slide's text and pictures.
const GRID_INK: Rgba = Rgba([0, 0, 0, 40]);

/// Selected guide indices and the document guide list they identify; never saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GuideSelection {
    /// The document whose guides are selected.
    pub(crate) uid: Option<u64>,
    /// Indices passed to the control and updated from its selection output.
    pub(crate) guides: Vec<usize>,
    represented: Vec<DrawGuide>,
}

/// Shows the document grid within the slide's bounds: a line every grid spacing at any zoom, a faint wash zoomed out.
pub(crate) fn show_grid(app: &mut SlideApp, ui: &mut egui::Ui, space: &CanvasSpace) {
    if !app.ui.gridlines {
        return;
    }
    let Some(st) = app.session.active() else { return };
    let size = st.doc.slide_size;
    let spacing = app.session.prefs.grid_spacing;
    let [r, g, b, a] = GRID_INK.0;
    #[expect(clippy::disallowed_methods, reason = "the grid is drawn on the slide in its own fixed ink, as document content")]
    let _ = CanvasGrid::new(tl!("Grid"))
        .spacing(Vec2::new(spacing, spacing))
        .origin(Point::ZERO)
        .bounds(Rect::new(0.0, 0.0, size.width, size.height))
        .color(DataColor::new(egui::Color32::from_rgba_unmultiplied(r, g, b, a)))
        .crowding(GridCrowding::Dense)
        .show_at(ui, space.view.rect);
}

/// Shows guides keyed by their engine indices and commits the control's edits through commands.
pub(crate) fn show_guides(app: &mut SlideApp, ui: &mut egui::Ui, space: &CanvasSpace, canvas: egui::Id) {
    app.session.tool.guides_visible = app.ui.guides;
    let Some(st) = app.session.active() else {
        app.guide_selection = GuideSelection::default();
        return;
    };
    let (uid, original, size) = (st.uid, st.doc.guides.clone(), st.doc.slide_size);
    let interactive = app.ui.guides && matches!(app.session.tool.kind, ToolKind::Select);
    let selection = &mut app.guide_selection;
    if selection.uid != Some(uid) || selection.represented != original || !interactive {
        selection.guides.clear();
    }
    selection.uid = Some(uid);
    selection.represented.clone_from(&original);
    if !app.ui.guides {
        return;
    }
    let selected: Vec<_> = selection.guides.iter().map(|&index| GuideKey::new(index as u64)).collect();
    let guides: Vec<_> = original
        .iter()
        .enumerate()
        .map(|(index, guide)| {
            let mut value = Guide::new(GuideKey::new(index as u64), if guide.vertical { Axis::Y } else { Axis::X }, guide.pos);
            value.line = GuideLine::Dashed;
            value.color = Some(GUIDE_INK);
            value.span = Some((0.0, if guide.vertical { size.height } else { size.width }));
            value
        })
        .collect();
    let output = Guides::new(tl!("Guides"), canvas, Bind::given(guides))
        .interactive(interactive)
        .selected_guides(&selected)
        .bounds(Rect::new(0.0, 0.0, size.width, size.height))
        .readout(GuideReadout::FromCentre)
        .show_at(ui, space.view.rect);
    let mut selected = output
        .select
        .map_or_else(|| app.guide_selection.guides.clone(), |key| key.and_then(|key| usize::try_from(key.get()).ok()).into_iter().collect());
    for event in &output.edit.events {
        if let EditEvent::Commit { after, .. } | EditEvent::Set { after, .. } = event {
            let round = app.session.prefs.snap_to_grid && !craft::ui::runtime::pointer::frame(ui.ctx()).pick_mods.alt;
            match commit_guides(app, &original, after, round) {
                Ok(keys) => {
                    selected = selected.into_iter().filter_map(|index| keys.iter().position(|key| key.get() == index as u64)).collect();
                    app.guide_selection.represented = app.session.active().map(|st| st.doc.guides.clone()).unwrap_or_default();
                }
                Err(error) => {
                    app.set_status(error);
                    return;
                }
            }
        }
    }
    if interactive {
        app.guide_selection.guides = selected;
    }
}

fn commit_guides(app: &mut SlideApp, before: &[DrawGuide], after: &[Guide], round: bool) -> Result<Vec<GuideKey>, String> {
    let guides: Vec<_> = after
        .iter()
        .map(|guide| {
            let original = usize::try_from(guide.key.get()).ok().and_then(|index| before.get(index));
            // A click or an unmoved member of a group keeps its fractional position.
            let moved = original.is_none_or(|old| old.pos != guide.position);
            DrawGuide { vertical: guide.along == Axis::Y, pos: if round && moved { guide.position.round() } else { guide.position } }
        })
        .collect();
    if guides != before {
        app.run("guide.set", json!({"guides": guides}))?;
    }
    // Keys identify the input vector; surviving selections must follow the committed order.
    Ok(after.iter().map(|guide| guide.key).collect())
}
