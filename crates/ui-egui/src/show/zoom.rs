use super::presenter::{NOTES_MAX, NOTES_MIN};
use super::{Blank, Presentation, Rect, Show, ShowZoomInputs, json, view_zoom};

impl Show {
    /// The label reflects whether a zoom is active or awaiting its placement click.
    pub(super) fn zoom_label(&self) -> &'static str {
        if self.zoomed {
            "Zoom on"
        } else if self.zoom_arm {
            "Zoom…"
        } else {
            "Zoom"
        }
    }

    /// Open only the grid of the window that received the command.
    pub(super) fn open_grid(&mut self, presenter: bool) {
        if presenter {
            self.presenter_grid = true;
        } else {
            self.grid = true;
        }
    }

    /// Arm click placement, or restore the whole slide with this pass's fitted scheme.
    pub(super) fn zoom_key(&mut self, inputs: &ShowZoomInputs<'_>) {
        if self.zoomed || self.zoom_arm {
            self.dismiss_zoom(inputs);
        } else {
            self.zoom_arm = true;
            self.pen = false;
        }
    }

    /// Close the help overlay or this window's grid before backing out of an active or armed zoom.
    pub(crate) fn back_out(&mut self, presenter: bool, inputs: &ShowZoomInputs<'_>) -> bool {
        if !presenter && self.help_open {
            self.help_open = false;
        } else if presenter && self.presenter_grid {
            self.presenter_grid = false;
        } else if !presenter && self.grid {
            self.grid = false;
        } else if self.zoomed || self.zoom_arm {
            self.dismiss_zoom(inputs);
        } else {
            return false;
        }
        true
    }

    /// Return to the slide's zero-margin fit using the current canvas inputs.
    pub(crate) fn dismiss_zoom(&mut self, inputs: &ShowZoomInputs<'_>) {
        view_zoom::fit_up_to(&mut self.view, inputs.size, inputs.pixels_per_point, inputs.scheme.max_device(), 0.0, inputs.scheme);
        self.zoomed = false;
        self.zoom_arm = false;
    }

    /// The stable control-protocol name of the audience's blank colour.
    pub fn blank_name(&self) -> Option<&'static str> {
        match self.blank {
            Some(Blank::Black) => Some("black"),
            Some(Blank::White) => Some("white"),
            None => None,
        }
    }

    /// Append a decimal digit without growing an unbounded number buffer.
    pub(super) fn push_slide_number(&mut self, digit: char, now: f64) {
        if !digit.is_ascii_digit() || self.goto.len() >= GOTO_DIGITS {
            return;
        }
        self.goto.push(digit);
        self.goto_at = if now.is_finite() { now } else { 0.0 };
    }

    /// Convert the consumed one-based number to an index; zero is not a slide.
    pub(super) fn take_goto(&mut self) -> Option<usize> {
        let raw = std::mem::take(&mut self.goto);
        raw.parse::<usize>().ok().and_then(|n| n.checked_sub(1))
    }

    /// Drop an unfinished number after its last digit has timed out.
    pub(super) fn expire_goto(&mut self, now: f64) {
        if !self.goto.is_empty() && now.is_finite() && self.goto_at.is_finite() && now - self.goto_at > GOTO_HOLD {
            self.goto.clear();
        }
    }

    /// Clear typed text before Escape backs out of a mode or ends the show.
    pub(super) fn clear_goto(&mut self) -> bool {
        let had_text = !self.goto.is_empty();
        self.goto.clear();
        had_text
    }

    /// Keep speaker-note text within the presenter's supported range.
    pub(super) fn nudge_notes(&mut self, delta: f32) {
        let next = self.notes_px + delta;
        if next.is_finite() {
            self.notes_px = next.clamp(NOTES_MIN, NOTES_MAX);
        }
    }

    /// Snapshot the show for automation, laying out an open grid from this request's room.
    pub fn showing_value(&self, ctx: &egui::Context, n_slides: usize, aspect: f32, full: Rect, now: f64) -> serde_json::Value {
        let mut value = json!({
            "slide": self.state.slide,
            "step": self.state.step,
            "ended": self.ended,
            "grid": self.grid,
            "zoomArm": self.zoom_arm,
            "blank": self.blank_name(),
            "zoom": self.zoom_window().map(|window| json!({
                "x": window.center().x,
                "y": window.center().y,
                "scale": self.view.zoom,
            })),
            "presenterPaused": self.timer.paused(),
            "presenterSecs": self.timer.elapsed(now),
            "notesPx": self.notes_px,
            "custom": self.state.custom_name(),
            "goto": if self.goto.is_empty() { None } else { Some(self.goto.clone()) },
        });
        if self.grid {
            let slides = grid_indices(n_slides);
            let cells = super::grid::cells(ctx, &craft::ui::runtime::env::Env::of_root(ctx), full, n_slides, aspect);
            value["cells"] = serde_json::Value::Array(
                slides.iter().zip(cells).map(|(i, rect)| json!({"slide": i, "x": rect.center().x, "y": rect.center().y})).collect(),
            );
        }
        value
    }
}

/// How long an unfinished slide number remains visible.
pub(super) const GOTO_HOLD: f64 = 3.0;

/// Maximum number of decimal digits in a typed slide number.
pub(super) const GOTO_DIGITS: usize = 4;

/// Click magnification relative to the current fitted zoom.
pub(super) const ZOOM_SCALE: f64 = 2.0;

/// Maximum number of slides offered by the overview grid.
pub(crate) const GRID_CAP: usize = 48;

/// The slide aspect used by previews and the overview grid.
pub(super) fn slide_aspect(doc: &Presentation) -> f32 {
    let aspect = doc.slide_size.width as f32 / doc.slide_size.height.max(1.0) as f32;
    if aspect.is_finite() && aspect > 0.05 { aspect } else { 16.0 / 9.0 }
}

/// Toggle the requested fixed audience colour.
pub(super) fn toggle_blank(show: &mut Show, blank: Blank) {
    show.blank = if show.blank == Some(blank) { None } else { Some(blank) };
}

/// The row-major slide indices corresponding to the grid's capped layout.
pub(super) fn grid_indices(total: usize) -> Vec<usize> {
    (0..total.min(GRID_CAP)).collect()
}
