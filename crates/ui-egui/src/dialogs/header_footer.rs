use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamLayout, ParamResult};
use craft::ui::runtime::env::Word;
use craft::ui::sections::{DialogRole, FooterButton};
use serde_json::json;

/// The date formats of a deck in the language `deck` whose slides show their dates in `slides`, each
/// as the command writes it now on the first of them: in the slide's language, else the deck's, else
/// English. One that reads the same as an earlier one on every slide is left out, but the deck's own
/// format, `current`, is always listed.
fn date_formats(slides: &[Option<String>], deck: Option<&str>, current: &str) -> Vec<(String, String)> {
    use deckcraft_engine::cmd::design::date_format_lang;
    use deckcraft_text::datetime::{DATE_KINDS, DateTime, field_text, year_texts};
    let lang = |kind: &str, slide: &Option<String>| date_format_lang(kind, [slide.as_deref(), deck]).to_owned();
    let mut read = Vec::new();
    let mut listed: Vec<&str> = Vec::new();
    for kind in DATE_KINDS {
        let texts: Vec<_> = slides.iter().map(|slide| year_texts(kind, Some(&lang(kind, slide)))).collect();
        if !read.contains(&texts) || kind == current {
            listed.push(kind);
            read.push(texts);
        }
    }
    let known = DATE_KINDS.contains(&current);
    listed
        .into_iter()
        .chain((!known).then_some(current))
        .map(|kind| {
            let lang = lang(kind, slides.first().unwrap_or(&None));
            let sample = DateTime::now_local().and_then(|now| field_text(kind, Some(&lang), now));
            (kind.to_owned(), sample.unwrap_or_else(|| kind.to_owned()))
        })
        .collect()
}

/// Opens Header and Footer with dependent rows nested under their check boxes.
pub(crate) fn open(app: &crate::SlideApp, ctx: &egui::Context, _params: &serde_json::Value) -> HostedParamDialog {
    let hf = app.session.active().map(|st| st.doc.header_footer.clone()).unwrap_or_default();
    let fmt_now = if hf.date_format.is_empty() { "datetime1".to_owned() } else { hf.date_format.clone() };
    let deck = app.session.active().and_then(|st| deckcraft_engine::deck_lang(&st.doc));
    let mut slides = app.session.active().map(|st| deckcraft_engine::cmd::design::date_langs(&st.doc, st.selection.slide)).unwrap_or_default();
    if slides.is_empty() {
        slides.push(None);
    }
    let formats: Vec<(String, craft::ui::runtime::env::Label)> =
        date_formats(&slides, deck.as_deref(), &fmt_now).into_iter().map(|(kind, sample)| (kind, sample.into())).collect();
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

#[cfg(test)]
mod tests {
    use super::date_formats;

    #[test]
    fn the_formats_read_as_each_slide_writes_them() {
        let list = |slides: &[Option<&str>], deck: Option<&str>| -> Vec<(String, String)> {
            let slides: Vec<Option<String>> = slides.iter().map(|l| l.map(str::to_owned)).collect();
            date_formats(&slides, deck, "datetime1")
        };
        let kinds = |list: &[(String, String)]| list.iter().map(|(kind, _)| kind.clone()).collect::<Vec<_>>();
        let (german, english) = (list(&[None], Some("de-DE")), list(&[None], Some("en-US")));
        assert!(german.len() < english.len(), "German has fewer formats");
        // The slide's language decides the sample, then the deck's.
        assert_eq!(list(&[Some("en-US")], Some("de-DE")), english);
        assert_eq!(list(&[Some("de-DE")], Some("en-US")), german);
        // A format only one slide's language tells from the others is in the list.
        let both = list(&[Some("de-DE"), Some("en-US")], Some("de-DE"));
        assert_eq!(kinds(&both), kinds(&english));
        assert!(german.iter().all(|row| both.contains(row)), "read in the first slide's language");
        // French has no long dates: they are in the deck's language, as the command writes them.
        let french = list(&[Some("fr-FR")], Some("de-DE"));
        let long = |list: &[(String, String)]| list.iter().find(|(kind, _)| kind == "datetime2").cloned();
        assert_eq!(long(&french), long(&german));
    }
}
