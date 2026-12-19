use crate::SlideApp;
use craft::ui::contract::{CollectionEvent, ShowCollection as _, WordSetCx as _};
use craft::ui::dialog::{DialogHost, DialogId, DialogResult, DialogStack, StackDialog, dialog_id};
use craft::ui::list::{Finding, Findings, FindingsList, FindingsWords, Severity};
use craft::ui::patterns::form_dialogs::{FormButtons, FormDialog};
use egui::{Context, Ui};
use serde_json::{Value, json};

/// Accessibility findings and the document locations their activations reveal.
struct AccessibilityDialog {
    findings: Vec<Finding>,
    targets: Vec<(u64, Option<u64>)>,
    go_to: Option<usize>,
}

impl AccessibilityDialog {
    fn set_findings(&mut self, findings: Vec<Finding>, targets: Vec<(u64, Option<u64>)>) {
        self.findings = findings;
        self.targets = targets;
    }

    fn take_go_to(&mut self) -> Option<(u64, Option<u64>)> {
        self.go_to.take().and_then(|at| self.targets.get(at).copied())
    }
}

impl StackDialog for AccessibilityDialog {
    type Result = ();

    fn id(&self) -> DialogId {
        dialog_id("accessibility")
    }

    fn key(&self) -> Option<&str> {
        Some("accessibility")
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        let shown = FormDialog::<bool>::own(tl!("Accessibility Checker")).buttons(FormButtons::Close).show(ui, |ui, _, _| {
            let source = Findings::new(&self.findings);
            let events = FindingsList::new(tl!("Accessibility issues"))
                .empty(tl!("No accessibility issues found. People with disabilities should not have difficulty reading this document."))
                .max_rows(12)
                .show_items(ui, &source, &mut |key, icx| self.findings[*key as usize].row(&icx.words::<FindingsWords>()))
                .events;
            for event in events {
                if let CollectionEvent::Activate(id) = event {
                    self.go_to = Some(id as usize);
                }
            }
            true
        });
        shown.closed.map(|_| DialogResult::Ok(()))
    }
}

fn findings(app: &mut SlideApp) -> (Vec<Finding>, Vec<(u64, Option<u64>)>) {
    let result = app.session.execute("review.accessibility", &json!({})).unwrap_or_default();
    let mut findings = Vec::new();
    let mut targets = Vec::new();
    for item in result.as_array().into_iter().flatten() {
        let slide = item.get("slide").and_then(Value::as_u64).unwrap_or(0);
        // The issue text comes from the engine in English (`review.accessibility` returns it as is). The
        // fixed ones are looked up here; one with a value filled in (the contrast ratio) has no row
        // and stays English until craft-libs#1213.
        let issue = tl!(item.get("issue").and_then(Value::as_str).unwrap_or(""));
        let n = (slide + 1).to_string();
        let line = match item.get("name").and_then(Value::as_str) {
            Some(name) => crate::i18n::fmt(tl!("Slide {n}: {issue} — {name}"), &[("n", &n), ("issue", issue), ("name", name)]),
            None => crate::i18n::fmt(tl!("Slide {n}: {issue}"), &[("n", &n), ("issue", issue)]),
        };
        // The row id and its target share one ordering; only the displayed slide is one-based.
        findings.push(Finding::new(targets.len() as u64, Severity::Warning, line));
        targets.push((slide, item.get("shape").and_then(Value::as_u64)));
    }
    (findings, targets)
}

/// Opens the checker with the active presentation's findings.
pub(crate) fn open(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost, _params: &Value) -> Result<Option<DialogId>, String> {
    let (findings, targets) = findings(app);
    Ok(Some(host.open(AccessibilityDialog { findings, targets, go_to: None })))
}

/// Reveals activated findings and refreshes the checker while it is open.
pub(crate) fn pump(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost) {
    let _ = host.take::<AccessibilityDialog>();
    let Some(dialog) = host.get_mut::<AccessibilityDialog>() else { return };
    // FindingsList emits Activate from this pass's input; taking it prevents replay in another pass.
    // Resolve against the shown targets before a refresh can reorder the rows.
    if let Some((slide, shape)) = dialog.take_go_to() {
        let _ = app.run("slide.go", json!({"index": slide}));
        if let Some(shape) = shape {
            let _ = app.run("edit.select", json!({"ids": [shape]}));
        }
    }
    let (findings, targets) = findings(app);
    if dialog.findings != findings || dialog.targets != targets {
        dialog.set_findings(findings, targets);
    }
}
