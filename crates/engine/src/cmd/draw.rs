//! Draw ▸ Stencils: the ruler, a view aid on the canvas (never saved in the presentation).
//!
//! The geometry that snaps ink and dragged objects lives in [`crate::ruler`]; this module holds
//! the commands that show, hide and place the ruler so the UI, the control channel and MCP all
//! change it the same way.

use serde_json::{Value, json};

use super::{CommandSpec, always, bad, bool_param, cmd};
use crate::ruler::{self, RulerState};
use crate::{Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query
            "draw.ruler",
            "Ruler",
            ["Draw", "Stencils"],
            None,
            "{} toggles; or {on?: bool, x?: pt, y?: pt, angle?: deg} → {visible, x, y, angle}. The first time it shows it is centred on the page; the angle wraps into 0..360 and the position stays on the slide's neighbourhood",
            always,
            ruler
        ),
        cmd!(
            query "draw.rulerState",
            "Ruler State",
            [],
            None,
            "{} → {visible, x, y, angle, length, snap, manipulate}",
            always,
            state
        ),
    ]
}

/// A finite number from the parameters; a value present but not a finite number is an error, so a
/// bad client call is told rather than silently ignored.
fn num(p: &Value, key: &str) -> Result<Option<f64>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_f64().filter(|v| v.is_finite()).map(Some).ok_or_else(|| bad("draw.ruler", format!("`{key}` is not a finite number: {v}"))),
    }
}

/// Show, hide or place the ruler; the state is clamped and wrapped after every change.
fn ruler(s: &mut Session, p: &Value) -> Result<Value> {
    // Omitted or `{}` parameters are the ribbon button: toggle, like PowerPoint's Ruler button.
    let empty = match p {
        Value::Null => true,
        Value::Object(o) => o.is_empty(),
        _ => return Err(bad("draw.ruler", "the parameters must be an object")),
    };
    let mut st = s.view.ruler;
    let (x, y, angle) = (num(p, "x")?, num(p, "y")?, num(p, "angle")?);
    let on = match p.get("on") {
        None | Some(Value::Null) => None,
        Some(_) => Some(bool_param(p, "on").ok_or_else(|| bad("draw.ruler", "`on` is not true or false"))?),
    };
    if let Some(v) = on {
        st.visible = v;
    }
    if empty {
        st.visible = !st.visible;
    }
    if let Some(v) = x {
        st.x = v;
    }
    if let Some(v) = y {
        st.y = v;
    }
    if let Some(v) = angle {
        st.angle = v;
    }
    // An explicit position is a placement even while hidden or before any page exists: a later
    // show must not replace it with the page centre.
    if x.is_some() {
        st.placed_x = true;
    }
    if y.is_some() {
        st.placed_y = true;
    }
    s.view.ruler = st.sanitized();
    // The first show with a page centres the axes that were never placed. Without a page there is
    // no centre to take, so it stays unplaced until a page exists (see `complete_placement`).
    complete_placement(s);
    Ok(state_json(&s.view.ruler))
}

/// Centre the axes the first show has not placed yet, once a page exists. A ruler shown before
/// any deck was open completes its placement here when the first document is added.
pub(crate) fn complete_placement(s: &mut Session) {
    if !s.view.ruler.visible || s.view.ruler.placed {
        return;
    }
    let Some(d) = s.active() else { return };
    let page = crate::page_size(d);
    let st = &mut s.view.ruler;
    if !st.placed_x {
        st.x = page.width / 2.0;
    }
    if !st.placed_y {
        st.y = page.height / 2.0;
    }
    st.placed = true;
    *st = st.sanitized();
}

/// The ruler's current state, for the UI and control channel.
fn state(s: &mut Session, _p: &Value) -> Result<Value> {
    Ok(state_json(&s.view.ruler))
}

/// The ruler's state as the commands return it, with its fixed geometry for clients.
fn state_json(r: &RulerState) -> Value {
    json!({
        "visible": r.visible,
        "x": r.x,
        "y": r.y,
        "angle": r.angle,
        "manipulate": r.manipulate,
        "length": ruler::LENGTH,
        "snap": ruler::SNAP,
    })
}

#[cfg(test)]
#[path = "draw_tests.rs"]
mod draw_tests;
