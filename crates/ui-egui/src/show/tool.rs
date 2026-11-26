/// The audience pointer tool and its output.
#[allow(dead_code)] // P3(show-w4): ss.A3
pub(crate) struct ShowTool<'a> {
    pub show: &'a mut super::Show,
    pub doc: &'a std::sync::Arc<deckcraft_model::Presentation>,
    pub under: Option<super::media::Under>,
    pub out: &'a mut Out,
}

/// The show tool actions and keep-show decision.
#[allow(dead_code)] // P3(show-w4): ss.A3
pub(crate) struct Out {
    pub keep: bool,
    pub actions: Vec<deckcraft_anim::ShowAction>,
}

use craft::ui::canvas::{CanvasTool, ToolAction, ToolContext, ToolPath, ToolPointer};
impl CanvasTool for ShowTool<'_> {
    fn press(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) -> ToolAction {
        let _ = (pointer, cx);
        todo!("ss.A3")
    }
    fn drag(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        let _ = (pointer, cx);
        todo!("ss.A3")
    }
    fn release(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        let _ = (pointer, cx);
        todo!("ss.A3")
    }
    fn cancel(&mut self, reason: craft::behavior::CancelReason, cx: &mut ToolContext<'_>) {
        let _ = (reason, cx);
        todo!("ss.A3")
    }
    fn paint(&self, draw: &craft::ui::primitives::Draw<'_>, cx: &ToolContext<'_>) {
        let _ = (draw, cx);
        todo!("ss.A3")
    }
    fn command_form(&self) -> ToolPath {
        todo!("ss.A3")
    }
}
