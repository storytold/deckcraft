//! Missing-font notices and the transient Record toast shown over the window's bottom edge.

use egui::{Align2, CornerRadius, Margin, Stroke, vec2};

use crate::SlideApp;
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};

/// How long a non-sticky toast stays, in milliseconds.
const SHOW_MS: f64 = 8000.0;

/// A transient notice at the bottom of the window.
pub struct Toast {
    pub text: String,
    pub at: f64,
    /// Stays until closed: a failure that must not scroll away unseen.
    pub sticky: bool,
}

/// The notice for fonts a presentation uses that aren't installed, or `None` when all are.
pub fn missing_fonts_message(fonts: &[String]) -> Option<String> {
    let names = match fonts {
        [] => return None,
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b} and {c}"),
        [a, b, c, rest @ ..] => format!("{a}, {b}, {c} and {} more", rest.len()),
    };
    let (it, them) = if fonts.len() == 1 { ("isn't", "it") } else { ("aren't", "them") };
    Some(format!("{names} {it} installed on this computer. Text that uses {them} is shown in a similar font."))
}

/// Notify about the active presentation's missing fonts, once per opened document.
pub fn note_missing_fonts(app: &mut SlideApp) {
    let Some(d) = app.session.active() else { return };
    if !app.fonts_noted.insert(d.uid) {
        return;
    }
    if let Some(text) = missing_fonts_message(&d.missing_fonts) {
        app.notify(text);
    }
}
/// Show `text` for a few seconds, unless a sticky notice is up. A transient note then waits
/// behind the failure the user must read, so it is not lost unseen. Returns `false` only when
/// that waiting queue is full; the caller can then keep the notice in the notice center.
pub(crate) fn note(app: &mut SlideApp, text: impl Into<String>) -> bool {
    let text = text.into();
    if app.toast.as_ref().is_some_and(|t| t.sticky) {
        if app.toast_queue.contains(&text) {
            return true;
        }
        if app.toast_queue.len() < 8 {
            app.toast_queue.push(text);
            return true;
        }
        return false;
    }
    app.toast = Some(Toast { text, at: crate::now_ms(), sticky: false });
    true
}

/// Show the notice that waited behind a sticky one, oldest first.
pub(crate) fn show_queued(app: &mut SlideApp) {
    if app.toast.is_some() || app.toast_queue.is_empty() {
        return;
    }
    let text = app.toast_queue.remove(0);
    app.toast = Some(Toast { text, at: crate::now_ms(), sticky: false });
}

/// Render and dismiss the active toast without disturbing the document.
pub fn show(app: &mut SlideApp, ctx: &egui::Context) {
    let Some(toast) = &app.toast else {
        let queued = !app.toast_queue.is_empty();
        show_queued(app);
        if queued {
            ctx.request_repaint();
        }
        return;
    };
    if !toast.sticky && crate::now_ms() - toast.at > SHOW_MS {
        let queued = !app.toast_queue.is_empty();
        app.toast = None;
        show_queued(app);
        if queued {
            ctx.request_repaint();
        }
        return;
    }
    let t = Tokens::get(ctx);
    let text = toast.text.clone();
    let sticky = toast.sticky;
    let at = toast.at;
    let notice_key = egui::Id::unique("toast_announced");
    let new_notice = ctx.data_mut(|d| {
        let seen = d.get_temp::<(String, f64)>(notice_key).is_some_and(|(old, old_at)| old == text && old_at == at);
        if !seen {
            d.insert_temp(notice_key, (text.clone(), at));
        }
        !seen
    });
    if new_notice {
        craft::ui::runtime::access::announce(
            ctx,
            &text,
            if sticky { craft::ui::contract::Politeness::Assertive } else { craft::ui::contract::Politeness::Polite },
        );
    }
    let mut close = false;
    egui::Area::new(egui::Id::unique("toast")).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -44.0)).order(egui::Order::Foreground).show(ctx, |ui| {
        egui::Frame::NONE
            .fill(t.card)
            .stroke(Stroke::new(1.0, t.card_border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(14, 10))
            .shadow(egui::epaint::Shadow { offset: [0, 2], blur: 8, spread: 0, color: t.shadow })
            .show(ui, |ui| {
                ui.set_max_width(520.0);
                ui.horizontal(|ui| {
                    let label = ui.add(egui::Label::new(egui::RichText::new(&text).font(theme::font(13.0)).color(t.text)).wrap());
                    let role = if sticky { egui::Role::Alert } else { egui::Role::Status };
                    label.widget_info(|| egui::WidgetInfo::labeled(role, true, &text));
                    let (r, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), egui::Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Close"));
                    if resp.hovered() {
                        ui.painter().rect_filled(r, CornerRadius::same(4), t.hover);
                    }
                    icons::paint(ui.painter(), r.shrink(3.0), Icon::Close, t.text_dim, false);
                    if resp.on_hover_text("Close").clicked() {
                        close = true;
                    }
                });
            });
    });
    if close {
        let queued = !app.toast_queue.is_empty();
        app.toast = None;
        show_queued(app);
        if queued {
            ctx.request_repaint();
        }
    } else {
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use craft::ui::runtime::env::WindowKey;

    use super::*;

    #[test]
    fn notices_that_overflow_the_sticky_queue_stay_visible() {
        let mut h = crate::test_harness::harness(crate::Session::with_new(), crate::Services::default());
        h.run_steps(2);
        let app = h.state_mut();
        app.toast = Some(Toast { text: "Microphone unavailable".into(), at: crate::now_ms(), sticky: true });
        for i in 0..8 {
            app.toast_queue.push(format!("queued {i}"));
        }
        app.notify("the file could not be opened");
        h.run_steps(2);
        let cards = craft::ui::runtime::toast::cards(&h.ctx, &WindowKey::main());
        assert!(
            cards.iter().any(|card| card.toast.title.as_ref().is_some_and(|title| title.as_str() == "the file could not be opened")),
            "the overflow reached the notice center: {cards:?}"
        );
        assert_eq!(h.state().toast.as_ref().map(|toast| toast.text.as_str()), Some("Microphone unavailable"), "the sticky failure stays up");
    }
}
