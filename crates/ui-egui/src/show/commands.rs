/// The show window a command targets.
#[allow(dead_code)] // P3(show-w4): ss.A2
pub(crate) enum ShowWindow {
    Audience,
    Presenter,
}

/// The commands shared by audience and presenter windows.
#[allow(dead_code)] // P3(show-w4): ss.A1
#[derive(Clone, Copy, Debug, PartialEq, Eq, craft::ui::contract::CommandSet)]
#[command(prefix = "show", scope = "show")]
pub(crate) enum ShowCommands {
    #[command(label = "Next")]
    Next,
    #[command(label = "Previous")]
    Previous,
    #[command(label = "First")]
    First,
    #[command(label = "Last")]
    Last,
    #[command(label = "GoToTyped")]
    GoToTyped,
    #[command(label = "EraseTyped")]
    EraseTyped,
    #[command(label = "Cancel")]
    Cancel,
    #[command(label = "Back")]
    Back,
    #[command(label = "Pen")]
    Pen,
    #[command(label = "Laser")]
    Laser,
    #[command(label = "Arrow")]
    Arrow,
    #[command(label = "Black")]
    Black,
    #[command(label = "White")]
    White,
    #[command(label = "EraseInk")]
    EraseInk,
    #[command(label = "Grid")]
    Grid,
    #[command(label = "Zoom")]
    Zoom,
    #[command(label = "Timer")]
    Timer,
    #[command(label = "TimerReset")]
    TimerReset,
    #[command(label = "NotesSmaller")]
    NotesSmaller,
    #[command(label = "NotesLarger")]
    NotesLarger,
    #[command(label = "End")]
    End,
    #[command(label = "Digit0")]
    Digit0,
    #[command(label = "Digit1")]
    Digit1,
    #[command(label = "Digit2")]
    Digit2,
    #[command(label = "Digit3")]
    Digit3,
    #[command(label = "Digit4")]
    Digit4,
    #[command(label = "Digit5")]
    Digit5,
    #[command(label = "Digit6")]
    Digit6,
    #[command(label = "Digit7")]
    Digit7,
    #[command(label = "Digit8")]
    Digit8,
    #[command(label = "Digit9")]
    Digit9,
}

/// Runs a show command for its window.
#[allow(dead_code)] // P3(show-w4): ss.A2
pub(crate) fn run_command(
    show: &mut super::Show,
    doc: &std::sync::Arc<deckcraft_model::Presentation>,
    now: f64,
    command: ShowCommands,
    window: ShowWindow,
    zoom: &super::ShowZoomInputs<'_>,
) -> bool {
    let _ = (show, doc, now, command, window, zoom);
    todo!("ss.A2")
}

/// Adds a typed slide number digit.
#[allow(dead_code)] // P3(show-w4): ss.A2
pub(crate) fn type_digit(show: &mut super::Show, digit: char, now: f64) {
    let _ = (show, digit, now);
    todo!("ss.A2")
}
