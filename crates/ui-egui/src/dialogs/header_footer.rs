use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::runtime::env::Word;
use craft::ui::sections::{DialogRole, FooterButton};
use serde_json::json;

/// The date formats of a deck in `lang`, each as it reads now. One the language can't write is in
/// English, as the command writes it. The deck's own format, `current`, is always listed, also where
/// it reads the same as an earlier one.
fn date_formats(lang: &str, current: &str) -> Vec<(String, craft::ui::runtime::env::Label)> {
    use deckcraft_text::datetime::{DATE_KINDS, DateTime, can_write, date_kinds, field_text};
    let listed = date_kinds(lang);
    let known = DATE_KINDS.contains(&current);
    DATE_KINDS
        .into_iter()
        .filter(|kind| listed.contains(kind) || !can_write(kind, Some(lang)) || *kind == current)
        .chain((!known).then_some(current))
        .map(|kind| {
            let sample = DateTime::now_local().and_then(|now| field_text(kind, Some(lang), now).or_else(|| field_text(kind, None, now)));
            (kind.to_owned(), sample.unwrap_or_else(|| kind.to_owned()).into())
        })
        .collect()
}

/// Opens Header and Footer with dependent rows nested under their check boxes.
pub(crate) fn open(app: &crate::SlideApp, ctx: &egui::Context, _params: &serde_json::Value) -> HostedParamDialog {
    let hf = app.session.active().map(|st| st.doc.header_footer.clone()).unwrap_or_default();
    let fmt_now = if hf.date_format.is_empty() { "datetime1".to_owned() } else { hf.date_format.clone() };
    let lang = app.session.active().and_then(|st| deckcraft_engine::deck_lang(&st.doc)).unwrap_or_else(|| "en-US".into());
    let formats = date_formats(&lang, &fmt_now);
    // The rows are built on each pass, so their translated labels follow a language switch. #1488's catalog rows
    // for the nested captions keep its two-space indent; the form indents them itself, so the spaces are trimmed.
    HostedParamDialog::new(ctx, "headerFooter", DialogFields::new(), move |fields| {
        let rows = vec![
            Param::new("date", Word::plain(tl!("Date and time")), ParamKind::bool(hf.date)),
            Param::new(
                "dateText",
                Word::plain(tl!("  Fixed date (empty = update automatically):").trim_start()),
                ParamKind::text(hf.date_text.clone()),
            )
            .under_row("date"),
            Param::new("dateFormat", Word::plain(tl!("Format:")), ParamKind::choice(formats.clone(), Some(fmt_now.clone())))
                .under_row("date")
                .enabled_when("date", true)
                .enabled_when("dateText", ""),
            Param::new("num", Word::plain(tl!("Slide number")), ParamKind::bool(hf.slide_number)),
            Param::new("footer", Word::plain(tl!("Footer")), ParamKind::bool(hf.footer)),
            Param::new("footerText", Word::plain(tl!("  Footer text:").trim_start()), ParamKind::text(hf.footer_text.clone())).under_row("footer"),
            Param::new("hide", Word::plain(tl!("Don't show on title slide")), ParamKind::bool(hf.hide_on_title)),
            Param::new("shownFormat", "", ParamKind::text(fmt_now.clone())).shown(false),
        ];
        ParamDialog::new("headerFooter", Word::plain(tl!("Header and Footer")), rows)
            .layout(ParamLayout::Document)
            .caption_column(true)
            .ok_label(Word::plain(tl!("Apply to All")).into())
            .extra_buttons(vec![("apply".to_owned(), FooterButton::new(Word::plain(tl!("Apply")), DialogRole::Alternative))])
            .values(Bind::bound(fields))
    })
}

/// Applies the selected scope without rewriting imported date formats left untouched.
pub(crate) fn finish(app: &mut crate::SlideApp, result: &ParamResult, _host: &mut craft::ui::dialog::DialogHost) -> Result<(), String> {
    let fields = &result.fields;
    let mut params = json!({
        "date": fields.bool("date"), "dateText": fields.text("dateText"), "slideNumber": fields.bool("num"),
        "footer": fields.bool("footer"), "footerText": fields.text("footerText"), "hideOnTitle": fields.bool("hide"),
        "all": result.button.is_none(),
    });
    if fields.text("dateFormat") != fields.text("shownFormat") {
        params["dateFormat"] = json!(fields.text("dateFormat"));
    }
    app.run("design.headerFooter", params).map(|_| ())
}
