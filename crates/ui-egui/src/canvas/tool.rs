/// The engine pointer tool used by the editor canvas.
#[allow(dead_code)] // P3(canvas-w6): cv.A4
pub(crate) struct EngineTool<'a> {
    app: &'a mut crate::SlideApp,
}

/// Returns the engine resize cursor for a handle.
#[allow(dead_code)] // P3(canvas-w6): cv.A4
pub(crate) fn resize_cursor(session: &deckcraft_engine::Session, id: deckcraft_model::ShapeId, handle: u8) -> craft::behavior::CursorIcon {
    let _ = (session, id, handle);
    todo!("cv.A4")
}

use craft::ui::canvas::{CanvasTool, ToolAction, ToolContext, ToolPath, ToolPointer};
impl CanvasTool for EngineTool<'_> {
    fn press(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) -> ToolAction {
        let _ = (pointer, cx);
        todo!("cv.A4")
    }
    fn drag(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        let _ = (pointer, cx);
        todo!("cv.A4")
    }
    fn release(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        let _ = (pointer, cx);
        todo!("cv.A4")
    }
    fn cancel(&mut self, reason: craft::behavior::CancelReason, cx: &mut ToolContext<'_>) {
        let _ = (reason, cx);
        todo!("cv.A4")
    }
    fn paint(&self, draw: &craft::ui::primitives::Draw<'_>, cx: &ToolContext<'_>) {
        let _ = (draw, cx);
        todo!("cv.A4")
    }
    fn command_form(&self) -> ToolPath {
        todo!("cv.A4")
    }
}
