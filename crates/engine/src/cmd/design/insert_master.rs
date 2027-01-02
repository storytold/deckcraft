//! Insert an independent standard slide master.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::{Result, Session, Target, cmd::bad};

pub(super) fn enabled(s: &Session) -> std::result::Result<(), String> {
    if s.active().is_some_and(|st| matches!(st.selection.target, Target::Master { .. } | Target::Layout { .. })) {
        Ok(())
    } else {
        Err("open Slide Master view".into())
    }
}

pub(super) fn insert(s: &mut Session, _p: &Value) -> Result<Value> {
    const CMD: &str = "master.insert";
    enabled(s).map_err(|e| bad(CMD, e))?;
    // Build the same independent standard layouts and styles as a new deck.
    // Importing from this synthetic document allocates every destination ID with
    // checked allocation and never borrows the active presentation's parts.
    let size = s.doc()?.doc.slide_size;
    let source = deckcraft_model::defaults::blank_presentation(size, Default::default(), false);
    let original = &source.masters[0];
    s.edit(|doc, sel| {
        let mut master = crate::cmd::reuse::import_master(CMD, doc, &source, original, &mut Default::default(), &mut Default::default())?;
        let stem = "Slide Master";
        let mut name = stem.to_string();
        let mut suffix = 2;
        while doc.masters.iter().any(|m| m.name.eq_ignore_ascii_case(&name)) {
            name = format!("{stem} {suffix}");
            suffix += 1;
        }
        master.name = name.clone();
        master.preserve = true;
        let index = doc.masters.len();
        let result = json!({"id": master.id, "name": name, "master": index});
        doc.masters.push(Arc::new(master));
        sel.target = Target::Master { master: index };
        sel.shapes.clear();
        sel.text = None;
        sel.cells = None;
        Ok(result)
    })
}

#[cfg(test)]
mod tests;
