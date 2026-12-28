use std::sync::Arc;

use craft::automation::control::Reply;
use craft::automation::screenshot::settle_ms;
use craft::ui::runtime::{frame, windows::WindowHost};
use deckcraft_engine::file_access::{self, AutomationRoots};

use super::SlideApp;
use crate::control;

/// The agent folders an agent's request leaves in force while the input it queued is handled.
pub(crate) struct AgentInput {
    roots: Arc<AutomationRoots>,
    /// The frame the window host was first seen with no queued input left, once it was.
    idle_since: Option<u64>,
}

impl SlideApp {
    /// Drains requests between injected gestures, once a frame before its input: a request is input, which enters a
    /// frame's first pass only, and the command states the frame's passes show are taken after it ran.
    /// The agents link's requests run with the agent folders in force ([`crate::agents`]).
    pub(crate) fn drain_control(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_arch = "wasm32"))]
        crate::agents::sync(self, ctx);
        let Some(mut channel) = self.control.take() else {
            // The channel (and any capture it admitted) is gone: do not keep the local UI redacted.
            self.redact_model_path.store(false, std::sync::atomic::Ordering::Relaxed);
            self.pending_access_trees.clear();
            return;
        };
        let host = WindowHost::of(ctx);
        if host.injected_idle() {
            channel.poll_access_trees(ctx);
            self.poll_pending_access_trees(ctx, &host);
        }
        let roots = self.control_roots.clone();
        while host.injected_idle() {
            let Some(request) = channel.next_request() else { break };
            let mut queued = None;
            let reply = file_access::confine(roots.as_ref(), || {
                // A confined access-tree reply settles after this scope has ended: hold it here
                // with the caller's redaction context and filter it when the tree is read.
                if request.method == "ui.accessTree" && file_access::current().is_some() {
                    match control::queue_access_tree(self, ctx, &host, &request.params) {
                        Ok(redaction) => {
                            queued = Some(redaction);
                            None
                        }
                        Err(error) => Some(Reply::from_result(Err(error))),
                    }
                } else {
                    Some(control::handle(self, ctx, &request))
                }
            });
            if let Some(redaction) = queued {
                self.pending_access_trees.push(control::PendingAccessTree { request, redaction });
                continue;
            }
            let Some(reply) = reply else { continue };
            // The keys and clicks it queued fire their commands in later passes: they stay held to the folders.
            if let Some(roots) = &roots
                && !host.injected_idle()
            {
                self.agent_input = Some(AgentInput { roots: roots.clone(), idle_since: None });
            }
            channel.settle(request, reply, control::document_id(self), settle_ms(ctx.global_style().animation_time));
        }
        let document = control::document_id(self);
        channel.captures.note_windows(&host, document);
        let finished = channel.captures.drain(craft::ui::runtime::motion::now(), document);
        control::finish_captures(self, &mut channel, finished);
        self.control = Some(channel);
    }

    /// Answers held confined `ui.accessTree` requests from the settled tree, filtered with each
    /// request's captured redaction context.
    fn poll_pending_access_trees(&mut self, ctx: &egui::Context, host: &WindowHost) {
        if self.pending_access_trees.is_empty() {
            return;
        }
        let Some(tree) = host.access_tree(egui::ViewportId::ROOT) else {
            host.keep_access_trees();
            ctx.request_repaint();
            return;
        };
        let base = control::access_tree_result(tree.update());
        // Paths may have been discovered by the frame that rendered the dialog after the request
        // was queued: refresh the redaction context at read time as well as the queued snapshot.
        let fresh = control::redaction_for(self);
        for pending in self.pending_access_trees.drain(..) {
            let mut result = base.clone();
            pending.redaction.apply(&mut result);
            fresh.apply(&mut result);
            let _ = pending.request.reply.send(craft::automation::control::result_reply(Ok(result)));
        }
    }

    /// The folders in force for this pass: the agent folders while input an agent queued is still
    /// to be handled, otherwise none (the person's own input).
    pub(crate) fn agent_scope(&self) -> Option<Arc<AutomationRoots>> {
        self.agent_input.as_ref().map(|input| input.roots.clone())
    }

    /// After a UI pass: once the window host has handled all the queued input, and one more frame
    /// has passed (a shortcut fires its command in the next frame's input), the agent folders are
    /// no longer in force.
    pub(crate) fn settle_agent_input(&mut self, ctx: &egui::Context) {
        let Some(input) = self.agent_input.as_mut() else { return };
        if !WindowHost::of(ctx).injected_idle() {
            input.idle_since = None;
            return;
        }
        let frame = ctx.cumulative_frame_nr();
        match input.idle_since {
            None => {
                input.idle_since = Some(frame);
                ctx.request_repaint();
            }
            Some(since) if frame > since => self.agent_input = None,
            Some(_) => {}
        }
    }

    /// Lets agents into this window while the ArtCraft Launcher's switch names DeckCraft
    /// ([`crate::agents`]): their requests, the input they queue and the files the window opens and
    /// saves for them stay inside the agent folders.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_agents(&mut self, agents: crate::agents::Agents) {
        self.agents = Some(Box::new(agents));
    }

    /// Polls input after each pass and issues captures only after the accepted layout.
    /// A rerun contributes no capture settling pass or issue.
    pub(crate) fn issue_captures(&mut self, ui: &mut egui::Ui) {
        let Some(mut channel) = self.control.take() else { return };
        let host = WindowHost::of(ui.ctx());
        // PLAN: plan error: input polling belongs at UI pass end, not in the logic phase specified by writer note 1
        channel.poll_input(&host);
        if frame::will_rerun(ui.ctx()) {
            self.control = Some(channel);
            return;
        }
        let document = control::document_id(self);
        channel.captures.note_windows(&host, document);
        channel.captures.note_pass();
        let finished = channel.captures.issue(&host, craft::ui::runtime::motion::now(), document);
        control::finish_captures(self, &mut channel, finished);
        // A capture settles over passes and waits out its delay, and the renderer reads an issued one back as it submits
        // a later frame; an idle window would draw no more of them.
        if channel.captures.any_unissued() || channel.captures.any_pending() {
            ui.ctx().request_repaint();
        }
        self.control = Some(channel);
    }
}
