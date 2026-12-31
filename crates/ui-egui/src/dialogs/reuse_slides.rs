use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::Path;

use craft::behavior::{ColumnKey, DisplayOrder, ItemSource};
use craft::i18n::Word;
use craft::theme::ControlSize;
use craft::ui::buttons::Button;
use craft::ui::contract::{
    Bind, CollectionEvent, ColumnSpec, Props as _, Remember as _, Show as _, ShowCollection as _, ShowContainer as _, Sizing, SweepApply, SweepStep,
    ToggleColumn, clicked,
};
use craft::ui::dialog::DialogHost;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::{List, ListRow, ToggleCell, ToggleState};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::runtime::env::{Env, Label};
use serde_json::Value;

const CHECK: ColumnKey = ColumnKey::new("check");

struct SlideRows<'a> {
    rows: &'a [(usize, String)],
    ticked: &'a BTreeSet<usize>,
}

impl DisplayOrder<usize> for SlideRows<'_> {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, at: usize) -> usize {
        self.rows[at].0
    }

    fn index_of(&self, key: &usize) -> Option<usize> {
        self.rows.iter().position(|(index, _)| index == key)
    }

    fn text(&self, at: usize) -> Option<Cow<'_, str>> {
        self.rows.get(at).map(|(_, text)| Cow::Borrowed(text.as_str()))
    }
}

impl ItemSource<usize> for SlideRows<'_> {
    fn toggled(&self, at: usize, column: &ColumnKey) -> bool {
        *column == CHECK && self.rows.get(at).is_some_and(|(index, _)| self.ticked.contains(index))
    }
}

fn ticked(fields: &DialogFields) -> BTreeSet<usize> {
    let Some(values) = fields.list("ticked") else { return BTreeSet::new() };
    values
        .iter()
        .filter_map(|value| {
            let number = match value {
                FieldValue::Int(value) => return usize::try_from(*value).ok(),
                FieldValue::Number(value) => *value,
                FieldValue::Json(value) => value.as_f64()?,
                _ => return None,
            };
            (number.is_finite() && number.fract() == 0.0 && number >= 0.0 && number < usize::MAX as f64).then_some(number as usize)
        })
        .collect()
}

fn ticked_value(indices: &BTreeSet<usize>) -> FieldValue {
    FieldValue::List(indices.iter().filter_map(|index| i64::try_from(*index).ok().map(FieldValue::Int)).collect())
}

/// Opens a checklist over the source snapshot read by the file-opening command.
pub(crate) fn open(_app: &crate::SlideApp, ctx: &egui::Context, params: &Value) -> HostedParamDialog {
    let path = params.get("path").and_then(Value::as_str).unwrap_or_default();
    let name = Path::new(path).file_name().map(|name| name.to_string_lossy()).unwrap_or(Cow::Borrowed(path));
    let heading = Env::of_root(ctx).words.get(Word::plain("Insert slides from {name} after the current slide:")).replace("{name}", &name);
    let slides: Vec<_> = params
        .get("slides")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|slide| {
            Some((
                usize::try_from(slide.get("index")?.as_u64()?).ok()?,
                slide.get("title").and_then(Value::as_str).unwrap_or_default().trim().to_owned(),
            ))
        })
        .collect();
    let indices = slides.iter().map(|(index, _)| *index).collect();
    let source = params.get("source").cloned().unwrap_or_default();
    let keep = params.get("keep").and_then(Value::as_bool).unwrap_or(false);
    let fields = DialogFields::from_pairs([
        ("ticked", ticked_value(&indices)),
        ("source", FieldValue::Json(source.clone())),
        ("keep", FieldValue::Bool(keep)),
    ]);
    let checklist = Param::custom("ticked", Word::plain("Slides"), move |ui, fields, _| {
        Stack::new()
            .show(ui, |ui, cx| {
                let mut picked = ticked(fields);
                let mut changed = false;
                Row::new().show(ui, |ui, _| {
                    if clicked(&Button::new(Word::plain(tl!("Select All"))).size(ControlSize::Sm).show(ui)) {
                        let all = slides.iter().map(|(index, _)| *index).collect();
                        changed |= picked != all;
                        picked = all;
                    }
                    if clicked(&Button::new(Word::plain(tl!("Select None"))).size(ControlSize::Sm).show(ui)) {
                        changed |= !picked.is_empty();
                        picked.clear();
                    }
                });
                let env = Env::of(ui);
                let untitled = env.words.get(Word::plain("(no title)"));
                let rows: Vec<_> = slides
                    .iter()
                    .map(|(index, title)| (*index, format!("{}  {}", index + 1, if title.is_empty() { untitled.as_ref() } else { title.as_str() })))
                    .collect();
                let source = SlideRows { rows: &rows, ticked: &picked };
                // As wide as the longest title, so the dialog shows every title whole.
                let out = List::<usize>::new(Word::plain("Slides"))
                    .sizing(Sizing::Content)
                    .max_rows(8)
                    .columns(vec![ColumnSpec::toggle(CHECK, Label::Empty, ToggleColumn::sweepable())])
                    .header(false)
                    .show_items(ui, &source, &mut |key, icx| {
                        ListRow::new(rows[icx.at].1.clone()).cells(icx.cells()).toggle(ToggleCell::check(
                            CHECK,
                            ToggleState::of(picked.contains(key)),
                            "{row}",
                        ))
                    });
                for event in out.events {
                    let CollectionEvent::Toggle(edit) = event else { continue };
                    if let Some(SweepStep::Flip(toggle) | SweepStep::Restore(toggle)) = cx.keep::<SweepApply>().feed(&edit) {
                        if toggle.on {
                            changed |= picked.insert(toggle.key);
                        } else {
                            changed |= picked.remove(&toggle.key);
                        }
                    }
                }
                if changed {
                    fields.set("ticked", ticked_value(&picked));
                }
            })
            .output
    })
    .full_width();
    // The rows are built on each pass, so their translated labels follow a language switch.
    HostedParamDialog::new(ctx, "reuseSlides", fields, move |fields| {
        let rows = vec![
            Param::read_only_text("heading", "", heading.clone()).full_width(),
            checklist.clone(),
            Param::custom("source", "", |ui, _, _| ui.response()).opens_with(FieldValue::Json(source.clone())).shown(false),
            Param::new("keep", Word::plain(tl!("Keep source formatting")), ParamKind::bool(keep)),
        ];
        ParamDialog::new("reuseSlides", Word::plain(tl!("Reuse Slides")), rows)
            .values(Bind::bound(fields))
            .layout(ParamLayout::Document)
            .caption_column(true)
            .ok_label(Word::plain(tl!("Insert")).into())
    })
}

/// Inserts the ticked source indices and returns any refusal to the held form.
pub(crate) fn finish(app: &mut crate::SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let picked: Vec<_> = ticked(&result.fields).into_iter().collect();
    if picked.is_empty() {
        return Err(tl!("Tick at least one slide to insert").to_owned());
    }
    let source = result.fields.get("source").ok_or(tl!("Missing source presentation"))?;
    let source = serde_json::to_value(source).map_err(|error| error.to_string())?;
    // PLAN: assumed fn reuse_slides(&mut self, source: &Value, keep: bool, picked: &[usize]) -> Result<(), String> (shell-w6)
    app.reuse_slides(&source, result.fields.bool("keep").unwrap_or(false), &picked)
}
