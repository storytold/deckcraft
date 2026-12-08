//! The wheel in presenter view turns the page, by the audience window's rule: a mouse wheel turns one page a notch, a
//! trackpad swipe one page, down or right to the next slide and up or left to the previous one. Notes long enough to
//! scroll keep the wheel to scroll them, and the All slides grid scrolls itself.

use crate::presenter::Command;
use crate::show::commands::ShowCommands;
use craft::ui::runtime::commands::CommandSet as _;
use egui::{Rect, Ui};

/// The scroll a trackpad swipe needs to turn the page, and a mouse wheel's line, in points: the audience window's notch.
fn notch() -> f32 {
    craft::ui::canvas::NavigationOptions::default().wheel_line
}

/// A trackpad swipe turns the page once; after this long without movement the next swipe can turn it again.
const SWIPE_QUIET: f64 = 0.25;

/// Most pages one pass's wheel turns, however fast the wheel spins.
const MAX_TURNS: u32 = 8;

/// A presenter window's swipe so far, when it last moved and whether it turned the page, and where its notes scroll.
#[derive(Clone, Copy, Default)]
struct Memory {
    swipe: f32,
    swipe_at: f64,
    turned: bool,
    /// Lines a high-resolution wheel sent short of a whole one, kept for the next notch (as the audience window does).
    lines: f32,
    notes: Option<Rect>,
}

fn id(ui: &Ui) -> egui::Id {
    egui::Id::unique(("presenter-page-wheel", ui.ctx().viewport_id()))
}

/// Records where this window's notes scroll this pass (`None` when they fit), so the wheel over them scrolls them.
pub(crate) fn notes_scroll(ui: &Ui, notes: Option<Rect>) {
    let id = id(ui);
    ui.ctx().data_mut(|data| data.get_temp_mut_or_default::<Memory>(id).notes = notes);
}

/// Turns the page for this pass's wheel over `area`, outside notes that scroll.
pub(crate) fn turn_pages(ui: &mut Ui, area: Rect, out: &mut Vec<Command>) {
    let id = id(ui);
    let ctx = ui.ctx().clone();
    let mut memory: Memory = ctx.data(|data| data.get_temp(id)).unwrap_or_default();
    let (over, now) = ui.input(|input| {
        let over = input.pointer.hover_pos().is_some_and(|at| area.contains(at) && !memory.notes.is_some_and(|notes| notes.contains(at)));
        (over, input.time)
    });
    if !over {
        return;
    }
    let mut turns: i32 = 0;
    ui.input_mut(|input| {
        input.events.retain(|event| {
            let egui::Event::MouseWheel { unit, delta, modifiers, .. } = event else { return true };
            // Ctrl or Cmd with the wheel is a zoom, not a page turn.
            if modifiers.ctrl || modifiers.command {
                return true;
            }
            let along = if delta.x.abs() > delta.y.abs() { delta.x } else { delta.y };
            if !along.is_finite() || along == 0.0 {
                return false;
            }
            match unit {
                egui::MouseWheelUnit::Line => {
                    if memory.lines * along < 0.0 {
                        memory.lines = 0.0;
                    }
                    memory.lines += along;
                    // The small slack keeps sums such as 10 × 0.1 from falling just short of a line.
                    let whole = (memory.lines.abs() + 1e-4).floor();
                    memory.lines -= whole.copysign(memory.lines);
                    turns += whole.copysign(along) as i32;
                }
                _ => {
                    if now - memory.swipe_at > SWIPE_QUIET {
                        memory.swipe = 0.0;
                        memory.turned = false;
                    }
                    memory.swipe += along;
                    memory.swipe_at = now;
                    if !memory.turned && memory.swipe.abs() >= notch() {
                        memory.turned = true;
                        turns += if memory.swipe < 0.0 { -1 } else { 1 };
                    }
                }
            }
            false
        });
        input.smooth_scroll_delta = egui::Vec2::ZERO;
    });
    // A negative scroll moves down the deck, to the next slide.
    let command = if turns < 0 { ShowCommands::Next } else { ShowCommands::Previous };
    for _ in 0..turns.unsigned_abs().min(MAX_TURNS) {
        out.push(Command::Run { command: command.id().to_owned() });
    }
    ctx.data_mut(|data| data.insert_temp(id, memory));
}
