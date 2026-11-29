use craft::automation::screenshot::settle_ms;
use craft::ui::runtime::{frame, windows::WindowHost};

use super::SlideApp;
use crate::control;

impl SlideApp {
    /// Drains requests between injected gestures, once a frame before its input: a request is input, which enters a
    /// frame's first pass only, and the command states the frame's passes show are taken after it ran.
    pub(crate) fn drain_control(&mut self, ctx: &egui::Context) {
        let Some(mut channel) = self.control.take() else { return };
        let host = WindowHost::of(ctx);
        if host.injected_idle() {
            channel.poll_access_trees(ctx);
        }
        while host.injected_idle() {
            let Some(request) = channel.next_request() else { break };
            let reply = control::handle(self, ctx, &request);
            channel.settle(request, reply, control::document_id(self), settle_ms(ctx.global_style().animation_time));
        }
        let document = control::document_id(self);
        channel.captures.note_windows(&host, document);
        let finished = channel.captures.drain(craft::ui::runtime::motion::now(), document);
        control::finish_captures(self, &mut channel, finished);
        self.control = Some(channel);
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
