//! Animation Pane schedule rows and committed timing edits. Times come from
//! [`deckcraft_anim::Timeline`], the same schedule the slide show plays.

use deckcraft_anim::{EffectTiming, Sequence};

/// The timing slider's step in milliseconds.
pub const SNAP_MS: u32 = 50;
/// Shortest duration a drag can produce (milliseconds).
pub const MIN_DURATION_MS: u32 = 50;
/// Upper bound for delay and duration, matching `animation.timing`'s clamp.
pub const MAX_MS: u32 = 600_000;

/// One effect row of the timeline (first paragraph of a by-paragraph build).
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    /// Index into `slide.animations`.
    pub anim: usize,
    /// Click step in the main sequence, or `None` for a triggered sequence.
    pub step: Option<usize>,
    /// Start within the step, delay included (seconds).
    pub start: f64,
    /// Start to end, all repeats included (seconds).
    pub span: f64,
}

/// One bar per animation, in `slide.animations` order; animations without timing get `None`.
pub fn bars(count: usize, effects: &[EffectTiming]) -> Vec<Option<Bar>> {
    let mut out: Vec<Option<Bar>> = vec![None; count];
    for e in effects {
        let Some(slot) = out.get_mut(e.anim) else { continue };
        if slot.is_some() {
            continue;
        }
        let start = if e.start.is_finite() { e.start.max(0.0) } else { 0.0 };
        let span = if e.span.is_finite() { e.span.max(0.0) } else { 0.0 };
        let step = match e.sequence {
            Sequence::Main => Some(e.step),
            Sequence::Trigger(_) => None,
        };
        *slot = Some(Bar { anim: e.anim, step, start, span });
    }
    out
}

/// Seconds the ruler must show: the longest bar end, at least one second, rounded up.
pub fn ruler_seconds(bars: &[Option<Bar>]) -> u32 {
    let end = bars.iter().flatten().map(|b| b.start + b.span).fold(1.0_f64, f64::max);
    let s = end.ceil().min(f64::from(MAX_MS / 1000));
    if s.is_finite() && s >= 1.0 { s as u32 } else { 1 }
}

/// The timing field changed by a committed span edit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Retime {
    /// Delay before the effect, in milliseconds.
    Delay(u32),
    /// Duration of one iteration, in milliseconds.
    Duration(u32),
}

/// Maps a committed displayed span to one animation timing edit.
///
/// Moving the whole span changes delay relative to its scheduled start. Moving only its end
/// changes one iteration's duration, preserving repeats and auto-reverse. An unchanged span,
/// including a click without a drag, produces no edit.
pub fn timing_of(bar: &Bar, anim: &deckcraft_model::Animation, new: (f64, f64)) -> Option<Retime> {
    if !new.0.is_finite() || !new.1.is_finite() || new == (bar.start, bar.start + bar.span) {
        return None;
    }
    let delta = new.0 - bar.start;
    if delta.abs() > f64::from(SNAP_MS) / 2000.0 {
        let delay = (f64::from(anim.delay_ms) + (delta * 1000.0).round()).clamp(0.0, f64::from(MAX_MS)) as u32;
        (delay != anim.delay_ms).then_some(Retime::Delay(delay))
    } else {
        let iter_secs = f64::from(anim.duration_ms) / 1000.0;
        let factor = if iter_secs > 0.0 && bar.span > 0.0 { bar.span / iter_secs } else { 1.0 };
        let duration = ((new.1 - new.0) / factor * 1000.0).round().clamp(f64::from(MIN_DURATION_MS), f64::from(MAX_MS)) as u32;
        (duration != anim.duration_ms).then_some(Retime::Duration(duration))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcraft_model::{AnimClass, ShapeId};

    fn eff(anim: usize, step: usize, start: f64, span: f64) -> EffectTiming {
        EffectTiming {
            anim,
            shape: ShapeId(1),
            paragraph: None,
            sequence: Sequence::Main,
            step,
            start,
            duration: span,
            iterations: 1.0,
            until_next_click: false,
            auto_reverse: false,
            rewind: false,
            span,
            class: AnimClass::Entrance,
        }
    }

    #[test]
    fn first_paragraph_wins_and_missing_are_none() {
        let b = bars(3, &[eff(0, 0, 0.0, 0.5), eff(0, 0, 0.5, 0.5), eff(2, 1, f64::NAN, -1.0), eff(9, 0, 0.0, 1.0)]);
        assert_eq!(b[0], Some(Bar { anim: 0, step: Some(0), start: 0.0, span: 0.5 }));
        assert_eq!(b[1], None);
        assert_eq!(b[2], Some(Bar { anim: 2, step: Some(1), start: 0.0, span: 0.0 }));
    }

    #[test]
    fn drags_snap_and_clamp() {
        let anim = deckcraft_model::Animation { delay_ms: 500, duration_ms: 500, ..Default::default() };
        let bar = Bar { anim: 0, step: Some(0), start: 0.5, span: 0.5 };
        let end = bar.start + bar.span;
        assert_eq!(timing_of(&bar, &anim, (-1.0, -0.5)), Some(Retime::Delay(0)), "a span moved before the step starts with no delay");
        let Some(Retime::Delay(late)) = timing_of(&bar, &anim, (1.0e9, 1.0e9 + bar.span)) else { panic!("a moved span changes the delay") };
        assert!(late > anim.delay_ms && late <= MAX_MS, "{late}");
        let Some(Retime::Duration(short)) = timing_of(&bar, &anim, (bar.start, bar.start + 0.001)) else {
            panic!("a moved end changes the duration")
        };
        assert!(short < anim.duration_ms && short >= MIN_DURATION_MS, "{short}");
        let Some(Retime::Duration(long)) = timing_of(&bar, &anim, (bar.start, 1.0e9)) else { panic!("a moved end changes the duration") };
        assert!(long > anim.duration_ms && long <= MAX_MS, "{long}");
        assert_eq!(timing_of(&bar, &anim, (bar.start, end)), None, "an unchanged span is no edit");
        assert_eq!(timing_of(&bar, &anim, (f64::NAN, end)), None);
        assert_eq!(timing_of(&bar, &anim, (bar.start, f64::INFINITY)), None);
    }
}
