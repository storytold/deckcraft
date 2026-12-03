//! Optional file-provider integration; engine/control commands remain deterministic and local.

use std::collections::VecDeque;
use std::sync::Arc;

use super::files::SaveOutcome;
use crate::file_providers::{Capture, Command, Host, OpenedDocument};
use crate::{SlideApp, json};
use craft::quit::CloseScope;
use craft::ui::runtime::windows::{WindowAction, WindowHost};
use deckcraft_engine::cmd::file::mark_saved_snapshot;

pub(crate) enum SaveAllOutcome {
    Saved,
    Pending,
    Incomplete,
}

/// A document close in the framework guard, or a queued automation Save All.
pub(crate) struct ProviderClose {
    request: String,
    connection: String,
    document: u64,
    checkpoint: Option<Arc<deckcraft_model::Presentation>>,
    quit_remaining: Option<VecDeque<u64>>,
}

/// The File view that requested Save As, to close only if this request succeeds.
pub(crate) struct ProviderSaveView {
    request: String,
    document: u64,
    instance: Arc<()>,
}

fn suggested_provider_name(title: &str, extension: &str) -> String {
    let suffix = format!(".{extension}");
    let budget = 255usize.saturating_sub(suffix.len());
    let mut stem = String::new();
    for ch in title.chars() {
        let ch = if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { ch };
        if stem.len().saturating_add(ch.len_utf8()) > budget {
            break;
        }
        stem.push(ch);
    }
    let stem = stem.trim().trim_matches('.');
    format!("{}{suffix}", if stem.is_empty() { "Presentation" } else { stem })
}

impl SlideApp {
    fn provider_save_host(&self, uid: u64) -> Option<Host> {
        self.services.file_providers.clone().filter(|host| host.enabled() || host.bound(uid) || host.pending_for(uid))
    }

    fn begin_provider_save(&self, host: &Host, uid: u64, save_as: bool, format: &str) -> Result<String, String> {
        let doc = self.session.documents().iter().find(|doc| doc.uid == uid).ok_or("The presentation is closed")?;
        if !host.enabled() {
            return Err("Provider storage is paused. Resume it before saving this presentation.".into());
        }
        if host.pending_for(uid) {
            return Err("Finish the pending save before starting another save of this presentation.".into());
        }
        let extension = if format == "pptx" { "pptx" } else { "deckcraft" };
        let suggested = || suggested_provider_name(&doc.title(), extension);
        let name = if save_as { suggested() } else { host.filename(uid).unwrap_or_else(suggested) };
        host.choose(uid, doc.revision, name, save_as)?;
        host.dialog_request(uid).ok_or_else(|| "The provider save chooser is unavailable".into())
    }

    pub(super) fn save_to_provider(&mut self, uid: u64, save_as: bool, format: &str, instance: Option<Arc<()>>) -> Option<SaveOutcome> {
        let host = self.provider_save_host(uid)?;
        let guard_waiting = self.dialogs.closing.as_ref().is_some_and(|closing| closing.waits_for(uid));
        if guard_waiting && self.provider_close.is_some() {
            return Some(SaveOutcome::Failed("Another presentation is already waiting to close.".into()));
        }
        Some(match self.begin_provider_save(&host, uid, save_as, format) {
            Ok(request) => {
                if let Some(instance) = instance {
                    self.provider_save_view = Some(ProviderSaveView { request: request.clone(), document: uid, instance });
                }
                if guard_waiting {
                    self.track_provider_close(&host, uid, request, None);
                }
                SaveOutcome::Pending
            }
            Err(reason) => {
                self.set_status(reason.clone());
                SaveOutcome::Failed(reason)
            }
        })
    }

    fn track_provider_close(&mut self, host: &Host, uid: u64, request: String, quit_remaining: Option<VecDeque<u64>>) {
        self.provider_close = Some(ProviderClose {
            request,
            connection: host.snapshot()["connectionId"].as_str().unwrap_or_default().to_string(),
            document: uid,
            checkpoint: None,
            quit_remaining,
        });
    }

    pub(crate) fn save_providers_before_quit(&mut self) -> Option<SaveAllOutcome> {
        if let Some(close) = &self.provider_close {
            return Some(if close.quit_remaining.is_some() {
                SaveAllOutcome::Pending
            } else {
                self.notify("Finish saving the presentation before starting Save All.");
                SaveAllOutcome::Incomplete
            });
        }
        let dirty: VecDeque<_> = self.session.documents().iter().filter(|doc| doc.is_dirty()).map(|doc| doc.uid).collect();
        if !dirty.iter().any(|uid| self.provider_save_host(*uid).is_some()) {
            return None;
        }
        if self.dialogs.closing.as_ref().is_some_and(|closing| closing.is_active()) {
            self.notify("Finish the open close confirmation before starting Save All.");
            return Some(SaveAllOutcome::Incomplete);
        }
        Some(self.save_all_remaining(dirty))
    }

    fn save_all_remaining(&mut self, mut remaining: VecDeque<u64>) -> SaveAllOutcome {
        while let Some(uid) = remaining.pop_front() {
            let Some(index) = self.provider_document(uid) else { continue };
            if !self.session.documents()[index].is_dirty() {
                continue;
            }
            if self.show.is_some() {
                self.notify("End the slide show before starting Save All.");
                return SaveAllOutcome::Incomplete;
            }
            if let Some(host) = self.provider_save_host(uid) {
                match self.begin_provider_save(&host, uid, false, "deckcraft") {
                    Ok(request) => {
                        self.track_provider_close(&host, uid, request, Some(remaining));
                        return SaveAllOutcome::Pending;
                    }
                    Err(reason) => {
                        self.notify(reason);
                        return SaveAllOutcome::Incomplete;
                    }
                }
            }
            if !matches!(self.save_document(uid), SaveOutcome::Saved) {
                return SaveAllOutcome::Incomplete;
            }
        }
        if self.session.documents().iter().any(|doc| doc.is_dirty()) {
            self.notify("Presentations changed while saving. Save the remaining changes before quitting.");
            return SaveAllOutcome::Incomplete;
        }
        SaveAllOutcome::Saved
    }

    pub(crate) fn request_automation_quit(&mut self, ctx: &egui::Context) -> Result<(), &'static str> {
        // An empty Quit guard records automation's decision to discard without a prompt.
        self.start_closing(CloseScope::Quit, Vec::new());
        if !self.quit_allowed() {
            return Err("the closing guard has not finished");
        }
        if !WindowHost::of(ctx).act(egui::ViewportId::ROOT, WindowAction::Close) {
            return Err("this platform cannot close the window");
        }
        Ok(())
    }

    /// Close only after editor input has settled and the provider checkpoint is still current.
    pub(crate) fn finish_provider_close(&mut self, ctx: &egui::Context) {
        let Some(close) = self.provider_close.as_ref() else { return };
        let uid = close.document;
        let Some(host) = self.services.file_providers.as_ref() else {
            self.cancel_provider_close(SaveOutcome::Cancelled);
            return;
        };
        let Some(index) = self.provider_document(uid) else {
            self.cancel_provider_close(SaveOutcome::Cancelled);
            return;
        };
        if host.snapshot()["connectionId"].as_str() != Some(close.connection.as_str()) {
            self.cancel_provider_close(SaveOutcome::Cancelled);
            return;
        }
        let Some(checkpoint) = close.checkpoint.as_ref() else {
            if !host.pending_request(&close.request) {
                self.cancel_provider_close(SaveOutcome::Cancelled);
            }
            return;
        };
        let document = &self.session.documents()[index];
        if !Arc::ptr_eq(&document.doc, checkpoint) || !Arc::ptr_eq(&document.saved_doc, checkpoint) {
            self.cancel_provider_close(SaveOutcome::Failed("The presentation changed while saving.".into()));
            return;
        }
        if host.pending_for(uid)
            || self.show.is_some()
            || crate::dialogs::top_dialog(ctx).is_some()
            || document.interaction.is_some()
            || document.composition.is_some()
            || ctx.egui_wants_keyboard_input()
            || ctx.will_discard()
        {
            return;
        }
        if ctx.input(|input| !input.events.is_empty() || !input.raw.dropped_files.is_empty()) {
            ctx.request_repaint();
            return;
        }
        let checkpoint = checkpoint.clone();
        let Some(close) = self.provider_close.take() else { return };
        if let Some(remaining) = close.quit_remaining {
            if matches!(self.save_all_remaining(remaining), SaveAllOutcome::Saved)
                && let Err(reason) = self.request_automation_quit(ctx)
            {
                self.set_status(reason);
            }
        } else if let Some(closing) = self.dialogs.closing.as_mut() {
            closing.settle_provider(uid, checkpoint);
        }
        ctx.request_repaint();
    }

    fn cancel_provider_close(&mut self, outcome: SaveOutcome) {
        if let Some(close) = self.provider_close.take() {
            if close.quit_remaining.is_some() {
                self.set_status("Save All stopped. Your presentations are still open.");
            } else {
                self.save_settled(close.document, outcome);
            }
        }
    }

    fn provider_document(&self, id: u64) -> Option<usize> {
        self.session.documents().iter().position(|doc| doc.uid == id)
    }

    pub(crate) fn provider_tick(&mut self) {
        let Some(host) = self.services.file_providers.clone() else { return };
        for command in host.take_commands() {
            match command {
                command @ Command::Save { .. } => self.provider_save(&host, command),
                command @ Command::Result { .. } => self.provider_result(&host, command),
                command @ Command::Open { .. } => self.provider_open(&host, command),
            }
        }
        if self.provider_save_view.as_ref().is_some_and(|view| !host.pending_request(&view.request)) {
            self.provider_save_view = None;
        }
        let ids: Vec<u64> = self.session.documents().iter().map(|doc| doc.uid).collect();
        let documents = self
            .session
            .documents()
            .iter()
            .map(|doc| {
                json!({"id":doc.uid.to_string(), "title":doc.title(), "revision":doc.revision,
            "dirty":doc.is_dirty(),
            "provider":host.bound(doc.uid), "pending":host.pending_for(doc.uid)})
            })
            .collect::<Vec<_>>();
        host.publish_documents(json!(documents), &ids);
    }

    fn provider_mark_saved(&mut self, id: u64, revision: u64) -> Option<Arc<deckcraft_model::Presentation>> {
        let index = self.provider_document(id)?;
        let doc = &self.session.documents()[index];
        if doc.revision != revision {
            return None;
        }
        let checkpoint = doc.doc.clone();
        mark_saved_snapshot(&mut self.session, id, checkpoint.clone(), None).ok()?;
        Some(checkpoint)
    }

    fn finish_provider_save_view(&mut self, request: &str) {
        if let Some(view) = self.provider_save_view.take_if(|view| view.request == request)
            && self.backstage.as_ref().is_some_and(|bs| bs.docs.1 == Some(view.document) && Arc::ptr_eq(&bs.instance, &view.instance))
        {
            self.close_backstage();
        }
    }
    fn provider_save(&mut self, host: &Host, command: Command) {
        let Command::Save { request, doc, destination, name, save_as } = command else { return };
        let encoded = self.provider_document(doc).ok_or_else(|| "The presentation was closed before saving".to_string()).and_then(|index| {
            let state = &self.session.documents()[index];
            let format = std::path::Path::new(&name).extension().and_then(|extension| extension.to_str()).unwrap_or("").to_ascii_lowercase();
            if !matches!(format.as_str(), "deckcraft" | "slidecraft" | "pptx" | "potx" | "ppsx") {
                return Err("Save requires a presentation package. Use Export for pictures, PDF or text copies.".into());
            }
            if destination == "provider" && state.doc.media.iter().any(|media| media.link.is_some() && media.data.is_empty()) {
                return Err("Linked media bytes are unavailable on this host. Embed the linked files before saving to the provider.".into());
            }
            let bytes = deckcraft_engine::cmd::file::save_bytes(&state.doc, &format).map_err(|error| error.to_string())?;
            Ok((state.revision, bytes))
        });
        match encoded {
            Ok((revision, bytes)) if destination == "provider" => {
                if let Err(error) = host.capture(&request, Capture { doc, revision, name, save_as }, bytes) {
                    host.failed(&request, &error);
                    self.set_status(error);
                }
            }
            Ok((_, bytes)) => {
                let result = self
                    .services
                    .provider_download
                    .as_ref()
                    .ok_or_else(|| "No device download service is available".to_string())
                    .and_then(|download| download(&name, &bytes));
                match result {
                    Ok(()) => {
                        // Acceptance can precede a cancelled picker or a failed browser write.
                        // Device copies never acknowledge a durable document checkpoint.
                        host.finish_device(&request);
                        self.finish_provider_save_view(&request);
                        self.set_status(format!("Download requested for {name}"));
                    }
                    Err(error) => {
                        host.failed(&request, &error);
                        self.set_status(error);
                    }
                }
            }
            Err(error) => {
                host.failed(&request, &error);
                self.set_status(error);
            }
        }
    }
    fn provider_result(&mut self, host: &Host, command: Command) {
        let Command::Result { request, capture, resource, status } = command else { return };
        if status == "saved" {
            let document_open = self.provider_document(capture.doc).is_some();
            let aliases = host.record_save(&capture, resource, document_open);
            for alias in aliases {
                if let Some(index) = self.provider_document(alias) {
                    let snapshot = Arc::new((*self.session.documents()[index].saved_doc).clone());
                    let _ = mark_saved_snapshot(&mut self.session, alias, snapshot, None);
                }
            }
            let checkpoint = self.provider_mark_saved(capture.doc, capture.revision);
            self.finish_provider_save_view(&request);
            if let Some(close) = self.provider_close.as_mut().filter(|close| close.request == request && close.document == capture.doc) {
                if checkpoint.is_none() {
                    self.cancel_provider_close(SaveOutcome::Failed("The presentation changed while saving.".into()));
                    return;
                }
                close.checkpoint = checkpoint;
            }
            self.set_status(format!("Saved {} to provider", capture.name));
        } else {
            if self.provider_close.as_ref().is_some_and(|close| close.request == request) {
                self.cancel_provider_close(if status == "failed" {
                    SaveOutcome::Failed("Provider save failed. Your presentation is still open.".into())
                } else {
                    SaveOutcome::Cancelled
                });
            }
            if status == "failed" {
                self.set_status("Provider save failed. Your presentation is still open.");
            }
        }
    }

    fn provider_open(&mut self, host: &Host, command: Command) {
        let Command::Open { request, name, bytes } = command else { return };
        let data = deckcraft_engine::cmd::base64_encode(&bytes);
        match self.run("file.openBytes", json!({"name":name,"data":data})) {
            Ok(opened) => {
                // The audience show reads the active document. Its old slide state and popup
                // must not continue controlling the newly imported presentation.
                if self.show.take().is_some() {
                    self.media.stop_owned(crate::media::Owner::Show);
                    if let Some(presenter) = self.services.presenter.as_mut() {
                        presenter.close();
                    }
                }
                self.backstage = None;
                self.finish_provider_open(host, &request, name, &opened);
            }
            Err(error) => {
                host.opened(&request, Err(&error));
                self.set_status(error);
            }
        }
    }

    fn finish_provider_open(&self, host: &Host, request: &str, name: String, opened: &serde_json::Value) {
        let repaired = ["damagedMedia", "lostSlides"].iter().any(|key| opened[*key].as_array().is_some_and(|items| !items.is_empty()));
        let binding_name = (!repaired).then_some(name);
        let document = self.session.active().map(|doc| OpenedDocument { doc: doc.uid, revision: doc.revision, binding_name });
        host.opened(request, document.ok_or("The imported presentation has no document"));
    }
}

#[cfg(test)]
mod tests;
