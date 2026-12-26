//! Keyframed effects: values between keyframes, the way a motion timeline plays them.

use deckcraft_model::anim::{KeyEase, Keyframe};

use crate::AnimState;

fn finite(v: f64, d: f64) -> f64 {
    if v.is_finite() { v } else { d }
}

/// Shape of the progress between two keyframes when the first one eases with `e`.
fn shaped(e: KeyEase, f: f64) -> f64 {
    let f = crate::clampf(f, 0.0, 1.0, 0.0);
    match e {
        KeyEase::Linear => f,
        KeyEase::EaseIn => f * f * f,
        KeyEase::EaseOut => 1.0 - (1.0 - f).powi(3),
        KeyEase::EaseInOut => f * f * (3.0 - 2.0 * f),
        KeyEase::Hold => 0.0,
    }
}

fn state_of(k: &Keyframe) -> AnimState {
    AnimState {
        offset_x: finite(k.x, 0.0),
        offset_y: finite(k.y, 0.0),
        scale_x: finite(k.scale_x, 1.0),
        scale_y: finite(k.scale_y, 1.0),
        rotate: finite(k.rotate, 0.0),
        opacity: finite(k.opacity, 1.0),
        ..Default::default()
    }
}

/// The shape's state `t_ms` after a keyframed effect starts: the first keyframe's values before
/// it, the last one's after it, and in between the two around `t_ms` mixed by the first one's
/// easing. Keys must be sorted by time; no keys is the shape at rest.
pub fn keyframe_state(keys: &[Keyframe], t_ms: f64) -> AnimState {
    let t = finite(t_ms, 0.0);
    let (Some(first), Some(last)) = (keys.first(), keys.last()) else { return AnimState::default() };
    if t <= f64::from(first.at_ms) {
        return state_of(first).sanitized();
    }
    if t >= f64::from(last.at_ms) {
        return state_of(last).sanitized();
    }
    let i = keys.partition_point(|k| f64::from(k.at_ms) <= t).saturating_sub(1);
    let (Some(a), Some(b)) = (keys.get(i), keys.get(i + 1)) else { return state_of(last).sanitized() };
    let span = f64::from(b.at_ms) - f64::from(a.at_ms);
    let f = if span > 0.0 { shaped(a.ease, (t - f64::from(a.at_ms)) / span) } else { 1.0 };
    let (sa, sb) = (state_of(a), state_of(b));
    let mix = |x: f64, y: f64| x + (y - x) * f;
    AnimState {
        offset_x: mix(sa.offset_x, sb.offset_x),
        offset_y: mix(sa.offset_y, sb.offset_y),
        scale_x: mix(sa.scale_x, sb.scale_x),
        scale_y: mix(sa.scale_y, sb.scale_y),
        rotate: mix(sa.rotate, sb.rotate),
        opacity: mix(sa.opacity, sb.opacity),
        ..Default::default()
    }
    .sanitized()
}

/// Where a keyframed effect moves the shape: offsets in points from its rest position, sampled
/// `per_segment` times between each pair of keyframes so eased segments show their spacing.
pub fn keyframe_track(keys: &[Keyframe], per_segment: usize) -> Vec<(f64, f64)> {
    let n = per_segment.clamp(1, 256);
    let mut out = Vec::new();
    for w in keys.windows(2) {
        let (Some(a), Some(b)) = (w.first(), w.get(1)) else { continue };
        let (t0, t1) = (f64::from(a.at_ms), f64::from(b.at_ms));
        for s in 0..n {
            let st = keyframe_state(keys, t0 + (t1 - t0) * (s as f64 / n as f64));
            out.push((st.offset_x, st.offset_y));
        }
    }
    if let Some(k) = keys.last() {
        let st = state_of(k).sanitized();
        out.push((st.offset_x, st.offset_y));
    }
    out
}
