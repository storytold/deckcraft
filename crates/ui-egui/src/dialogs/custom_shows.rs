//! Custom show commands over the host's named-list dialog.

use craft::ui::dialog::{DialogHost, DialogId, DialogResult, dialog_id};
use craft::ui::patterns::form_dialogs::{ActionEnabled, HostedListManager, ListManagerAction, ListManagerEntry};
use craft::ui::runtime::env::{Word, WordTemplate};
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;

/// Opens the presentation's custom shows with their slide counts and creation fields.
pub(crate) fn open(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost, _params: &Value) -> Result<Option<DialogId>, String> {
    let actions = vec![
        ListManagerAction::new("run", Word::plain("Show"), ActionEnabled::on_entry()),
        ListManagerAction::new("delete", Word::plain("Delete"), ActionEnabled::on_entry()).keeps_open(),
        ListManagerAction::new("create", Word::plain("Create"), ActionEnabled::OnNewName),
    ];
    let dialog = HostedListManager::new("customShow", Word::plain("Custom Shows"), Word::plain("New show name:"), actions)
        .entries(entries(app))
        .name(app.host.words().get(Word::plain("Custom Show 1")).into_owned())
        .field(Word::plain("Slides (e.g. 1,3,5):"), "1");
    Ok(Some(host.open(dialog)))
}

/// Applies custom show choices.
pub(crate) fn pump(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost) {
    let id = dialog_id("customShow");
    if let Some(choice) = host.get_mut_by_id::<HostedListManager>(id).and_then(HostedListManager::take_choice)
        && choice.action == "delete"
    {
        let _ = app.run("show.customShow", json!({"name": choice.name, "delete": true}));
        if let Some(dialog) = host.get_mut_by_id::<HostedListManager>(id) {
            dialog.set_entries(entries(app));
        }
    }
    if let Some(DialogResult::Ok(choice)) = host.take_by_id::<HostedListManager>(id) {
        match choice.action.as_str() {
            "run" => {
                let _ = app.run("show.start", json!({"custom": choice.name}));
            }
            "create" => {
                let slides: Vec<usize> = choice
                    .field
                    .as_deref()
                    .unwrap_or_default()
                    .split(',')
                    .filter_map(|s| s.trim().parse::<usize>().ok()?.checked_sub(1))
                    .collect();
                let _ = app.run("show.customShow", json!({"name": choice.name, "slides": slides}));
            }
            _ => {}
        }
    }
}

fn entries(app: &SlideApp) -> Vec<ListManagerEntry> {
    let words = app.host.words();
    let count = WordTemplate::new(words.get(Word::plain("({n} slides)")));
    app.session
        .active()
        .map(|st| {
            st.doc
                .custom_shows
                .iter()
                .map(|show| ListManagerEntry::new(&show.name, &show.name).detail(count.fill(&[("n", &show.slides.len().to_string())])))
                .collect()
        })
        .unwrap_or_default()
}
