use super::presenter::NOTES_STEP;
use super::zoom::toggle_blank;
use super::{Blank, MicSlot, Show, ShowZoomInputs, before_slide_change_with};
use deckcraft_model::Presentation;
use std::sync::Arc;

/// The show window a command targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShowWindow {
    /// The audience's canvas and grid.
    Audience,
    /// The presenter's independent grid.
    Presenter,
}

/// Commands resolved by each live show scope, including the presenter popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, craft::ui::contract::CommandSet)]
#[command(prefix = "show", scope = "show")]
pub(crate) enum ShowCommands {
    /// Finish a step, start the next one, advance, or exit the end screen.
    #[command(label = "Next", default = "Right", default = "Down", default = "Space", default = "PageDown", default = "N")]
    Next,
    /// Return to the previous step or slide.
    #[command(label = "Previous", default = "Left", default = "Up", default = "PageUp", default = "P")]
    Previous,
    /// Visit the first slide in the show's range.
    #[command(label = "First slide", default = "Home")]
    First,
    /// Visit the last slide in the show's range.
    #[command(label = "Last slide", default = "End")]
    Last,
    /// Consume a slide number, or advance when none was typed. Plain Enter is the window's, not a shortcut: the page
    /// runs this for the Enter that no component took, the focused canvas's included.
    #[command(label = "Go to typed slide")]
    GoToTyped,
    /// Erase a digit, or go back when none was typed.
    #[command(label = "Erase typed digit", default = "Backspace")]
    EraseTyped,
    /// Clear typed text, close this window's grid, leave zoom, or end the show.
    #[command(label = "Cancel", default = "Escape")]
    Cancel,
    /// Close this window's grid, leave zoom, or end the show.
    #[command(label = "Back", default = "-")]
    Back,
    /// Toggle the ink pointer.
    #[command(label = "Pen", default = "Cmd+P")]
    Pen,
    /// Toggle the laser pointer.
    #[command(label = "Laser", default = "Cmd+L")]
    Laser,
    /// Use the ordinary pointer.
    #[command(label = "Arrow", default = "Cmd+A")]
    Arrow,
    /// Toggle a black audience screen.
    #[command(label = "Black screen", default = "B", default = ".")]
    Black,
    /// Toggle a white audience screen.
    #[command(label = "White screen", default = "W", default = ",")]
    White,
    /// Erase this slide's ink.
    #[command(label = "Erase ink", default = "E")]
    EraseInk,
    /// Open or close this window's slide grid.
    #[command(label = "All slides", default = "G")]
    Grid,
    /// Arm a zoom click or return to the whole slide.
    #[command(label = "Zoom", default = "Z")]
    Zoom,
    /// Pause or resume the presenter timer.
    #[command(label = "Pause or resume timer", default = "T")]
    Timer,
    /// Reset the presenter timer without changing its paused state.
    #[command(label = "Reset timer", default = "R")]
    TimerReset,
    /// Decrease speaker-note text size.
    #[command(label = "Smaller notes", default = "[")]
    NotesSmaller,
    /// Increase speaker-note text size.
    #[command(label = "Larger notes", default = "]")]
    NotesLarger,
    /// End the show from a control or automation request.
    #[command(label = "End show")]
    End,
    /// Type the digit zero.
    #[command(label = "Type 0", default = "0")]
    Digit0,
    /// Type the digit one.
    #[command(label = "Type 1", default = "1")]
    Digit1,
    /// Type the digit two.
    #[command(label = "Type 2", default = "2")]
    Digit2,
    /// Type the digit three.
    #[command(label = "Type 3", default = "3")]
    Digit3,
    /// Type the digit four.
    #[command(label = "Type 4", default = "4")]
    Digit4,
    /// Type the digit five.
    #[command(label = "Type 5", default = "5")]
    Digit5,
    /// Type the digit six.
    #[command(label = "Type 6", default = "6")]
    Digit6,
    /// Type the digit seven.
    #[command(label = "Type 7", default = "7")]
    Digit7,
    /// Type the digit eight.
    #[command(label = "Type 8", default = "8")]
    Digit8,
    /// Type the digit nine.
    #[command(label = "Type 9", default = "9")]
    Digit9,
}

impl ShowCommands {
    /// Whether the command still works in a window while its slide grid is open: the grid covers the slide, not the
    /// timer, and a presenter's grid leaves the audience's screen in view.
    pub(crate) fn works_over_grid(self, window: ShowWindow) -> bool {
        use ShowCommands::*;
        match self {
            Grid | Cancel | Back | Timer | TimerReset | End => true,
            Black | White => window == ShowWindow::Presenter,
            _ => false,
        }
    }
}

/// Run one command in its target window and apply its navigation action before returning.
pub(crate) fn run_command(
    show: &mut Show,
    doc: &Arc<Presentation>,
    now: f64,
    command: ShowCommands,
    window: ShowWindow,
    zoom: &ShowZoomInputs<'_>,
) -> bool {
    run_command_inner(show, doc, now, command, window, zoom, None)
}

pub(crate) fn run_command_with_mic(
    show: &mut Show,
    doc: &Arc<Presentation>,
    now: f64,
    command: ShowCommands,
    window: ShowWindow,
    zoom: &ShowZoomInputs<'_>,
    mic: &mut MicSlot,
) -> bool {
    run_command_inner(show, doc, now, command, window, zoom, Some(mic))
}

fn run_command_inner(
    show: &mut Show,
    doc: &Arc<Presentation>,
    now: f64,
    command: ShowCommands,
    window: ShowWindow,
    zoom: &ShowZoomInputs<'_>,
    mut mic: Option<&mut MicSlot>,
) -> bool {
    use ShowCommands::*;
    let from = show.state.slide;
    let presenter = window == ShowWindow::Presenter;
    let grid = if presenter { show.presenter_grid } else { show.grid };
    if grid && !command.works_over_grid(window) {
        return true;
    }
    let digit = match command {
        Digit0 => Some('0'),
        Digit1 => Some('1'),
        Digit2 => Some('2'),
        Digit3 => Some('3'),
        Digit4 => Some('4'),
        Digit5 => Some('5'),
        Digit6 => Some('6'),
        Digit7 => Some('7'),
        Digit8 => Some('8'),
        Digit9 => Some('9'),
        _ => None,
    };
    if let Some(digit) = digit {
        type_digit(show, digit, now);
        return true;
    }
    let mut keep = true;
    let action = match command {
        Next => {
            if show.ended {
                keep = false;
                None
            } else if show.finish_transition(now) {
                // While the slide's transition plays, Next only finishes it (#2084).
                None
            } else {
                Some(show.state.next(doc))
            }
        }
        GoToTyped => {
            if !show.goto.is_empty() {
                show.take_goto().filter(|i| *i < doc.slides.len()).map(|i| show.state.goto(doc, i))
            } else {
                return run_command_inner(show, doc, now, Next, window, zoom, mic.as_deref_mut());
            }
        }
        EraseTyped if !show.goto.is_empty() => {
            show.goto.pop();
            None
        }
        Previous | EraseTyped => {
            show.ended = false;
            Some(show.state.prev(doc))
        }
        Cancel | Back => {
            let cleared = command == Cancel && show.clear_goto();
            if !cleared && !show.back_out(presenter, zoom) {
                keep = false;
            }
            None
        }
        First => show.state.first_index(doc).map(|i| show.state.goto(doc, i)),
        Last => show.state.last_index(doc).map(|i| show.state.goto(doc, i)),
        Pen => {
            show.set_pen(!show.pen);
            None
        }
        Laser => {
            show.set_laser(!show.laser);
            None
        }
        Arrow => {
            show.arrow();
            None
        }
        Black | White => {
            toggle_blank(show, if command == Black { Blank::Black } else { Blank::White });
            None
        }
        EraseInk => {
            show.strokes.clear();
            show.ink_strokes.clear();
            show.ink_active = None;
            let slide = show.state.slide;
            let before = show.recorded.len();
            show.recorded.retain(|(recorded, ..)| *recorded != slide);
            if show.recorded.len() != before {
                show.capture_changed();
            }
            None
        }
        Grid => {
            if grid {
                if presenter {
                    show.presenter_grid = false;
                } else {
                    show.grid = false;
                }
            } else {
                show.open_grid(presenter);
            }
            None
        }
        Zoom => {
            show.zoom_key(zoom);
            None
        }
        Timer => {
            show.timer.toggle(now);
            None
        }
        TimerReset => {
            show.timer.reset(now);
            None
        }
        NotesSmaller | NotesLarger => {
            show.nudge_notes(if command == NotesSmaller { -NOTES_STEP } else { NOTES_STEP });
            None
        }
        End => {
            keep = false;
            None
        }
        Digit0 | Digit1 | Digit2 | Digit3 | Digit4 | Digit5 | Digit6 | Digit7 | Digit8 | Digit9 => None,
    };
    if let Some(action) = action {
        let mut empty_mic: MicSlot = None;
        let mic_ref: &mut MicSlot = match mic {
            Some(slot) => slot,
            None => &mut empty_mic,
        };
        before_slide_change_with(mic_ref, show, doc, now, &action, Some(from));
        keep &= show.apply_with_source(action, doc, now, Some(from));
    }
    keep
}

/// Add one digit through the show's bounded slide-number buffer.
pub(crate) fn type_digit(show: &mut Show, digit: char, now: f64) {
    show.push_slide_number(digit, now);
}
