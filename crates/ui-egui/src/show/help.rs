use super::Show;
use craft::behavior::ColumnWidth;
use craft::theme::Mode;
use craft::ui::buttons::Button;
use craft::ui::contract::{Gap, Pad, Props as _, Scroll, Show as _, ShowContainer as _, Sizing, ThemeScope};
use craft::ui::display::{Shade, Text};
use craft::ui::layout::{CellAlign, RowAlign};
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::runtime::env::{Env, Word};
use craft::ui::style::{SurfaceKind, TypeRole};
use egui::{Rect, Sense, Ui, UiBuilder, pos2, vec2};

struct ShortcutEntry {
    key: &'static str,
    label: &'static str,
}

struct ShortcutGroup {
    heading: &'static str,
    entries: &'static [ShortcutEntry],
}

const LEFT_GROUPS: &[ShortcutGroup] = &[
    ShortcutGroup {
        heading: "Navigation",
        entries: &[
            ShortcutEntry { key: "→ / ↓ / Space / PageDown / N", label: "Next slide or step" },
            ShortcutEntry { key: "← / ↑ / PageUp / P", label: "Previous slide or step" },
            ShortcutEntry { key: "Click / Right-click", label: "Next / previous slide or step" },
            ShortcutEntry { key: "Home / End", label: "First / last slide" },
            ShortcutEntry { key: "0–9, Enter", label: "Go to slide number" },
            ShortcutEntry { key: "Backspace", label: "Erase digit or go back" },
            ShortcutEntry { key: "G", label: "All slides grid" },
            ShortcutEntry { key: "Z", label: "Zoom in or reset" },
        ],
    },
    ShortcutGroup {
        heading: "Screen & Pointer",
        entries: &[
            ShortcutEntry { key: "B / .", label: "Black screen" },
            ShortcutEntry { key: "W / ,", label: "White screen" },
            ShortcutEntry { key: "Cmd/Ctrl+P", label: "Pen pointer" },
            ShortcutEntry { key: "Cmd/Ctrl+L", label: "Laser pointer" },
            ShortcutEntry { key: "Cmd/Ctrl+A", label: "Arrow pointer" },
            ShortcutEntry { key: "E", label: "Erase ink" },
        ],
    },
];

const RIGHT_GROUPS: &[ShortcutGroup] = &[
    ShortcutGroup {
        heading: "Presenter & Notes",
        entries: &[
            ShortcutEntry { key: "T", label: "Pause or resume timer" },
            ShortcutEntry { key: "R", label: "Reset timer" },
            ShortcutEntry { key: "[ / ]", label: "Smaller / larger speaker notes" },
        ],
    },
    ShortcutGroup {
        heading: "Help & Exit",
        entries: &[
            ShortcutEntry { key: "F1 / ?", label: "Toggle keyboard shortcuts" },
            ShortcutEntry { key: "Esc", label: "Close overlay, grid, zoom, or end show" },
            ShortcutEntry { key: "-", label: "Back out or end show" },
        ],
    },
];

const MAX_CARD_WIDTH: f32 = 680.0;
const MAX_CARD_HEIGHT: f32 = 480.0;

/// Draws the in-show keyboard shortcut overlay over `room` and closes it on outside click or Close.
pub(super) fn show(ui: &mut Ui, show: &mut Show, room: Rect, now: f64) {
    if show_overlay(ui, room) {
        show.set_help_open(false, now);
    }
}

/// Draws the keyboard shortcut overlay over `room` and returns whether the user asked to close it.
pub(super) fn show_overlay(ui: &mut Ui, room: Rect) -> bool {
    let margin = Env::of(ui).tokens.space.pad.roomy;
    let max_w = (room.width() - 2.0 * margin).max(0.0);
    let max_h = (room.height() - 2.0 * margin).max(0.0);
    let card_rect = Rect::from_center_size(room.center(), vec2(max_w.min(MAX_CARD_WIDTH), max_h.min(MAX_CARD_HEIGHT)));
    let mut close = false;

    let mut backdrop_ui = ui.new_child(UiBuilder::new().id_salt("show.help.scrim").max_rect(room));
    // Match the show's dark surface in every theme while keeping all colours and metrics token-driven.
    Stack::new().id_salt("show.help.backdrop").fill().theme(ThemeScope::new().mode(Mode::Dark)).surface(SurfaceKind::Scrim).show_at(
        &mut backdrop_ui,
        room,
        |_, _| {},
    );
    // Only the bands outside the card dismiss the overlay, so clicks on the card or Close stay inside.
    let outside = [
        Rect::from_min_max(room.min, pos2(room.max.x, card_rect.min.y)),
        Rect::from_min_max(pos2(room.min.x, card_rect.max.y), room.max),
        Rect::from_min_max(pos2(room.min.x, card_rect.min.y), pos2(card_rect.min.x, card_rect.max.y)),
        Rect::from_min_max(pos2(card_rect.max.x, card_rect.min.y), pos2(room.max.x, card_rect.max.y)),
    ];
    for (index, band) in outside.into_iter().enumerate() {
        if band.is_positive() && backdrop_ui.interact(band, backdrop_ui.scope_id().with(("outside", index)), Sense::click()).clicked() {
            close = true;
        }
    }

    let mut card_ui = ui.new_child(UiBuilder::new().id_salt("show.help.card").max_rect(card_rect));
    // Absorb clicks on empty space inside the card so they do not fall through to the slide behind it.
    let _ = card_ui.interact(card_rect, card_ui.scope_id().with("shield"), Sense::click());
    Stack::new()
        .id_salt("show.help.panel")
        .label(Word::plain(tl!("Keyboard shortcuts")))
        .fill()
        .theme(ThemeScope::new().mode(Mode::Dark))
        .surface(SurfaceKind::Popup)
        .pad(Pad::Roomy)
        .gap(Gap::Section)
        .scroll(Scroll::vertical())
        .header(|ui, _| {
            Row::new().fill_width().align(RowAlign::SpaceBetween).show(ui, |ui, _| {
                Text::new(Word::plain(tl!("Keyboard shortcuts"))).role(TypeRole::Heading).show(ui);
                if Button::new(Word::plain(tl!("Close"))).show(ui).clicked() {
                    close = true;
                }
            });
        })
        .footer(|ui, _| {
            Text::new(Word::plain(tl!("Press F1, ?, Esc, or click outside to close."))).shade(Shade::Muted).show(ui);
        })
        .show_at(&mut card_ui, card_rect, |ui, _| {
            const COLUMNS: [ColumnWidth; 2] = [ColumnWidth::fill(1.0), ColumnWidth::fill(1.0)];
            Grid::new(&COLUMNS).cells(CellAlign::Top).gap(Gap::Section).sizing(Sizing::FillWidth).show(ui, |ui, _| {
                shortcut_column(ui, LEFT_GROUPS);
                shortcut_column(ui, RIGHT_GROUPS);
            });
        });

    close
}

fn shortcut_column(ui: &mut Ui, groups: &[ShortcutGroup]) {
    Stack::new().fill_width().gap(Gap::Section).show(ui, |ui, _| {
        for group in groups {
            shortcut_group(ui, group);
        }
    });
}

fn shortcut_group(ui: &mut Ui, group: &ShortcutGroup) {
    const ROW_COLUMNS: [ColumnWidth; 2] = [ColumnWidth::Content, ColumnWidth::fill(1.0)];
    Stack::new().fill_width().gap(Gap::Tight).show(ui, |ui, _| {
        Text::new(Word::plain(tl!(group.heading))).role(TypeRole::BodyStrong).show(ui);
        Grid::new(&ROW_COLUMNS).cells(CellAlign::Top).gap(Gap::Item).sizing(Sizing::FillWidth).show(ui, |ui, _| {
            for entry in group.entries {
                Text::new(Word::plain(tl!(entry.key))).role(TypeRole::BodyStrong).show(ui);
                Text::new(Word::plain(tl!(entry.label))).shade(Shade::Muted).show(ui);
            }
        });
    });
}
