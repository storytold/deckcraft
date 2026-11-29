use craft::behavior::{DisplayOrder, ItemSource, Selection, SelectionChange};
use craft::host::{Host, PickRequest, Picked};
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, CollectionEvent, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, clicked};
use craft::ui::dialog::DialogHost;
use craft::ui::display::Text;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::{List, ListRow};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::runtime::env::{Env, Label};
use craft::ui::text::TextField;
use deckcraft_engine::cmd::insert::{album_check_item_count, album_check_picture_bytes, album_check_text, album_check_total_bytes};
use serde_json::{Value, json};

use crate::SlideApp;

craft::ui::words! {
    /// The sentences the album's custom rows write themselves; `{rot}`, `{brightness}` and `{contrast}` stand for the
    /// selected picture's values.
    struct AlbumWords {
        picture_status: template "photoAlbum.pictureStatus" = "Rotation {rot}°, brightness {brightness}, contrast {contrast}";
        text_box_status: "photoAlbum.textBoxStatus" = "Text boxes have no picture options";
        nothing_selected: "photoAlbum.nothingSelected" = "Select a picture to rotate it or change brightness and contrast";
        text_box_caption: "photoAlbum.textBoxCaption" = "Text box:";
    }
}

fn album_item_label(v: &Value) -> String {
    if let Some(text) = v.get("text").and_then(Value::as_str) {
        let text = text.trim();
        if text.is_empty() { "Text Box".to_string() } else { format!("Text: {text}") }
    } else {
        v.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("Picture").to_string()
    }
}

<<<<<<< HEAD
=======
fn pick_album_picture(app: &mut SlideApp) -> Option<Value> {
    let path = if let Some(pick) = app.services.pick_open.as_mut() {
        pick("picture")
    } else {
        app.set_status("Pass pictures to insert.photoAlbum");
        None
    };
    let path = path?;
    let loaded = if let Some(read) = app.services.read.as_ref() {
        match read(&path) {
            Ok(bytes) => bytes,
            Err(e) => {
                app.set_status(e);
                return None;
            }
        }
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(e) => {
                    app.set_status(format!("{path}: {e}"));
                    return None;
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            app.set_status("The web build inserts album pictures from data passed to insert.photoAlbum");
            return None;
        }
    };
    if loaded.is_empty() {
        app.set_status("That file is empty");
        return None;
    }
    if loaded.len() > 32 * 1024 * 1024 {
        app.set_status("That picture is larger than 32 MB");
        return None;
    }
    let name = std::path::Path::new(&path).file_name().and_then(std::ffi::OsStr::to_str).filter(|s| !s.is_empty()).unwrap_or("picture").to_string();
    Some(json!({"name": name, "data": deckcraft_engine::cmd::base64_encode(&loaded)}))
}

/// Draw an accessible album combo box, preserving its current/default selection and storing a
/// newly chosen key; the caller supplies the visible label.
fn album_choice(ui: &mut Ui, d: &mut Dialog, id: &str, name: &str, key: &str, default: &str, choices: &[(&str, &str)]) {
    let cur = d.get(key, default);
    let label = choices.iter().find(|(k, _)| *k == cur).map(|(_, l)| *l).unwrap_or(default);
    let opened = egui::ComboBox::from_id_salt(id).selected_text(label).width(220.0).show_ui(ui, |ui| {
        for (k, l) in choices {
            if ui.selectable_label(cur == *k, *l).clicked() {
                d.fields.insert(key.into(), (*k).to_string());
            }
        }
    });
    let access = name.to_string();
    let shown = label.to_string();
    opened.response.widget_info(move || {
        let mut info = egui::WidgetInfo::labeled(egui::Role::ComboBox, true, access.clone());
        info.current_text_value = Some(shown.clone());
        info
    });
}

>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
const ALBUM_THEMES: &[&str] = &["DeckCraft", "Harbor", "Ember", "Meadow", "Nocturne", "Paper", "Coral Reef", "Slate"];

fn current_theme(app: &SlideApp) -> String {
    app.session
        .active()
        .and_then(|d| d.doc.masters.first())
        .map(|m| m.theme.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "DeckCraft".into())
}

fn album_json_id(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn items(fields: &DialogFields) -> Result<Vec<Value>, String> {
    let value = fields.get("items").ok_or_else(|| "The picture list is invalid".to_string())?;
    serde_json::to_value(value).ok().and_then(|value| value.as_array().cloned()).ok_or_else(|| "The picture list is invalid".to_string())
}

fn selected(fields: &DialogFields, list: &[Value]) -> Option<usize> {
    fields.int("sel").and_then(|n| usize::try_from(n).ok()).filter(|i| *i < list.len())
}

fn is_picture(item: &Value) -> bool {
    item.get("data").is_some() || item.get("path").is_some()
}

struct AlbumRows<'a>(&'a [Value]);

impl DisplayOrder<usize> for AlbumRows<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn key(&self, at: usize) -> usize {
        at
    }

    fn index_of(&self, key: &usize) -> Option<usize> {
        (*key < self.0.len()).then_some(*key)
    }

    fn text(&self, at: usize) -> Option<std::borrow::Cow<'_, str>> {
        self.0.get(at).map(|item| album_item_label(item).into())
    }
}

impl ItemSource<usize> for AlbumRows<'_> {}

fn choice(key: &str, label: &str, default: &str, options: &[(&str, &str)]) -> Param {
    let options = options.iter().map(|(id, name)| ((*id).into(), Label::from((*name).to_string()))).collect();
    Param::new(key, Label::from(label.to_string()), ParamKind::choice(options, Some(default.into())))
}

/// Opens an album draft with caller data carried by hidden form rows.
pub(crate) fn open(app: &SlideApp, ctx: &egui::Context, params: &Value) -> HostedParamDialog {
    let mut fields = DialogFields::new();
    fields.set("items", FieldValue::Json(params.get("items").cloned().unwrap_or_else(|| json!([]))));
    fields.set("sel", 0_i64);
    fields.set("boxText", "Text Box");
    let theme = params.get("theme").and_then(Value::as_str).filter(|name| !name.is_empty()).map(str::to_string).unwrap_or_else(|| current_theme(app));
    fields.set("themeWas", theme.clone());
    fields.set("theme", theme);
    for (key, default) in [("layout", "1"), ("frame", "rect")] {
        fields.set(key, params.get(key).and_then(Value::as_str).unwrap_or(default));
    }
    for key in ["captions", "grayscale"] {
        fields.set(key, params.get(key).and_then(Value::as_bool).unwrap_or(false));
    }
    let album = params.get("album").and_then(album_json_id).and_then(|id| i64::try_from(id).ok()).unwrap_or(0);
    fields.set("album", album);
    let editing = params.get("items").is_some();
    HostedParamDialog::new(ctx, "photoAlbum", fields, move |fields| {
        let list = Param::custom("items", "Pictures in album", |ui, fields, context| {
            Stack::new()
                .show(ui, |ui, _| {
                    let Ok(mut list) = items(fields) else {
                        Text::new("The picture list is invalid").show(ui);
                        return;
                    };
                    let mut sel = selected(fields, &list);
                    let sel_was = sel;
                    let mut edited = false;
                    let mut selection = sel.map(Selection::single).unwrap_or_default();
                    Text::new("Pictures in album").show(ui);
                    let output = List::new("Pictures in album")
                        .select(SelectMode::Single)
                        .selection(Bind::bound(&mut selection))
                        .min_rows(5)
                        .max_rows(5)
                        .empty("No pictures yet")
                        .show_items(ui, &AlbumRows(&list), &mut |key, cx| ListRow::new(album_item_label(&list[*key])).state(cx.row.clone()));
                    for event in output.events {
                        if let CollectionEvent::Selection { change, .. } = event {
                            match change {
                                SelectionChange::Set(keys) => sel = keys.last().copied(),
                                SelectionChange::Toggle(key) => sel = (sel != Some(key)).then_some(key),
                                SelectionChange::Clear => sel = None,
                                _ => {}
                            }
                        }
                    }
                    let mut text = fields.text("boxText").unwrap_or("Text Box").to_string();
                    Row::new().show(ui, |ui, _| {
                        let can_pick = Host::of(ui).files().can_pick();
                        let add = Button::new("Add Pictures…").enabled(can_pick).tooltip("Pass pictures to insert.photoAlbum").show(ui);
                        if clicked(&add) {
                            context.request_action("addPictures");
                        }
                        let draft = album_check_item_count(list.len().saturating_add(1)).and_then(|()| album_check_text(&text).map(str::to_string));
                        let mut add = Button::new("New Text Box").enabled(draft.is_ok());
                        if let Err(reason) = &draft {
                            add = add.tooltip(reason.clone());
                        }
                        if clicked(&add.show(ui))
                            && let Ok(text) = draft
                        {
                            edited = true;
                            list.push(json!({"text": text}));
                            sel = Some(list.len() - 1);
                        }
                        if clicked(&Button::new("Remove").enabled(sel.is_some()).show(ui))
                            && let Some(at) = sel
                        {
                            edited = true;
                            list.remove(at);
                            sel = (!list.is_empty()).then(|| at.min(list.len() - 1));
                        }
                    });
                    Row::new().show(ui, |ui, _| {
                        Text::new(Env::of(ui).words::<AlbumWords>().text_box_caption.clone()).show(ui);
                        let edit = TextField::new("Text box", Bind::bound(&mut text)).show(ui);
                        if edit.value().is_some() {
                            fields.set("boxText", text.clone());
                        }
                    });
                    if sel != sel_was {
                        fields.set("sel", sel.and_then(|i| i64::try_from(i).ok()).unwrap_or(-1));
                    }
                    if edited {
                        fields.set("items", FieldValue::Json(json!(list)));
                    }
                })
                .output
        })
        .companions(["sel", "boxText"])
        .full_width();
        let options = Param::custom("pictureOptions", "Picture options", |ui, fields, _| {
            Stack::new()
                .show(ui, |ui, _| {
                    let Ok(mut list) = items(fields) else { return };
                    let sel = selected(fields, &list);
                    let picture = sel.filter(|at| is_picture(&list[*at]));
                    let mut edited = false;
                    let words = Env::of(ui).words::<AlbumWords>();
                    let status: Label = match sel.map(|at| &list[at]) {
                        Some(item) if is_picture(item) => {
                            let rot = item.get("rot").and_then(Value::as_f64).unwrap_or(0.0);
                            let brightness = item.get("brightness").and_then(Value::as_f64).unwrap_or(0.0);
                            let contrast = item.get("contrast").and_then(Value::as_f64).unwrap_or(0.0);
                            Label::from(words.picture_status.fill(&[
                                ("rot", &format!("{rot:.0}")),
                                ("brightness", &format!("{brightness:.1}")),
                                ("contrast", &format!("{contrast:.1}")),
                            ]))
                        }
                        Some(_) => words.text_box_status.clone(),
                        None => words.nothing_selected.clone(),
                    };
                    Text::new(status).show(ui);
                    Row::new().wrap(true).show(ui, |ui, _| {
                        for (label, key, delta) in [
                            ("Rotate Left", "rot", -90.0),
                            ("Rotate Right", "rot", 90.0),
                            ("More Brightness", "brightness", 0.1),
                            ("Less Brightness", "brightness", -0.1),
                            ("More Contrast", "contrast", 0.1),
                            ("Less Contrast", "contrast", -0.1),
                        ] {
                            if clicked(&Button::new(label).enabled(picture.is_some()).show(ui))
                                && let Some(obj) = picture.and_then(|at| list[at].as_object_mut())
                            {
                                edited = true;
                                if key == "rot" {
                                    let cur = obj.get(key).and_then(Value::as_f64).unwrap_or(0.0);
                                    obj.insert(key.into(), json!((cur + delta).rem_euclid(360.0)));
                                } else {
                                    nudge_picture(obj, key, delta);
                                }
                            }
                        }
                    });
                    if edited {
                        fields.set("items", FieldValue::Json(json!(list)));
                    }
                })
                .output
        })
        .full_width();
        let rows = vec![
            list,
            options,
            choice(
                "layout",
                "Picture layout",
                "1",
                &[
                    ("fit", "Fit to slide"),
                    ("1", "1 picture"),
                    ("2", "2 pictures"),
                    ("4", "4 pictures"),
                    ("1title", "1 picture with title"),
                    ("2title", "2 pictures with title"),
                    ("4title", "4 pictures with title"),
                ],
            ),
            choice("frame", "Frame shape", "rect", &[("none", "None"), ("rect", "Rectangle"), ("rounded", "Rounded"), ("simple", "Simple, white")]),
            Param::new("captions", "Captions under pictures", ParamKind::bool(false)),
            Param::new("grayscale", "ALL pictures black and white", ParamKind::bool(false)),
            choice("theme", "Album theme", "DeckCraft", &ALBUM_THEMES.iter().map(|name| (*name, *name)).collect::<Vec<_>>()),
            Param::new("album", "Album", ParamKind::int(None, None, 0)).shown(false),
            Param::new("themeWas", "Opening theme", ParamKind::text("")).shown(false),
        ];
        ParamDialog::new("photoAlbum", "Photo Album", rows)
            .values(Bind::bound(fields))
            .layout(ParamLayout::Document)
            .caption_column(true)
            .ok_label(if editing { Label::from("Update") } else { Label::from("Create") })
    })
    .held_ok()
}

fn nudge_picture(obj: &mut serde_json::Map<String, Value>, key: &str, delta: f64) {
    let cur = obj.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    let next = (((cur + delta) * 10.0).round() / 10.0).clamp(-1.0, 1.0);
    obj.insert(key.into(), json!(next));
}

fn picture_bytes(list: &[Value]) -> Result<usize, String> {
    list.iter().try_fold(0, |total, item| {
        let bytes = item
            .get("data")
            .and_then(Value::as_str)
            .map(|data| deckcraft_engine::cmd::base64_decode(data).ok_or_else(|| "Invalid picture data".to_string()))
            .transpose()?;
        album_check_total_bytes(total, bytes.as_ref().map_or(0, Vec::len))
    })
}

fn append_picture(dialog: &mut HostedParamDialog, name: &str, bytes: &[u8], total: &mut usize) -> Result<(), String> {
    album_check_picture_bytes("That picture", bytes.len())?;
    let mut list = items(dialog.fields())?;
    album_check_item_count(list.len().saturating_add(1))?;
    let next = album_check_total_bytes(*total, bytes.len())?;
    let name = std::path::Path::new(name).file_name().and_then(std::ffi::OsStr::to_str).filter(|name| !name.is_empty()).unwrap_or("picture");
    list.push(json!({"name": name, "data": deckcraft_engine::cmd::base64_encode(bytes)}));
    dialog.set_field("sel", FieldValue::Int(i64::try_from(list.len() - 1).map_err(|error| error.to_string())?));
    dialog.set_field("items", FieldValue::Json(json!(list)));
    *total = next;
    Ok(())
}

/// Consumes each action and file answer once, so a second pass has no input to replay.
pub(crate) fn each_pass(app: &mut SlideApp, _ctx: &egui::Context, dialog: &mut HostedParamDialog) {
    let files = app.host.files();
    let actions = dialog.take_actions();
    for action in actions {
        if action == "addPictures" && app.dialogs.album_pick.is_none() {
            if files.can_pick() {
                app.dialogs.album_pick = Some(files.pick(PickRequest::open_many("picture")));
            } else {
                dialog.set_notes(vec![Label::from("Pass pictures to insert.photoAlbum")]);
            }
        }
    }
    let Some(answer) = app.dialogs.album_pick.and_then(|id| files.take_answer(id)) else { return };
    app.dialogs.album_pick = None;
    let mut total = match items(dialog.fields()).and_then(|list| picture_bytes(&list)) {
        Ok(total) => total,
        Err(message) => {
            dialog.set_notes(vec![Label::from(message)]);
            return;
        }
    };
    let mut notes = Vec::new();
    match answer {
        Picked::Paths(paths) => {
            for path in paths {
                let result = files
                    .read(&path)
                    .map_err(|error| error.to_string())
                    .and_then(|bytes| append_picture(dialog, &path.to_string_lossy(), &bytes, &mut total));
                if let Err(message) = result {
                    notes.push(Label::from(message));
                }
            }
        }
        Picked::Contents(contents) => {
            for (name, bytes) in contents {
                if let Err(message) = append_picture(dialog, &name, &bytes, &mut total) {
                    notes.push(Label::from(message));
                }
            }
        }
        Picked::Unavailable(message) | Picked::Failed(message) => notes.push(Label::from(message)),
        Picked::Cancelled => {}
        _ => notes.push(Label::from("Choose pictures to add to the album")),
    }
    dialog.set_notes(notes);
}

/// Inserts or reflows the complete album in one engine command.
pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _host: &mut DialogHost) -> Result<(), String> {
    let fields = &result.fields;
    let list = items(fields)?;
    if list.is_empty() {
        return Err("Add a picture or a text box first".into());
    }
    let mut payload = json!({
        "pictures": list,
        "layout": fields.text("layout").unwrap_or("1"),
        "frame": fields.text("frame").unwrap_or("rect"),
        "captions": fields.bool("captions").unwrap_or(false),
        "grayscale": fields.bool("grayscale").unwrap_or(false),
    });
    let theme = fields.text("theme").unwrap_or_default();
    if Some(theme) != fields.text("themeWas") {
        payload["theme"] = json!(theme);
    }
    let album = fields.int("album").filter(|id| *id > 0);
    if let Some(album) = album {
        payload["album"] = json!(album);
    }
    app.run(if album.is_some() { "insert.photoAlbumEdit" } else { "insert.photoAlbum" }, payload).map(|_| ())
}
