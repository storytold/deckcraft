use craft::text::ui::hyperlink::{CurrentLink, Hyperlink, HyperlinkAnswer, HyperlinkDialog, HyperlinkParts, LinkPlace, LinkPlaceGroup, LinkTarget};
use craft::ui::dialog::{DialogHost, DialogId};
use deckcraft_model::SlideId;
use egui::Context;
use serde_json::{Value, json};

use crate::SlideApp;

fn current_of_link(link: &deckcraft_model::text::Hyperlink, slide_ids: &[SlideId]) -> CurrentLink {
    use deckcraft_model::text::Action;
    let target = match &link.action {
        Action::Url { url } => match url.strip_prefix("mailto:") {
            Some(address) => LinkTarget::email(address, None),
            None => LinkTarget::Url(url.clone()),
        },
        Action::Slide { slide } => match slide_ids.iter().position(|id| id == slide) {
            Some(index) => LinkTarget::Place(index),
            None => return CurrentLink::Other,
        },
        _ => return CurrentLink::Other,
    };
    let mut current = Hyperlink::new(target).tooltip(link.tooltip.clone());
    current.highlight_click = link.highlight_click;
    CurrentLink::One(current)
}

/// Links on the half-open span `[a, b)`. A point span is a new link: Insert Hyperlink inserts
/// there instead of editing a neighbouring run.
pub(crate) fn link_covering(body: &deckcraft_model::text::TextBody, a: (usize, usize), b: (usize, usize), slides: &[SlideId]) -> CurrentLink {
    if a == b {
        return CurrentLink::None;
    }
    let mut seen: Option<Option<deckcraft_model::text::Hyperlink>> = None;
    for (pi, para) in body.paragraphs.iter().enumerate() {
        if pi < a.0 || pi > b.0 {
            continue;
        }
        let from = if pi == a.0 { a.1 } else { 0 };
        let to = if pi == b.0 { b.1 } else { usize::MAX };
        if from >= to {
            continue;
        }
        let mut acc = 0usize;
        let mut covered = false;
        for run in &para.runs {
            let len = run.char_len();
            let end = acc + len;
            if len > 0 && end > from && acc < to {
                covered = true;
                match &seen {
                    None => seen = Some(run.props.link.clone()),
                    Some(prev) if prev == &run.props.link => {}
                    Some(_) => return CurrentLink::Mixed,
                }
            }
            acc = end;
        }
        if !covered && para.char_len() == 0 {
            match &seen {
                None => seen = Some(para.end_props.link.clone()),
                Some(prev) if prev == &para.end_props.link => {}
                Some(_) => return CurrentLink::Mixed,
            }
        }
    }
    match seen {
        Some(Some(link)) => current_of_link(&link, slides),
        _ => CurrentLink::None,
    }
}

/// Compares complete model links before converting their shared action to an editable target.
pub(crate) fn common_click(clicks: impl IntoIterator<Item = Option<deckcraft_model::text::Hyperlink>>, slides: &[SlideId]) -> CurrentLink {
    let mut clicks = clicks.into_iter();
    let Some(first) = clicks.next() else { return CurrentLink::None };
    for next in clicks {
        if next != first {
            return CurrentLink::Mixed;
        }
    }
    match first {
        Some(link) => current_of_link(&link, slides),
        None => CurrentLink::None,
    }
}

/// The link Insert Hyperlink would edit: text when a caret or selection is active, otherwise the
/// click action shared by the selected shapes.
pub(crate) fn current_link_of(st: Option<&deckcraft_engine::DocState>) -> CurrentLink {
    let Some(st) = st else { return CurrentLink::None };
    let ids: Vec<deckcraft_model::SlideId> = st.doc.slides.iter().map(|s| s.id).collect();
    if let Some(t) = &st.selection.text {
        match deckcraft_engine::cmd::text::body_of(st, t) {
            Some(body) => {
                let (a, b) = deckcraft_engine::cmd::text::format_range(st, t);
                link_covering(body, a, b, &ids)
            }
            None => CurrentLink::None,
        }
    } else {
        common_click(st.selected_shapes().into_iter().map(|sh| sh.click.clone()), &ids)
    }
}

/// Opens the selection's link with the deck's slides in one flat place group.
pub(crate) fn open(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost, _params: &Value) -> Result<Option<DialogId>, String> {
    let places = app
        .session
        .active()
        .map(|st| st.doc.slides.iter().enumerate().map(|(i, slide)| LinkPlace::new(format!("{}. {}", i + 1, slide.title()), 0)).collect())
        .unwrap_or_default();
    Ok(Some(
        host.open(
            HyperlinkDialog::new(current_link_of(app.session.active()), None)
                .key("hyperlink".to_owned())
                .place_groups(vec![LinkPlaceGroup::new(tl!("Slide Titles"), places)])
                .starting_place(0)
                .parts(HyperlinkParts::Basic)
                .held_ok(),
        ),
    ))
}

/// Applies each held answer once and leaves refused commands open with their reason.
pub(crate) fn pump(app: &mut SlideApp, _ctx: &Context, host: &mut DialogHost) {
    let _ = host.take::<HyperlinkDialog>();
    let Some(answer) = host.get_mut::<HyperlinkDialog>().and_then(HyperlinkDialog::take_ok) else { return };
    let result = match answer {
        HyperlinkAnswer::Keep => Ok(()),
        HyperlinkAnswer::Set { link, .. } => {
            let mut params = json!({"tooltip": link.tooltip, "highlightClick": link.highlight_click});
            let target = match link.target {
                LinkTarget::Url(url) => {
                    params["url"] = json!(url);
                    Ok(())
                }
                LinkTarget::Email { address, .. } => {
                    params["url"] = json!(format!("mailto:{address}"));
                    Ok(())
                }
                LinkTarget::Top => {
                    params["slide"] = json!(0);
                    Ok(())
                }
                LinkTarget::Place(index) => {
                    params["slide"] = json!(index);
                    Ok(())
                }
                _ => Err(tl!("Unsupported hyperlink target").to_owned()),
            };
            target.and_then(|()| app.run("insert.hyperlink", params).map(|_| ()))
        }
        _ => Err(tl!("Unsupported hyperlink action").to_owned()),
    };
    if let Some(dialog) = host.get_mut::<HyperlinkDialog>() {
        dialog.answer_ok(result.map_err(Into::into));
    }
}
