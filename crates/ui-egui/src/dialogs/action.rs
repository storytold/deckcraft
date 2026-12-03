use craft::behavior::{Selection, SelectionChange, keyed};
use craft::ui::contract::{Bind, CollectionEvent, Props as _, SelectMode, ShowCollection as _, Sizing};
use craft::ui::dialog::DialogHost;
use craft::ui::list::{List, ListRow};
use craft::ui::patterns::form_dialogs::{
    DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult, ParamTab,
};
use deckcraft_model::text::{Action, Hyperlink};
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;

/// Opens both action tabs over the first selected shape's settings, on Mouse Over when `params.tab` is `hover`.
pub(crate) fn open(app: &SlideApp, ctx: &Context, params: &Value) -> HostedParamDialog {
    let tab = usize::from(params.get("tab").and_then(Value::as_str) == Some("hover"));
    let state = app.session.active();
    let shape = state.and_then(|s| s.selected_shapes().first().copied());
    let slides: Vec<_> = state
        .into_iter()
        .flat_map(|s| s.doc.slides.iter().enumerate())
        .map(|(i, slide)| (slide.id, format!("{}. {}", i + 1, slide.title())))
        .collect();
    let shows: Vec<_> = state.into_iter().flat_map(|s| s.doc.custom_shows.iter()).map(|show| show.name.clone()).collect();
    let mut fields = DialogFields::new();
    for (on, link) in [("click", shape.and_then(|s| s.click.as_ref())), ("hover", shape.and_then(|s| s.hover.as_ref()))] {
        seed(&mut fields, on, link, &slides, &shows);
    }
    fields.set("opening", FieldValue::Json(json!({"click": tab_values(&fields, "click"), "hover": tab_values(&fields, "hover")})));
    let tabs = vec![
        ParamTab::new("Mouse Click", rows("click", "Action on click", &slides, &shows)),
        ParamTab::new("Mouse Over", rows("hover", "Action on mouse over", &slides, &shows)),
    ];
    let opening = Param::custom("opening", "", |ui, _, _| ui.allocate_response(egui::Vec2::ZERO, egui::Sense::hover())).shown(false);
    HostedParamDialog::new(ctx, "action", fields, move |fields| {
        ParamDialog::new("action", craft::i18n::Word::plain("Action Settings"), vec![opening.clone()])
            .tabs(tabs.clone())
            .values(Bind::bound(fields))
            .layout(ParamLayout::Document)
            .caption_column(true)
    })
    .tab(tab)
}

fn seed(fields: &mut DialogFields, on: &str, link: Option<&Hyperlink>, slides: &[(deckcraft_model::SlideId, String)], shows: &[String]) {
    let mut kind = "link";
    let mut target = "next";
    let mut slide = 0;
    let mut url = "https://";
    let mut show = shows.first().map_or("", String::as_str);
    let mut path = "";
    match link.map(|link| &link.action) {
        None => kind = "none",
        Some(Action::NextSlide) => {}
        Some(Action::PreviousSlide) => target = "previous",
        Some(Action::FirstSlide) => target = "first",
        Some(Action::LastSlide) => target = "last",
        Some(Action::LastViewed) => target = "lastViewed",
        Some(Action::EndShow) => target = "endShow",
        Some(Action::PlayMedia) => kind = "playMedia",
        Some(Action::Url { url: value }) => {
            target = "url";
            url = value;
        }
        Some(Action::Slide { slide: id }) => {
            target = "slide";
            slide = slides.iter().position(|(slide, _)| slide == id).unwrap_or(0);
        }
        Some(Action::CustomShow { name, .. }) => {
            target = "customShow";
            show = name;
        }
        Some(Action::Program { path: value }) => {
            kind = "program";
            path = value;
        }
    }
    for (key, value) in [("kind", kind), ("target", target), ("url", url), ("show", show), ("path", path)] {
        fields.set(format!("{on}.{key}"), value);
    }
    fields.set(format!("{on}.slide"), slide as i64);
    fields.set(format!("{on}.highlight"), link.is_none_or(|link| link.highlight_click));
}

fn options<const N: usize>(values: [(&'static str, &'static str); N]) -> Vec<(String, craft::ui::runtime::env::Label)> {
    values.into_iter().map(|(key, label)| (key.into(), label.into())).collect()
}

fn rows(on: &str, caption: &str, slides: &[(deckcraft_model::SlideId, String)], shows: &[String]) -> Vec<Param> {
    let key = |name| format!("{on}.{name}");
    let linked = |row: Param, target: &str| row.visible_when(key("kind"), "link").visible_when(key("target"), target);
    vec![
        Param::new(
            key("kind"),
            caption.to_owned(),
            ParamKind::radio(
                options([("none", "None"), ("link", "Hyperlink to:"), ("program", "Run program:"), ("playMedia", "Play the shape's media")]),
                None,
            ),
        ),
        Param::new(
            key("target"),
            "",
            ParamKind::choice(
                options([
                    ("next", "Next Slide"),
                    ("previous", "Previous Slide"),
                    ("first", "First Slide"),
                    ("last", "Last Slide"),
                    ("lastViewed", "Last Slide Viewed"),
                    ("endShow", "End Show"),
                    ("customShow", "Custom Show…"),
                    ("slide", "Slide…"),
                    ("url", "URL…"),
                ]),
                Some("next".into()),
            ),
        )
        .under_option("link")
        .enabled_when(key("kind"), "link"),
        linked(pick_list(key("slide"), "Slide", slides.iter().map(|(_, label)| label.clone()).collect(), true), "slide"),
        linked(Param::new(key("url"), craft::i18n::Word::plain("Address:"), ParamKind::text("https://")), "url"),
        linked(pick_list(key("show"), "Custom show", shows.to_vec(), false), "customShow"),
        linked(
            Param::read_only_text(key("noShows"), "", "This presentation has no custom shows.").full_width().shown(shows.is_empty()),
            "customShow",
        ),
        Param::new(key("path"), craft::i18n::Word::plain("Program:"), ParamKind::text("")).visible_when(key("kind"), "program"),
        Param::new(key("highlight"), craft::i18n::Word::plain("Highlight click"), ParamKind::bool(true)),
    ]
}

fn pick_list(key: String, label: &'static str, names: Vec<String>, indexed: bool) -> Param {
    let draw_key = key.clone();
    let rows: Vec<_> = names.into_iter().enumerate().collect();
    Param::custom(key, label, move |ui, fields, _| {
        let mut picked = if indexed {
            fields.int(&draw_key).and_then(|i| usize::try_from(i).ok()).filter(|i| *i < rows.len())
        } else {
            rows.iter().position(|(_, name)| fields.text(&draw_key) == Some(name.as_str()))
        };
        let selection = picked.map(Selection::single).unwrap_or_default();
        // PLAN: plan error: the framework has no token for the action slide list's maximum height.
        let out = List::new(label).select(SelectMode::Single).sizing(Sizing::Content).selection(Bind::given(selection)).show_items(
            ui,
            &keyed(&rows, |(i, _)| *i).with_text(|(_, name)| std::borrow::Cow::Borrowed(name.as_str())),
            &mut |i, _| ListRow::new(rows[*i].1.clone()),
        );
        for event in out.events {
            if let CollectionEvent::Selection { change, .. } = event {
                picked = match change {
                    SelectionChange::Set(keys) => keys.last().copied(),
                    SelectionChange::Toggle(i) => (picked != Some(i)).then_some(i),
                    SelectionChange::Clear => None,
                    _ => continue,
                };
                if let Some(i) = picked.filter(|i| *i < rows.len()) {
                    if indexed {
                        fields.set(&draw_key, i as i64);
                    } else {
                        fields.set(&draw_key, rows[i].1.clone());
                    }
                } else {
                    fields.remove(&draw_key);
                }
            }
        }
        out.response
    })
}

fn tab_values(fields: &DialogFields, on: &str) -> Value {
    let key = |name| format!("{on}.{name}");
    json!({
        "kind": fields.text(&key("kind")).unwrap_or("none"),
        "target": fields.text(&key("target")).unwrap_or("next"),
        "slide": fields.int(&key("slide")).unwrap_or(0),
        "url": fields.text(&key("url")).unwrap_or("https://"),
        "show": fields.text(&key("show")).unwrap_or(""),
        "path": fields.text(&key("path")).unwrap_or(""),
        "highlight": fields.bool(&key("highlight")).unwrap_or(true),
    })
}

/// Applies every edited tab without replacing the other tab's action.
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let Some(FieldValue::Json(opening)) = result.fields.get("opening") else {
        return Err("Action Settings: missing opening values".into());
    };
    for on in ["click", "hover"] {
        let values = tab_values(&result.fields, on);
        if opening.get(on) == Some(&values) {
            continue;
        }
        let kind = values["kind"].as_str().unwrap_or("none");
        let action = if kind == "link" { values["target"].as_str().unwrap_or("next") } else { kind };
        let mut params = json!({"on": on, "action": action, "highlight": values["highlight"]});
        match action {
            "url" => params["url"] = values["url"].clone(),
            "slide" => params["slide"] = values["slide"].clone(),
            "customShow" => params["show"] = values["show"].clone(),
            "program" => params["path"] = values["path"].clone(),
            _ => {}
        }
        app.run("shape.action", params)?;
    }
    Ok(())
}
