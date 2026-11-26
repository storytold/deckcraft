/// Publishes checked command states for the ribbon.
#[allow(dead_code)] // P3(ribbon-w3): rb.A8
pub(crate) fn publish(app: &mut crate::SlideApp, states: &mut craft::ui::runtime::commands::CommandStates) {
    let _ = (app, states);
    todo!("rb.A8")
}

/// The command reference for a tool and its toggle behaviour.
#[allow(dead_code)] // P3(ribbon-w3): rb.A8
pub(crate) fn tool_ref(kind: &deckcraft_engine::ToolKind, toggle: bool) -> craft::ui::runtime::commands::CommandRef {
    let _ = (kind, toggle);
    todo!("rb.A8")
}

/// Returns the current format state for command publication.
#[allow(dead_code)] // P3(ribbon-w3): rb.A9
pub fn fmt_state(app: &mut crate::SlideApp) -> serde_json::Value {
    let _ = app;
    todo!("rb.A9")
}
