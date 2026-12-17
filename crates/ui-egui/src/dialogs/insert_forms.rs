use crate::SlideApp;
use craft::ui::contract::Bind;
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use egui::Context;
use serde_json::{Value, json};

fn form(ctx: &Context, id: &'static str, title: &'static str, fields: DialogFields, rows: Vec<Param>, ok: &'static str) -> HostedParamDialog {
    // The title and OK button are looked up each frame; the rows in the language the form opened in.
    HostedParamDialog::new(ctx, id, fields, move |fields| {
        ParamDialog::new(id, crate::i18n::t(title), rows.clone())
            .values(Bind::bound(fields))
            .layout(ParamLayout::Document)
            .caption_column(true)
            .ok_label(crate::i18n::t(ok).to_owned().into())
    })
}

/// The table dimensions form.
pub(crate) mod table {
    use super::{Context, DialogFields, DialogHost, HostedParamDialog, Param, ParamKind, ParamResult, SlideApp, Value, form, json};

    /// Opens the table dimensions with positive row and column counts.
    pub(crate) fn open(_: &SlideApp, ctx: &Context, _: &Value) -> HostedParamDialog {
        form(
            ctx,
            "table",
            "Insert Table",
            DialogFields::new(),
            vec![
                Param::new("cols", tl!("Number of columns:"), ParamKind::int(Some(1), None, 5)),
                Param::new("rows", tl!("Number of rows:"), ParamKind::int(Some(1), None, 2)),
            ],
            "Insert",
        )
    }

    /// Inserts a table with the accepted dimensions.
    pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
        app.run("insert.table", json!({"rows": result.fields.int("rows"), "cols": result.fields.int("cols")})).map(|_| ())
    }
}

/// The comment composition form.
pub(crate) mod comment {
    use super::{Context, DialogFields, DialogHost, HostedParamDialog, Param, ParamKind, ParamResult, SlideApp, Value, form, json};

    /// Opens a multiline comment editor.
    pub(crate) fn open(_: &SlideApp, ctx: &Context, _: &Value) -> HostedParamDialog {
        form(
            ctx,
            "comment",
            "New Comment",
            DialogFields::new(),
            vec![Param::new("text", tl!("Comment"), ParamKind::text("")).multiline(4).hint(tl!("Comment")).full_width()],
            "Post",
        )
    }

    /// Posts nonblank text and shows its comment pane.
    pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
        let text = result.fields.text("text").unwrap_or_default();
        if !text.trim().is_empty() {
            app.run("comment.add", json!({"text": text}))?;
            app.ui.pane = Some("comments".into());
        }
        Ok(())
    }
}

/// The outline insertion form.
pub(crate) mod outline {
    use super::{Context, DialogFields, DialogHost, HostedParamDialog, Param, ParamKind, ParamResult, SlideApp, Value, form, json};

    /// Opens an outline editor that preserves indentation.
    pub(crate) fn open(_: &SlideApp, ctx: &Context, _: &Value) -> HostedParamDialog {
        form(
            ctx,
            "outline",
            "Slides from Outline",
            DialogFields::new(),
            vec![
                Param::read_only_text(
                    "note",
                    "",
                    tl!("Paste or type an outline. Unindented lines become slide titles; tab-indented lines become bullets."),
                )
                .full_width(),
                Param::new("text", tl!("Outline"), ParamKind::text("")).multiline(10).mono().hint(tl!("Outline")).full_width(),
            ],
            "Insert",
        )
    }

    /// Inserts slides from the accepted outline.
    pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
        app.run("slide.fromOutline", json!({"text": result.fields.text("text").unwrap_or_default()})).map(|_| ())
    }
}

fn rename(ctx: &Context, params: &Value, id: &'static str, title: &'static str, targets: &[&'static str]) -> HostedParamDialog {
    let mut fields = DialogFields::from_pairs([("name", params.get("name").and_then(Value::as_str).unwrap_or_default())]);
    let mut rows = vec![Param::new("name", tl!("Name:"), ParamKind::text(""))];
    for &key in targets {
        // The target travels with its answer, including section index zero.
        fields.set(key, FieldValue::Json(params.get(key).cloned().unwrap_or_default()));
        rows.push(Param::new(key, key, ParamKind::int(Some(0), None, 0)).shown(false));
    }
    form(ctx, id, title, fields, rows, "Rename")
}

/// The presentation shown, the id of the master chosen in its Slide Master view, and its layout's when one is chosen.
fn chosen_in_master_view(app: &SlideApp) -> Option<(u64, u32, Option<u32>)> {
    let st = app.session.active()?;
    match st.selection.target {
        deckcraft_engine::Target::Master { master } => Some((st.uid, st.doc.masters.get(master)?.id.0, None)),
        deckcraft_engine::Target::Layout { master, layout } => {
            let m = st.doc.masters.get(master)?;
            Some((st.uid, m.id.0, Some(m.layouts.get(layout)?.id.0)))
        }
        _ => None,
    }
}

/// Where the master and layout a rename form opened on are now, or none when either is gone, another
/// presentation is shown, or the presentation was undone past the form's opening and edited on, which can
/// give their ids to others.
fn opened_on(app: &SlideApp, fields: &DialogFields) -> Option<(usize, Option<usize>)> {
    let st = app.session.active()?;
    if fields.int("presentation").and_then(|n| u64::try_from(n).ok()) != Some(st.uid) {
        return None;
    }
    let opened = app.dialogs.rename_opened_on.as_ref()?;
    if !std::sync::Arc::ptr_eq(opened, &st.doc) && !st.history.undo.iter().any(|step| std::sync::Arc::ptr_eq(opened, &step.doc)) {
        return None;
    }
    let doc = &st.doc;
    let id = |key| fields.int(key).and_then(|n| u32::try_from(n).ok());
    let master = doc.masters.iter().position(|m| Some(m.id.0) == id("master"))?;
    let layout = if fields.contains("layout") { Some(doc.masters[master].layouts.iter().position(|l| Some(l.id.0) == id("layout"))?) } else { None };
    Some((master, layout))
}

fn finish_rename(app: &mut SlideApp, result: &ParamResult) -> Result<(), String> {
    let fields = &result.fields;
    let name = fields.text("name").unwrap_or_default();
    let (command, params) = if fields.contains("index") {
        ("section.rename", json!({"index": fields.get("index"), "name": name}))
    } else if fields.contains("id") {
        ("shape.rename", json!({"id": fields.get("id"), "name": name}))
    } else if fields.contains("master") {
        // What was chosen when the form opened, whatever is chosen now.
        let target = opened_on(app, fields);
        app.dialogs.rename_opened_on = None;
        match target.ok_or_else(|| tl!("The master or layout being renamed isn't in the presentation shown.").to_owned())? {
            (master, Some(layout)) => ("master.renameLayout", json!({"master": master, "layout": layout, "name": name})),
            (master, None) => ("master.rename", json!({"master": master, "name": name})),
        }
    } else {
        ("master.renameLayout", json!({"name": name}))
    };
    app.run(command, params).map(|_| ())
}

/// The section rename form.
pub(crate) mod rename_section {
    use super::{Context, DialogHost, HostedParamDialog, ParamResult, SlideApp, Value, finish_rename, rename};

    /// Opens a name editor carrying the section index.
    pub(crate) fn open(_: &SlideApp, ctx: &Context, params: &Value) -> HostedParamDialog {
        rename(ctx, params, "renameSection", "Rename Section", &["index"])
    }

    /// Renames the section carried by the answer.
    pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
        finish_rename(app, result)
    }
}

/// The shape rename form.
pub(crate) mod rename_shape {
    use super::{Context, DialogHost, HostedParamDialog, ParamResult, SlideApp, Value, finish_rename, rename};

    /// Opens a name editor carrying the shape id.
    pub(crate) fn open(_: &SlideApp, ctx: &Context, params: &Value) -> HostedParamDialog {
        rename(ctx, params, "renameShape", "Rename", &["id"])
    }

    /// Renames the shape carried by the answer.
    pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
        finish_rename(app, result)
    }
}

/// The layout rename form, or the master's with the master chosen.
pub(crate) mod rename_layout {
    use super::{Context, DialogHost, HostedParamDialog, ParamResult, SlideApp, Value, chosen_in_master_view, finish_rename, rename};

    /// Opens the layout name editor, or the master's, carrying what is chosen and its presentation.
    pub(crate) fn open(app: &SlideApp, ctx: &Context, params: &Value) -> HostedParamDialog {
        let mut carried = params.as_object().cloned().unwrap_or_default();
        let chosen = chosen_in_master_view(app);
        if let Some((presentation, master, layout)) = chosen {
            carried.insert("presentation".into(), presentation.into());
            carried.insert("master".into(), master.into());
            if let Some(layout) = layout {
                carried.insert("layout".into(), layout.into());
            }
        }
        let (title, targets): (_, &[_]) = match chosen {
            Some((_, _, None)) => ("Rename Master", &["presentation", "master"]),
            Some(_) => ("Rename Layout", &["presentation", "master", "layout"]),
            None => ("Rename Layout", &[]),
        };
        rename(ctx, &Value::Object(carried), "renameLayout", title, targets)
    }

    /// Renames the layout or master chosen when the form opened.
    pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
        finish_rename(app, result)
    }
}

/// The linear equation insertion form.
pub(crate) mod equation {
    use super::{Context, DialogFields, DialogHost, HostedParamDialog, Param, ParamKind, ParamResult, SlideApp, Value, form, json};

    /// Opens the equation editor with its linear notation guide.
    pub(crate) fn open(_: &SlideApp, ctx: &Context, _: &Value) -> HostedParamDialog {
        form(
            ctx,
            "equation",
            "Equation",
            DialogFields::new(),
            vec![
                Param::read_only_text("note", "", tl!("Type an equation in linear form (e.g. a^2+b^2=c^2, x=(-b±√(b^2-4ac))/2a).")).full_width(),
                Param::new("eq", tl!("Equation"), ParamKind::text("")).hint(tl!("Equation")).full_width(),
            ],
            "Insert",
        )
    }

    /// Inserts and formats a nonempty equation through registered commands.
    pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
        let text = result.fields.text("eq").unwrap_or_default();
        if text.is_empty() {
            return Ok(());
        }
        let pretty = crate::dialogs::equation::pretty_equation(text);
        let size = app.session.active().map(|s| s.doc.slide_size).unwrap_or(deckcraft_model::defaults::WIDE);
        app.run("insert.textBox", json!({"rect": [size.width / 2.0 - 150.0, size.height / 2.0 - 25.0, 300, 50], "text": pretty}))?;
        app.run("text.exit", json!({}))?;
        app.run("format.font", json!({"family": "Liberation Serif"}))?;
        app.run("format.italic", json!({"on": true}))?;
        app.run("format.size", json!({"size": 28})).map(|_| ())
    }
}

/// The diagram insertion form.
pub(crate) mod smartart {
    use super::{Bind, Context, DialogFields, DialogHost, HostedParamDialog, Param, ParamKind, ParamResult, SlideApp, Value, form, json};

    /// Opens a layout gallery alongside the item editor. Picking a tile changes only the form.
    pub(crate) fn open(app: &SlideApp, ctx: &Context, _: &Value) -> HostedParamDialog {
        use crate::ribbon::diagram_thumbs::DiagramThumbs;
        use crate::ribbon::{diagram_layout_selection, diagram_layout_tiles};

        let source = app.session.active().map(|active| (active.doc.clone(), active.selection.slide));
        let kind = Param::custom("kind", tl!("Graphic"), move |ui, fields, _| {
            let Some((doc, slide)) = &source else { return ui.response() };
            let pictures = DiagramThumbs::new(doc, *slide, "", "", None);
            let current = fields.text("kind").unwrap_or("process");
            let mut selection = diagram_layout_selection(current);
            let shown = diagram_layout_tiles(ui, "insert.smartArt", &pictures, Bind::bound(&mut selection), 5);
            if let Some(kind) = selection.lead.filter(|kind| *kind != current) {
                fields.set("kind", kind);
            }
            shown.response.response
        })
        .opens_with("process")
        .full_width();
        form(
            ctx,
            "smartart",
            "Choose a Diagram Graphic",
            DialogFields::new(),
            vec![
                Param::read_only_text("note", "", tl!("Pick a graphic; type one item per line.")).full_width(),
                kind,
                Param::new("text", tl!("Diagram items"), ParamKind::text("Plan\nBuild\nLaunch")).multiline(5).hint(tl!("Diagram items")).full_width(),
            ],
            "Insert",
        )
    }

    /// Inserts the nonblank lines without trimming their contents.
    pub(crate) fn finish(app: &mut SlideApp, result: &ParamResult, _: &mut DialogHost) -> Result<(), String> {
        let fields = &result.fields;
        let items: Vec<_> = fields.text("text").unwrap_or_default().lines().filter(|line| !line.trim().is_empty()).collect();
        app.run("insert.smartArt", json!({"kind": fields.text("kind"), "items": items}))?;
        app.ui.pane = Some("smartart".into());
        Ok(())
    }
}
