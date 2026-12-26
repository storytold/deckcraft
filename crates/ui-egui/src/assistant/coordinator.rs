//! Deterministic local coordinator for the AI Assistant (no extra LLM calls).
//!
//! Responsibilities:
//! - Select only the capability descriptions relevant to the current user request.
//! - Maintain a compact `TaskCheckpoint` across multi-step turns and provider failovers.
//! - Avoid resending unchanged document snapshots on follow-up turns.
//! - Prevent repeating already-completed identical mutating edits during follow-up/failover continuation.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use serde_json::{Value, json};

use super::capabilities::{CapabilityDomain, render_capabilities_for_domains};
use super::context::PlannedCommand;

/// Record of one command that already succeeded during the active turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedAction {
    pub id: String,
    pub fingerprint: String,
    pub params_summary: String,
    pub result_summary: String,
}

/// Record of one command that failed or was blocked during the active turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailedAction {
    pub id: String,
    pub params_summary: String,
    pub error: String,
}

/// Compact deterministic checkpoint carried across follow-up steps and failover providers.
#[derive(Clone, Debug, Default)]
pub struct TaskCheckpoint {
    pub goal: String,
    pub completed_actions: Vec<CompletedAction>,
    pub failed_actions: Vec<FailedAction>,
    pub pending_approvals: Vec<String>,
    pub inspected_slides: Vec<usize>,
    pub last_snapshot_hash: u64,
    pub last_slide_index: usize,
    pub last_selection_ids: Vec<u32>,
}

impl TaskCheckpoint {
    /// Initializes a checkpoint from the user's request and initial snapshot hash.
    pub fn new(goal: &str, snapshot_json: &str, slide_index: usize, selection_ids: Vec<u32>) -> Self {
        Self {
            goal: truncate_chars(goal.trim(), 240),
            completed_actions: Vec::new(),
            failed_actions: Vec::new(),
            pending_approvals: Vec::new(),
            inspected_slides: Vec::new(),
            last_snapshot_hash: hash_str(snapshot_json),
            last_slide_index: slide_index,
            last_selection_ids: selection_ids,
        }
    }

    /// Records a succeeded command so follow-ups and fallback providers do not repeat it.
    pub fn record_success(&mut self, id: &str, params: &Value, params_summary: String, result_summary: String) {
        self.completed_actions.push(CompletedAction {
            id: id.to_owned(),
            fingerprint: command_fingerprint(id, params),
            params_summary,
            result_summary,
        });
    }

    /// Records a failed or declined/queued command.
    pub fn record_failure(&mut self, id: &str, params_summary: String, error: String) {
        self.failed_actions.push(FailedAction { id: id.to_owned(), params_summary, error });
    }

    /// Records a command waiting for explicit user approval.
    pub fn record_pending_approval(&mut self, id: &str) {
        let owned = id.to_owned();
        if !self.pending_approvals.contains(&owned) {
            self.pending_approvals.push(owned);
        }
    }

    /// Records which slide indices were already inspected.
    pub fn record_inspected(&mut self, slide_idx: usize) {
        if !self.inspected_slides.contains(&slide_idx) {
            self.inspected_slides.push(slide_idx);
        }
    }

    /// Serializes a compact JSON checkpoint for follow-up/failover prompts.
    pub fn to_compact_json(&self) -> Value {
        json!({
            "goal": self.goal,
            "completed": self.completed_actions.iter().map(|a| format!("{} {}", a.id, a.params_summary)).collect::<Vec<_>>(),
            "failed": self.failed_actions.iter().map(|a| format!("{}: {}", a.id, truncate_chars(&a.error, 80))).collect::<Vec<_>>(),
            "pending_approvals": self.pending_approvals,
            "inspected_slides": self.inspected_slides,
        })
    }
}

/// Computes a stable hash string for comparing repeated commands.
pub fn command_fingerprint(id: &str, params: &Value) -> String {
    let canonical = canonicalize_json(params);
    format!("{id}:{}", hash_str(&canonical))
}

/// Filters out mutating commands that already succeeded with identical ID and parameters in this turn.
pub fn filter_repeated_commands(checkpoint: &TaskCheckpoint, commands: &[PlannedCommand]) -> (Vec<PlannedCommand>, Vec<String>) {
    if checkpoint.completed_actions.is_empty() {
        return (commands.to_vec(), Vec::new());
    }
    let mut kept = Vec::new();
    let mut skipped = Vec::new();
    for cmd in commands {
        let is_read_only = is_read_only_command(&cmd.id);
        let fp = command_fingerprint(&cmd.id, &cmd.params);
        if !is_read_only && checkpoint.completed_actions.iter().any(|c| c.fingerprint == fp) {
            skipped.push(cmd.id.clone());
        } else {
            kept.push(cmd.clone());
        }
    }
    (kept, skipped)
}

/// Selects the minimal set of capability domains relevant to the user's request.
pub fn select_relevant_domains(prompt: &str, has_image_attachments: bool, has_selection: bool) -> Vec<CapabilityDomain> {
    let low = prompt.to_ascii_lowercase();
    let mut domains = Vec::new();

    let push_unique = |list: &mut Vec<CapabilityDomain>, d: CapabilityDomain| {
        if !list.contains(&d) {
            list.push(d);
        }
    };

    if has_any(&low, &["slide", "deck", "presentation", "outline", "section", "duplicate", "delete slide", "reorder", "speaker note", "notes"]) {
        push_unique(&mut domains, CapabilityDomain::Slides);
    }
    if has_any(&low, &["theme", "color", "colour", "background", "gradient", "variant", "palette", "font", "size", "widescreen", "standard"]) {
        push_unique(&mut domains, CapabilityDomain::DesignAndTheme);
    }
    if has_any(&low, &["shape", "box", "rectangle", "circle", "arrow", "star", "ellipse", "border", "fill", "line", "shadow", "link", "hyperlink"]) {
        push_unique(&mut domains, CapabilityDomain::ObjectsAndShapes);
    }
    if has_any(
        &low,
        &["text", "title", "heading", "bullet", "number", "rewrite", "bold", "italic", "underline", "align", "font", "replace", "polish", "clarity"],
    ) {
        push_unique(&mut domains, CapabilityDomain::TextAndFormatting);
    }
    if has_any(&low, &["table", "row", "column", "cell"]) {
        push_unique(&mut domains, CapabilityDomain::Tables);
    }
    if has_any(&low, &["chart", "graph", "bar", "pie", "line chart", "diagram", "smartart", "process", "cycle", "hierarchy", "pyramid", "matrix"]) {
        push_unique(&mut domains, CapabilityDomain::ChartsAndSmartArt);
    }
    if has_image_attachments || has_any(&low, &["image", "picture", "photo", "crop", "logo", "attach"]) {
        push_unique(&mut domains, CapabilityDomain::PicturesAndMedia);
    }
    if has_any(&low, &["transition", "fade", "morph", "wipe", "push", "animat", "entrance", "exit", "fly", "zoom", "spin", "pulse"]) {
        push_unique(&mut domains, CapabilityDomain::TransitionsAndAnimations);
    }
    if has_any(&low, &["align", "distribute", "front", "back", "group", "ungroup", "rotate", "flip", "arrange"]) {
        push_unique(&mut domains, CapabilityDomain::ArrangeAndGuides);
    }
    if has_any(&low, &["master", "layout", "placeholder"]) {
        push_unique(&mut domains, CapabilityDomain::MastersAndLayouts);
    }
    if has_any(&low, &["comment", "review", "feedback", "resolve"]) {
        push_unique(&mut domains, CapabilityDomain::CommentsAndReview);
    }
    if has_any(&low, &["save", "export", "pdf", "png", "jpeg", "pptx", "new presentation", "blank presentation"]) {
        push_unique(&mut domains, CapabilityDomain::FilesAndExport);
    }
    if has_any(&low, &["inspect", "check", "what", "list", "show", "find", "summary", "summarize"]) {
        push_unique(&mut domains, CapabilityDomain::Inspection);
    }

    if has_selection {
        push_unique(&mut domains, CapabilityDomain::TextAndFormatting);
        push_unique(&mut domains, CapabilityDomain::ObjectsAndShapes);
    }

    // Fallback for very broad/ambiguous prompts: provide the core editing domains without dumping all 330 commands.
    if domains.is_empty() {
        domains.extend([
            CapabilityDomain::Slides,
            CapabilityDomain::DesignAndTheme,
            CapabilityDomain::ObjectsAndShapes,
            CapabilityDomain::TextAndFormatting,
            CapabilityDomain::TransitionsAndAnimations,
        ]);
    }
    domains
}

/// Builds a lean system prompt containing only the core protocol and relevant domain capabilities.
pub fn build_scoped_system_prompt(domains: &[CapabilityDomain]) -> String {
    let caps = render_capabilities_for_domains(domains);
    format!(
        r#"You are DeckCraft AI Assistant inside DeckCraft (default 16:9 slide = 960x540 pt).
Return ONLY one valid JSON object (no markdown fences):
{{"message":"Brief summary","inspect_slides":[],"commands":[{{"id":"cmd.id","params":{{}}}}],"done":true}}

Rules:
- Emit all needed commands in one turn whenever possible ("done":true).
- If "focus_on_selection" is true and "selected_objects" is non-empty, edit those exact shape IDs.
- For attached images use insert.picture with "attach_index".
- Do NOT repeat commands already listed under "completed" in TASK CHECKPOINT.

RELEVANT CAPABILITIES:
{caps}"#
    )
}

/// Builds a compact follow-up user message using the checkpoint and omitting unchanged snapshots.
pub fn build_followup_prompt(
    checkpoint: &mut TaskCheckpoint,
    exec_results: &[Value],
    inspected: &[Value],
    current_slide: usize,
    selection_ids: &[u32],
    current_snapshot_json: Option<&str>,
) -> String {
    let state_section = match current_snapshot_json {
        Some(snap) => {
            let h = hash_str(snap);
            if h == checkpoint.last_snapshot_hash {
                json!({"state_unchanged": true, "current_slide": current_slide, "selected_shape_ids": selection_ids})
            } else {
                checkpoint.last_snapshot_hash = h;
                checkpoint.last_slide_index = current_slide;
                checkpoint.last_selection_ids = selection_ids.to_vec();
                json!({"state_unchanged": false, "current_slide": current_slide, "selected_shape_ids": selection_ids})
            }
        }
        None => json!({"state_unchanged": true, "current_slide": current_slide, "selected_shape_ids": selection_ids}),
    };

    let payload = json!({
        "checkpoint": checkpoint.to_compact_json(),
        "state": state_section,
        "executed_commands": exec_results,
        "inspected_slides": inspected,
    });
    format!("TASK CHECKPOINT & RESULTS:\n{}\n\nContinue without repeating completed commands, or set done=true.", payload)
}

fn is_read_only_command(id: &str) -> bool {
    matches!(
        id,
        "document.inspect"
            | "slide.inspect"
            | "slide.actions"
            | "shape.inspect"
            | "text.get"
            | "format.state"
            | "comment.list"
            | "design.themes"
            | "design.variants"
            | "design.ideas"
            | "transition.list"
            | "animation.list"
            | "animation.get"
            | "shape.presets"
            | "insert.icons"
            | "guide.list"
            | "font.used"
            | "picture.styles"
            | "picture.recolors"
            | "slide.colorAt"
            | "file.info"
            | "file.properties"
            | "file.templates"
    )
}

fn has_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
}

fn hash_str(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn canonicalize_json(v: &Value) -> String {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let inner: Vec<String> = keys.iter().map(|k| format!("{:?}:{}", k, canonicalize_json(&map[*k]))).collect();
            format!("{{{}}}", inner.join(","))
        }
        Value::Array(arr) => {
            let inner: Vec<String> = arr.iter().map(canonicalize_json).collect();
            format!("[{}]", inner.join(","))
        }
        other => other.to_string(),
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let head: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::context::system_prompt;

    #[test]
    fn domain_scoping_shrinks_prompt_and_keeps_relevant_commands() {
        let old_prompt = system_prompt();
        let domains = select_relevant_domains("Add a smooth Fade transition to all slides", false, false);
        assert!(domains.contains(&CapabilityDomain::TransitionsAndAnimations));
        assert!(!domains.contains(&CapabilityDomain::Tables));
        assert!(!domains.contains(&CapabilityDomain::ChartsAndSmartArt));

        let new_prompt = build_scoped_system_prompt(&domains);
        assert!(new_prompt.contains("transition.set"));
        assert!(new_prompt.len() < old_prompt.len(), "expected scoped prompt ({}) < old ({})", new_prompt.len(), old_prompt.len());

        let old_est_tokens = old_prompt.len() / 4;
        let new_est_tokens = new_prompt.len() / 4;
        println!("SCOPED_PROMPT_BYTES: old={} new={} (est tokens: {} -> {})", old_prompt.len(), new_prompt.len(), old_est_tokens, new_est_tokens);
    }

    #[test]
    fn checkpoint_dedups_repeated_mutating_edits_and_omits_unchanged_snapshot() {
        let snapshot = "{\"deck_title\":\"Demo\",\"slides\":[{\"index\":0,\"title\":\"Hello\",\"shapes\":[{\"id\":1,\"text\":\"Long body text\"}]}]}";
        let mut cp = TaskCheckpoint::new("Add fade transitions and notes", snapshot, 0, vec![1]);
        cp.record_success("transition.set", &json!({"kind": "fade", "index": 0}), "{\"index\":0,\"kind\":\"fade\"}".into(), "OK".into());

        // Same mutating command (different key order) is skipped on retry/failover continuation.
        let planned = vec![
            PlannedCommand { id: "transition.set".into(), params: json!({"index": 0, "kind": "fade"}) },
            PlannedCommand { id: "slide.notes".into(), params: json!({"index": 0, "text": "Speaker notes"}) },
            PlannedCommand { id: "slide.inspect".into(), params: json!({"index": 0}) },
        ];
        let (kept, skipped) = filter_repeated_commands(&cp, &planned);
        assert_eq!(skipped, vec!["transition.set"]);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].id, "slide.notes");
        assert_eq!(kept[1].id, "slide.inspect");

        // Follow-up with unchanged snapshot omits full snapshot JSON and carries the checkpoint for failover.
        let followup = build_followup_prompt(&mut cp, &[json!({"id": "transition.set", "ok": true})], &[], 0, &[1], Some(snapshot));
        assert!(followup.contains("\"state_unchanged\":true"));
        assert!(followup.contains("Add fade transitions and notes"));
        assert!(followup.contains("transition.set"));
        assert!(!followup.contains("Long body text"));
    }

    #[test]
    fn measures_multistep_and_failover_context_size_savings() {
        // Simulated 5-slide presentation snapshot (~1.8 KB).
        let big_snapshot = serde_json::to_string(&json!({
            "deck_title": "Quarterly Review",
            "slide_count": 5,
            "slides": (0..5).map(|i| json!({"index": i, "title_preview": format!("Slide {i} Quarterly Metrics Summary"), "shapes": 6})).collect::<Vec<_>>(),
            "current_slide_detail": {"shapes": (0..6).map(|i| json!({"id": i + 1, "text": "Sample presentation content repeated across shapes"})).collect::<Vec<_>>()},
        }))
        .unwrap();

        let goal = "Add a smooth Fade transition and speaker notes on slide 1";
        let old_step0 = system_prompt().len() + big_snapshot.len() + goal.len() + 64;
        let old_step1_with_resent_snapshot = old_step0 + big_snapshot.len() + 400;

        let domains = select_relevant_domains(goal, false, false);
        let new_sys = build_scoped_system_prompt(&domains);
        let new_step0 = new_sys.len() + big_snapshot.len() + goal.len() + 64;

        let mut cp = TaskCheckpoint::new(goal, &big_snapshot, 0, vec![]);
        cp.record_success("transition.set", &json!({"kind": "fade", "index": 0}), "{\"kind\":\"fade\",\"index\":0}".into(), "OK".into());
        let followup = build_followup_prompt(&mut cp, &[json!({"id": "transition.set", "ok": true})], &[], 0, &[], Some(&big_snapshot));
        let new_step1_failover = new_sys.len() + followup.len();

        assert!(new_step0 < old_step0);
        assert!(new_step1_failover < old_step1_with_resent_snapshot);
        println!(
            "MULTISTEP_BYTES: step0 {} -> {} (est tokens {} -> {}) | step1/failover {} -> {} (est tokens {} -> {})",
            old_step0,
            new_step0,
            old_step0 / 4,
            new_step0 / 4,
            old_step1_with_resent_snapshot,
            new_step1_failover,
            old_step1_with_resent_snapshot / 4,
            new_step1_failover / 4,
        );
    }

    #[test]
    fn validates_real_session_handoff_and_actual_snapshot_sizes() {
        use crate::assistant::context::build_snapshot;
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.new", &json!({"title": "Q1 Results", "body": "Revenue grew 18% YoY"})).unwrap();
        session.execute("slide.new", &json!({"title": "Q2 Roadmap", "body": "Launch AI tools and export"})).unwrap();
        session.execute("slide.go", &json!({"index": 1})).unwrap();

        let real_snap_before = build_snapshot(&mut session, true, &[]);
        let goal = "Add Fade transition and speaker notes on the current slide";
        let domains = select_relevant_domains(goal, false, false);
        let scoped_sys = build_scoped_system_prompt(&domains);
        let old_sys = system_prompt();

        let mut cp = TaskCheckpoint::new(goal, &real_snap_before, 1, vec![]);
        // Step 0 applies transition.set on real session.
        session.execute("transition.set", &json!({"kind": "fade", "index": 1})).unwrap();
        cp.record_success("transition.set", &json!({"kind": "fade", "index": 1}), "{\"index\":1,\"kind\":\"fade\"}".into(), "OK".into());

        // Step 1: document state changed -> state_unchanged=false, full old snapshot omitted, checkpoint present.
        let real_snap_after = build_snapshot(&mut session, true, &[]);
        let handoff_prompt = build_followup_prompt(&mut cp, &[json!({"id": "transition.set", "ok": true})], &[], 1, &[], Some(&real_snap_after));
        assert!(handoff_prompt.contains("\"state_unchanged\":false"));
        assert!(handoff_prompt.contains("transition.set"));
        assert!(handoff_prompt.contains(goal));

        // Backup provider tries to repeat transition.set AND issue slide.notes -> duplicate skipped, notes kept.
        let backup_plan = vec![
            PlannedCommand { id: "transition.set".into(), params: json!({"index": 1, "kind": "fade"}) },
            PlannedCommand { id: "slide.notes".into(), params: json!({"index": 1, "text": "Key growth driver"}) },
        ];
        let (kept, skipped) = filter_repeated_commands(&cp, &backup_plan);
        assert_eq!(skipped, vec!["transition.set"]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].id, "slide.notes");

        // Compare real serialized sizes (bytes and bytes/4 token estimate).
        let old_step0_bytes = old_sys.len() + real_snap_before.len() + goal.len() + 64;
        let new_step0_bytes = scoped_sys.len() + real_snap_before.len() + goal.len() + 64;
        let old_step1_bytes = old_sys.len() + real_snap_before.len() + real_snap_after.len() + 256;
        let new_step1_bytes = scoped_sys.len() + handoff_prompt.len();
        assert!(new_step0_bytes < old_step0_bytes);
        assert!(new_step1_bytes < old_step1_bytes);
        println!(
            "REAL_SESSION_SIZES: snap_before={}B snap_after={}B | step0 {}B -> {}B ({} -> {} est tok) | step1_handoff {}B -> {}B ({} -> {} est tok)",
            real_snap_before.len(),
            real_snap_after.len(),
            old_step0_bytes,
            new_step0_bytes,
            old_step0_bytes / 4,
            new_step0_bytes / 4,
            old_step1_bytes,
            new_step1_bytes,
            old_step1_bytes / 4,
            new_step1_bytes / 4,
        );
    }
}
