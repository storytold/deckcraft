//! Size, position and accessible descriptions of the selected shapes.

use craft::behavior::Mixed;
use craft::i18n::Word;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::form::Field;
use craft::ui::pickers::Select;
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use craft::ui::sections::Section;
use craft::ui::text::{AltText, AltTextField, NumberField, StepArrows};
use deckcraft_geom::Unit;
use egui::Ui;
use serde_json::json;

use crate::SlideApp;
use crate::panels::run;

/// Shows size, rotation, scale, position and alt text in the user's measurement units.
pub(super) fn tab(app: &mut SlideApp, ui: &mut Ui, sh: &deckcraft_model::Shape, uid: u64) {
    let Some(state) = app.session.active() else { return };
    let selected = state.selected_shapes();
    let single = selected.len() == 1;
    let x = deckcraft_engine::cmd::xfrm_of(&state.doc, &state.selection, sh);
    // Agreement is independent: [a, b] and [true, true] must keep the shared decorative flag.
    let text = if selected.iter().all(|shape| shape.descr == sh.descr) { Mixed::Same(sh.descr.clone()) } else { Mixed::Mixed };
    let decorative = if selected.iter().all(|shape| shape.decorative == sh.decorative) { Mixed::Same(sh.decorative) } else { Mixed::Mixed };
    let alt = AltText::parts(text, decorative);
    let shown = match app.session.prefs.units {
        Unit::Inches => UnitKind::Inches,
        Unit::Centimeters => UnitKind::Centimetres,
        Unit::Points => UnitKind::Points,
        Unit::Pixels => UnitKind::Pixels,
    };
    let lengths = LengthUnits::new(UnitKind::Points, shown, 96.0);
    let (base_w, base_h) = *app.format_pane.scale_base.entry((uid, sh.id.0)).or_insert((x.w, x.h));
    let locked = app.format_pane.lock_aspect;

    Section::fixed(Word::plain(tl!("Size"))).id_salt((uid, sh.id.0, "size")).show(ui, |ui, _| {
        for (label, value, key) in [("Height", x.h, "h"), ("Width", x.w, "w")] {
            if let Some(value) = number(ui, label, value, Some(lengths), UnitKind::Points, true) {
                let mut params = json!({key: value});
                if locked {
                    params["lockAspect"] = json!(true);
                }
                run(app, "shape.resize", params);
            }
        }
        if let Some(value) = number(ui, "Rotation", x.rot, None, UnitKind::Degrees, true) {
            run(app, "shape.rotate", json!({"deg": value}));
        }
        for (label, value, base, key) in [("Scale Height", x.h, base_h, "h"), ("Scale Width", x.w, base_w, "w")] {
            let percent = if base > 0.0 { value / base * 100.0 } else { 100.0 };
            if let Some(value) = number(ui, label, percent, None, UnitKind::Percent, single) {
                let mut params = json!({key: base * value / 100.0});
                if locked {
                    params["lockAspect"] = json!(true);
                }
                run(app, "shape.sizePosition", params);
            }
        }
        if let Some(value) = Checkbox::new(Bind::given(locked)).label(Word::plain(tl!("Lock aspect ratio"))).show(ui).events.committed() {
            app.format_pane.lock_aspect = *value;
        }
    });
    Section::fixed(Word::plain(tl!("Position"))).id_salt((uid, sh.id.0, "position")).show(ui, |ui, _| {
        let entries = [Entry::new(false, Word::plain(tl!("Top Left Corner"))), Entry::new(true, Word::plain(tl!("Center")))];
        let mut origin = Field::new(Word::plain(tl!("From")))
            .enabled(single)
            .show(ui, |ui, _| Select::new(Word::plain(tl!("From")), Bind::given(single && app.format_pane.centre_origin), &entries).show(ui));
        if let Some(value) = origin.settle(|_, out| out.events.committed().copied()).flatten() {
            app.format_pane.centre_origin = value;
        }
        let (dx, dy) = if single && app.format_pane.centre_origin { (x.w / 2.0, x.h / 2.0) } else { (0.0, 0.0) };
        for (label, value, offset, key) in [("Horizontal", x.x + dx, dx, "x"), ("Vertical", x.y + dy, dy, "y")] {
            if let Some(value) = number(ui, label, value, Some(lengths), UnitKind::Points, true) {
                run(app, "shape.move", json!({key: value - offset}));
            }
        }
    });
    Section::fixed(Word::plain(tl!("Alt Text"))).id_salt((uid, sh.id.0, "altText")).show(ui, |ui, _| {
        if let Some(value) = AltTextField::new(Word::plain(tl!("Alt text")), Bind::given(alt.clone())).show(ui).events.committed() {
            let mut params = json!({});
            if let Mixed::Same(text) = &value.text {
                params["text"] = json!(text);
            }
            if let Mixed::Same(decorative) = value.decorative {
                params["decorative"] = json!(decorative);
            }
            // PLAN: plan error: dialogs-w12 must preserve omitted shape.altText parts; shell-w9 owns the mixed-selection regression.
            run(app, "shape.altText", params);
        }
    });
}

fn number(ui: &mut Ui, label: &'static str, value: f64, lengths: Option<LengthUnits>, unit: UnitKind, enabled: bool) -> Option<f64> {
    let mut output = Field::new(Word::plain(label)).enabled(enabled).show(ui, |ui, _| {
        let binding = Bind::given(Some(value));
        let field = match lengths {
            Some(lengths) => NumberField::length(Word::plain(label), binding, lengths),
            None => NumberField::new(Word::plain(label), binding).unit_kind(unit),
        };
        field.step_arrows(StepArrows::Trailing).show(ui)
    });
    output.settle(|_, out| out.events.committed().copied().flatten()).flatten()
}
