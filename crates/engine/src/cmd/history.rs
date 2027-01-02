//! Undo history marks for folding a script's commands into one undo step (#3141).

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};

use super::{CommandSpec, bad, cmd, has_doc, opt_usize_param};
use crate::{HistoryEntry, HistoryMark, Result, Session, undo_cost};

/// Maximum live marks retained per presentation.
pub(crate) const MAX_HISTORY_MARKS: usize = 16;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "history.mark", "Mark History", [], None, "{} → {mark}", has_doc, mark),
        cmd!(query "history.squash", "Squash History", [], None, "{mark, label?, min?: integer (default 2)} → {squashed, steps}", has_doc, squash),
    ]
}

fn mark(s: &mut Session, _p: &Value) -> Result<Value> {
    let vertex_kind = s.tool.vertex_kind.clone();
    let next = s.next_history_mark.wrapping_add(1);
    let id = if next == 0 { 1 } else { next };
    let st = s.doc_mut()?;
    // An uncommitted composition or drag is not an undo step yet; snapshot the state it began from.
    let (doc, selection, vertex_kind) = if let Some(c) = &st.composition {
        (c.before.clone(), c.before_selection.clone(), vertex_kind)
    } else if let Some(i) = &st.interaction {
        (i.doc.clone(), i.selection.clone(), i.vertex_kind.clone())
    } else {
        (st.doc.clone(), st.selection.clone(), vertex_kind)
    };
    let h = &mut st.history;
    if h.marks.len() >= MAX_HISTORY_MARKS {
        let drop = h.marks.iter().position(|m| m.stale).unwrap_or(0);
        h.marks.remove(drop);
    }
    h.marks.push(HistoryMark { id, at: h.cursor(), doc, selection, vertex_kind, first_label: None, stale: false });
    s.next_history_mark = id;
    Ok(json!({ "mark": id }))
}

fn squash_label(p: &Value) -> Result<Option<String>> {
    match p.get("label") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(bad("history.squash", "`label` must not be empty"));
            }
            Ok(Some(trimmed.to_string()))
        }
        Some(other) => Err(bad("history.squash", format!("`label` must be a string: {other}"))),
    }
}

fn squash(s: &mut Session, p: &Value) -> Result<Value> {
    let id = p.get("mark").and_then(Value::as_u64).ok_or_else(|| bad("history.squash", "missing or invalid `mark` id"))?;
    let min = opt_usize_param(p, "min", "history.squash")?.unwrap_or(2);
    let label = squash_label(p)?;
    let st = s.doc_mut()?;
    let h = &mut st.history;
    let Some(pos) = h.marks.iter().position(|m| m.id == id) else {
        return Err(bad("history.squash", format!("unknown history mark `{id}`")));
    };
    let m = h.marks.remove(pos);
    let cursor = h.cursor();
    if m.stale || cursor < m.at {
        s.release_mark_from_text_boundary(id);
        return Err(bad("history.squash", format!("history mark `{id}` is stale")));
    }
    let steps = cursor - m.at;
    let min_u64 = u64::try_from(min).unwrap_or(u64::MAX);
    if steps == 0 || steps < min_u64 {
        s.release_mark_from_text_boundary(id);
        return Ok(json!({ "squashed": false, "steps": steps }));
    }
    let first_kept_label =
        if m.at >= h.dropped { usize::try_from(m.at - h.dropped).ok().and_then(|start| h.undo.get(start)).map(|e| e.label.clone()) } else { None };
    let entry_label = label.or(m.first_label).or(first_kept_label).unwrap_or_else(|| "Edit".into());
    if m.at >= h.dropped {
        let start = usize::try_from(m.at - h.dropped).unwrap_or(0).min(h.undo.len());
        h.undo.truncate(start);
    } else {
        h.undo.clear();
        h.dropped = m.at;
    }
    let cost_key = Arc::as_ptr(&m.doc) as usize;
    let cost = undo_cost(&m.doc, &st.doc);
    h.undo.push(HistoryEntry { label: entry_label, doc: m.doc, selection: m.selection, vertex_kind: m.vertex_kind });
    h.costs.insert(cost_key, cost);
    let live: HashSet<usize> = h.undo.iter().chain(h.redo.iter()).map(|e| Arc::as_ptr(&e.doc) as usize).collect();
    h.costs.retain(|k, _| live.contains(k));
    for other in &mut h.marks {
        if other.at > m.at {
            other.stale = true;
        } else if other.at == m.at {
            other.first_label = None;
        }
    }
    st.notes_run = None;
    st.notes_before = None;
    s.text_edit_session = None;
    Ok(json!({ "squashed": true, "steps": steps }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::MAX_HISTORY_MARKS;
    use crate::{History, Session};

    #[test]
    fn squash_folds_multiple_steps_and_restores_mark_doc_and_selection() {
        let mut s = Session::with_new();
        assert_eq!(s.doc().unwrap().doc.slides.len(), 1);
        assert_eq!(s.doc().unwrap().selection.slide, 0);

        let mark = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.duplicate", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides.len(), 4);
        assert_eq!(s.doc().unwrap().history.undo.len(), 3);

        let res = s.execute("history.squash", &json!({"mark": mark})).unwrap();
        assert_eq!(res, json!({"squashed": true, "steps": 3}));
        assert_eq!(s.doc().unwrap().history.undo.len(), 1);
        assert_eq!(s.doc().unwrap().history.undo[0].label, "New Slide");

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides.len(), 1);
        assert_eq!(s.doc().unwrap().selection.slide, 0);

        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides.len(), 4);
    }

    #[test]
    fn squash_uses_custom_label_and_rejects_empty_label() {
        let mut s = Session::with_new();
        let mark = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();

        let err = s.execute("history.squash", &json!({"mark": mark, "label": "   "})).unwrap_err();
        assert!(err.to_string().contains("label"), "{err}");

        let res = s.execute("history.squash", &json!({"mark": mark, "label": "Restyle Slides"})).unwrap();
        assert_eq!(res, json!({"squashed": true, "steps": 2}));
        assert_eq!(s.doc().unwrap().history.undo[0].label, "Restyle Slides");
    }

    #[test]
    fn squash_respects_min_and_releases_mark() {
        let mut s = Session::with_new();
        let m1 = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("slide.new", &json!({})).unwrap();

        let res = s.execute("history.squash", &json!({"mark": m1})).unwrap();
        assert_eq!(res, json!({"squashed": false, "steps": 1}));
        assert_eq!(s.doc().unwrap().history.undo.len(), 1);

        let err = s.execute("history.squash", &json!({"mark": m1})).unwrap_err();
        assert!(err.to_string().contains("unknown"), "{err}");

        let m2 = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        let res = s.execute("history.squash", &json!({"mark": m2, "min": 0})).unwrap();
        assert_eq!(res, json!({"squashed": false, "steps": 0}));
    }

    #[test]
    fn squash_allows_undo_and_redo_above_mark_and_preserves_redo_stack() {
        let mut s = Session::with_new();
        let mark = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides.len(), 3);
        assert_eq!(s.doc().unwrap().history.redo.len(), 1);

        let res = s.execute("history.squash", &json!({"mark": mark, "label": "Batch"})).unwrap();
        assert_eq!(res, json!({"squashed": true, "steps": 2}));
        assert_eq!(s.doc().unwrap().history.undo.len(), 1);
        assert_eq!(s.doc().unwrap().history.redo.len(), 1);

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides.len(), 1);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides.len(), 3);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides.len(), 4);
    }

    #[test]
    fn undo_past_mark_makes_it_stale_even_after_redo() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({})).unwrap();
        let mark = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.redo", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), 3);

        let err = s.execute("history.squash", &json!({"mark": mark})).unwrap_err();
        assert!(err.to_string().contains("stale"), "{err}");
        assert_eq!(s.doc().unwrap().history.undo.len(), 3);

        let err = s.execute("history.squash", &json!({"mark": mark})).unwrap_err();
        assert!(err.to_string().contains("unknown"), "{err}");
    }

    #[test]
    fn squash_works_after_undo_limit_drops_oldest_steps() {
        let mut s = Session::with_new();
        s.doc_mut().unwrap().history = History { limit: 3, ..Default::default() };

        let mark = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        for _ in 0..5 {
            s.execute("slide.new", &json!({})).unwrap();
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), 3);
        assert_eq!(s.doc().unwrap().history.dropped, 2);

        let res = s.execute("history.squash", &json!({"mark": mark})).unwrap();
        assert_eq!(res, json!({"squashed": true, "steps": 5}));
        assert_eq!(s.doc().unwrap().history.undo.len(), 1);
        assert_eq!(s.doc().unwrap().history.undo[0].label, "New Slide");

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides.len(), 1);
    }

    #[test]
    fn squash_works_after_byte_budget_drops_steps() {
        let mut s = Session::with_new();
        let notes = "n".repeat(1 << 20);
        s.edit(|doc, _| {
            Arc::make_mut(&mut doc.slides[0]).notes = deckcraft_model::text::TextBody::from_text(&notes);
            Ok(())
        })
        .unwrap();
        let original_name = s.doc().unwrap().doc.slides[0].name.clone();
        s.doc_mut().unwrap().history = History { limit: 500, byte_limit: 2 << 20, ..Default::default() };

        let mark = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        for i in 0..6 {
            s.execute("slide.rename", &json!({"index": 0, "name": format!("v{i}")})).unwrap();
        }
        assert!(s.doc().unwrap().history.dropped > 0);
        assert_eq!(s.doc().unwrap().doc.slides[0].name, "v5");

        let res = s.execute("history.squash", &json!({"mark": mark})).unwrap();
        assert_eq!(res, json!({"squashed": true, "steps": 6}));
        assert_eq!(s.doc().unwrap().history.undo.len(), 1);
        assert_eq!(s.doc().unwrap().history.undo[0].label, "Rename Slide");

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides[0].name, original_name);
    }

    #[test]
    fn marks_belong_to_their_presentation_and_are_capped() {
        let mut s = Session::with_new();
        let first = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.set_active(0);
        s.set_active(99);
        assert_eq!(s.doc().unwrap().history.marks.len(), 1, "same-active and invalid switches preserve marks");

        s.execute("file.new", &json!({})).unwrap();
        let second = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        assert_ne!(first, second, "mark ids must be unique across presentations");
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        let err = s.execute("history.squash", &json!({"mark": first})).unwrap_err();
        assert!(err.to_string().contains("unknown"), "{err}");
        assert_eq!(s.doc().unwrap().history.undo.len(), 2, "foreign token must not affect active presentation");

        s.set_active(0);
        let err = s.execute("history.squash", &json!({"mark": first})).unwrap_err();
        assert!(err.to_string().contains("unknown"), "switching presentations releases marks: {err}");

        let oldest = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        let mut last = oldest;
        for _ in 0..MAX_HISTORY_MARKS {
            last = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        }
        let err = s.execute("history.squash", &json!({"mark": oldest})).unwrap_err();
        assert!(err.to_string().contains("unknown"), "{err}");
        let res = s.execute("history.squash", &json!({"mark": last})).unwrap();
        assert_eq!(res, json!({"squashed": false, "steps": 0}));
    }

    #[test]
    fn released_mark_stays_released_after_text_edit_cancel() {
        let mut s = Session::with_new();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 40, 200, 80]})).unwrap()["id"].as_u64().unwrap();
        let mark = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("text.edit", &json!({"id": id})).unwrap();
        s.begin_text_edit_session().unwrap();
        s.execute("text.insert", &json!({"text": "hello "})).unwrap();
        s.execute("text.insert", &json!({"text": "world"})).unwrap();

        let res = s.execute("history.squash", &json!({"mark": mark})).unwrap();
        assert_eq!(res, json!({"squashed": true, "steps": 2}));
        s.finish_text_edit_session(true).unwrap();

        let err = s.execute("history.squash", &json!({"mark": mark})).unwrap_err();
        assert!(err.to_string().contains("unknown"), "text cancel must not revive released mark: {err}");
    }

    #[test]
    fn nested_marks_inner_first_works_and_outer_first_stales_inner() {
        let mut s = Session::with_new();
        let outer = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        let inner = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();

        let res = s.execute("history.squash", &json!({"mark": inner})).unwrap();
        assert_eq!(res, json!({"squashed": true, "steps": 2}));
        assert_eq!(s.doc().unwrap().history.undo.len(), 2);

        let res = s.execute("history.squash", &json!({"mark": outer})).unwrap();
        assert_eq!(res, json!({"squashed": true, "steps": 2}));
        assert_eq!(s.doc().unwrap().history.undo.len(), 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides.len(), 1);

        let outer = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        let inner = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();

        let res = s.execute("history.squash", &json!({"mark": outer})).unwrap();
        assert_eq!(res, json!({"squashed": true, "steps": 3}));
        let err = s.execute("history.squash", &json!({"mark": inner})).unwrap_err();
        assert!(err.to_string().contains("stale"), "{err}");
    }

    #[test]
    fn squash_updates_costs_and_prunes_dropped_entries() {
        let mut s = Session::with_new();
        let mark = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();

        s.execute("history.squash", &json!({"mark": mark})).unwrap();
        let h = &s.doc().unwrap().history;
        assert_eq!(h.undo.len(), 1);
        let key = Arc::as_ptr(&h.undo[0].doc) as usize;
        assert_eq!(h.costs.len(), 1);
        assert!(h.costs.contains_key(&key));
    }

    #[test]
    fn mark_during_composition_snapshots_pre_gesture_state() {
        let mut s = Session::with_new();
        s.execute("text.autocorrect", &json!({"on": false})).unwrap();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 40, 200, 80]})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.edit", &json!({"id": id})).unwrap();
        let shape_id = s.doc().unwrap().selection.text.as_ref().unwrap().shape;
        let text_of = |s: &Session| {
            s.doc().unwrap().shape(shape_id).unwrap().text.as_ref().unwrap().paragraphs[0].runs.iter().map(|r| r.text.as_str()).collect::<String>()
        };
        s.execute("text.insert", &json!({"text": "abc"})).unwrap();
        let before_doc = s.doc().unwrap().doc.clone();
        let before_sel = s.doc().unwrap().selection.clone();

        s.execute("text.compose", &json!({"text": "pre"})).unwrap();
        assert!(s.doc().unwrap().composition.is_some());
        assert_eq!(text_of(&s), "abcpre");
        let mark = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();

        s.execute("text.commit", &json!({"text": "XYZ"})).unwrap();
        s.execute("text.insert", &json!({"text": "!"})).unwrap();

        let res = s.execute("history.squash", &json!({"mark": mark})).unwrap();
        assert_eq!(res, json!({"squashed": true, "steps": 2}));

        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().composition.is_none());
        assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &before_doc));
        assert_eq!(s.doc().unwrap().selection, before_sel);
        assert_eq!(text_of(&s), "abc");
    }

    #[test]
    fn squash_clears_cached_first_label_for_surviving_mark_at_same_position() {
        let mut s = Session::with_new();
        s.doc_mut().unwrap().history = History { limit: 1, ..Default::default() };

        let outer = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        let inner = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();

        let res = s.execute("history.squash", &json!({"mark": inner, "label": "Batch"})).unwrap();
        assert_eq!(res, json!({"squashed": true, "steps": 2}));

        s.execute("slide.rename", &json!({"index": 0, "name": "Renamed"})).unwrap();

        let res = s.execute("history.squash", &json!({"mark": outer})).unwrap();
        assert_eq!(res, json!({"squashed": true, "steps": 2}));
        assert_eq!(s.doc().unwrap().history.undo.len(), 1);
        assert_eq!(s.doc().unwrap().history.undo[0].label, "Batch");
    }

    #[test]
    fn skipped_squash_keeps_text_cancel_and_releases_mark() {
        let mut s = Session::with_new();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 40, 200, 80]})).unwrap()["id"].as_u64().unwrap();
        let mark = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("text.edit", &json!({"id": id})).unwrap();
        s.begin_text_edit_session().unwrap();
        let before_doc = s.doc().unwrap().doc.clone();
        s.execute("text.insert", &json!({"text": "hello"})).unwrap();

        let res = s.execute("history.squash", &json!({"mark": mark})).unwrap();
        assert_eq!(res, json!({"squashed": false, "steps": 1}));

        s.finish_text_edit_session(true).unwrap();
        assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &before_doc), "text cancel must still undo edits after skipped squash");
        let err = s.execute("history.squash", &json!({"mark": mark})).unwrap_err();
        assert!(err.to_string().contains("unknown"), "released mark must stay released after cancel: {err}");
    }

    #[test]
    fn mark_created_during_text_edit_survives_cancel() {
        let mut s = Session::with_new();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40, 40, 200, 80]})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.edit", &json!({"id": id})).unwrap();
        s.begin_text_edit_session().unwrap();
        let mark = s.execute("history.mark", &json!({})).unwrap()["mark"].as_u64().unwrap();
        s.execute("text.insert", &json!({"text": "hello"})).unwrap();

        s.finish_text_edit_session(true).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        let res = s.execute("history.squash", &json!({"mark": mark})).unwrap();
        assert_eq!(res, json!({"squashed": true, "steps": 2}));
    }
}
