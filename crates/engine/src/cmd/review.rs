//! Review tab: comments, spelling, accessibility; Slide Show requests.

use std::sync::Arc;

use deckcraft_model::resolve::{self, Ctx};
use deckcraft_model::text::{Action, Hyperlink, TextBody};
use deckcraft_model::{Comment, Shape, ShapeKind};
use serde_json::{Value, json};

use super::{
    CommandSpec, always, bad, base64_decode, bool_or, bool_param, cmd, f64_or, has_doc, has_slide, has_text, id_param, ok, str_param, usize_param,
};
use crate::{Result, Session, Target, UiRequest};

mod spatial_order;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("comment.add", "New Comment", ["Review", "Comments"], Some("Cmd+Alt+M"), "{text, x?, y?, id?: shape}", has_slide, add),
        cmd!("comment.reply", "Reply", ["Comments"], None, "{index, text}", has_slide, reply),
        cmd!("comment.delete", "Delete Comment", ["Review", "Comments"], None, "{index? | all?: bool}", has_slide, delete),
        cmd!("comment.resolve", "Resolve Thread", ["Comments"], None, "{index, resolved?: bool}", has_slide, resolve),
        cmd!(query "comment.list", "Comments", [], None, "{slide?} → comments", has_slide, list),
        cmd!(
            noundo "comment.next",
            "Next Comment",
            ["Review", "Comments"],
            None,
            "{slide?, index?} → {slide, index, text}",
            has_slide,
            |s, p| neighbour(s, p, true)
        ),
        cmd!(
            noundo "comment.prev",
            "Previous Comment",
            ["Review", "Comments"],
            None,
            "{slide?, index?} → {slide, index, text}",
            has_slide,
            |s, p| neighbour(s, p, false)
        ),
        cmd!(query "review.accessibility", "Check Accessibility", ["Review", "Accessibility"], None, "{} → [{slide, shape, issue}]", has_doc, accessibility),
        cmd!(query "review.spelling", "Spelling", ["Review", "Proofing"], Some("F7"), "{lang?, ignore?:[word]} → [{slide, shape?, row?, col?, notes?, para, start, end, word, lang, suggestions}] (shapes, table cells and notes; repeated words as {repeated, deleteFrom}; runs marked noProof skipped; each run in its own language, lang? for runs without one; Hunspell dictionaries installed on the system, else a built-in list of common misspellings)", has_doc, spelling),
        cmd!(
            "review.spellingChange",
            "Change Spelling",
            ["Review", "Proofing"],
            None,
            "{shape, word, to, all?, para?, start?, row?, col?} → {changed} (replace the whole word in that shape's text, the one at para/start, or in every shape with all)",
            has_doc,
            spelling_change
        ),
        cmd!(noundo "review.addToDictionary", "Add to Dictionary", ["Review", "Proofing"], None, "{word} → {word, file} (append to the user dictionary file; not an undo step)", always, add_to_dictionary),
        cmd!(query "review.dictionary", "Spelling Dictionary", ["Review", "Proofing"], None, "{lang?} → {lang, available, found, folders} (whether review.spelling has a dictionary, and which file)", always, dictionary_info),
        cmd!(query "review.thesaurus", "Thesaurus", ["Review", "Proofing"], None, "{word? (default: the selected word, or the word at the caret)} → {word, senses: [{word, synonyms}]}", has_doc, thesaurus),
        cmd!(
            "review.replaceWord",
            "Insert Synonym",
            [],
            None,
            "{with}: replace the selected word (or the word at the caret) while editing text",
            has_text,
            insert_synonym
        ),
        cmd!(noundo "review.compare", "Compare", ["Review", "Compare"], None, "{path} | {name, data: base64} — compare the open deck with another file → {name, changes: [{kind, slide, number, onlyIn?, revised, details}]}; each change is described from the open deck: `onlyIn: \"deck\"` is in the deck and not in the file, `onlyIn: \"file\"` is in the file and not in the deck, `changed` is in both and differs; `slide` is 0-based, `number` the editor's slide number; review.accept takes the FILE's side, so it deletes what is only in the deck (Accept All keeps the deck's last remaining slide rather than deleting it)", has_doc, compare),
        cmd!(query "review.revisions", "Revisions", [], None, "{} → {name, changes: [{kind: inserted|deleted|changed, slide (0-based), number (editor's), onlyIn?: deck|file, revised, details}]}; `onlyIn: deck` = only in the open deck, `file` = only in the compared file; accepting takes the file's side", has_doc, revisions),
        cmd!(
            "review.accept",
            "Accept Revision",
            ["Review", "Compare"],
            None,
            "{index} | {all: true} — accept the compared file's side of a change (or all): what is only in the file is added, what is only in the open deck is deleted (all: true leaves the deck's last remaining slide in place), a changed slide becomes the file's",
            comparing,
            accept
        ),
        cmd!(
            noundo "review.reject",
            "Reject Revision",
            ["Review", "Compare"],
            None,
            "{index} | {all: true} → {rejected} (drop revisions without applying them: the open deck stays as it is; not an undo step)",
            comparing,
            reject
        ),
        cmd!(noundo "review.endCompare", "End Review", ["Review", "Compare"], None, "{}", comparing, end_compare),
        cmd!(noundo "show.fromStart", "Play from Start", ["Slide Show", "Start Slide Show"], Some("Cmd+Shift+Enter"), "{}", has_slide, |s, _| start(s, 0)),
        cmd!(noundo "show.fromCurrent", "Play from Current Slide", ["Slide Show", "Start Slide Show"], Some("Cmd+Enter"), "{}", has_slide, |s, _| {
            let i = s.doc()?.selection.slide;
            start(s, i)
        }),
        cmd!(
            "show.setup",
            "Set Up Slide Show…",
            ["Slide Show", "Set Up"],
            None,
            "{type?: speaker|browsed|kiosk, loop?: bool, noNarration?, noAnimation?, useTimings?, showMediaControls?, from?, to?, custom?: name}",
            has_doc,
            setup
        ),
        cmd!(
            "show.customShow",
            "Custom Slide Show",
            ["Slide Show", "Start Slide Show"],
            None,
            "{name, slides: [index]} | {name, delete: true}",
            has_doc,
            custom_show
        ),
    ]
}

/// Seconds since the Unix epoch: the system clock, or the browser's on wasm (which has no `SystemTime`).
fn now_secs() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
    }
    #[cfg(target_arch = "wasm32")]
    {
        (js_sys::Date::now() / 1000.0).max(0.0) as u64
    }
}

/// A UTC timestamp as saved on comments: `2026-10-10T13:10:35Z`.
fn iso_utc(secs: u64) -> String {
    let (y, m, d) = super::design::civil((secs / 86_400) as i64);
    let t = secs % 86_400;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", t / 3600, t / 60 % 60, t % 60)
}

fn now() -> String {
    iso_utc(now_secs())
}

fn add(s: &mut Session, p: &Value) -> Result<Value> {
    let text = str_param(p, "text").ok_or_else(|| bad("comment.add", "missing `text`"))?.to_string();
    let author = s.prefs.author.clone();
    let shape = id_param(p, "id", "comment.add")?.or_else(|| s.active().and_then(|d| d.selection.shapes.first().copied()));
    let (x, y) = (f64_or(p, "x", 10.0), f64_or(p, "y", 10.0));
    s.edit(|doc, sel| {
        let sl = Arc::make_mut(doc.slides.get_mut(sel.slide).ok_or_else(|| bad("comment.add", "no slide"))?);
        let initials: String = author.split_whitespace().filter_map(|w| w.chars().next()).collect();
        sl.comments.push(Comment { author: author.clone(), initials, text, date: now(), x, y, resolved: false, replies: vec![], shape });
        Ok(json!({"index": sl.comments.len() - 1}))
    })
}

fn reply(s: &mut Session, p: &Value) -> Result<Value> {
    let i = usize_param(p, "index").ok_or_else(|| bad("comment.reply", "missing `index`"))?;
    let text = str_param(p, "text").unwrap_or("").to_string();
    let author = s.prefs.author.clone();
    s.edit(|doc, sel| {
        let sl = Arc::make_mut(doc.slides.get_mut(sel.slide).ok_or_else(|| bad("comment.reply", "no slide"))?);
        let c = sl.comments.get_mut(i).ok_or_else(|| bad("comment.reply", "no such comment"))?;
        c.replies.push(Comment { author, text, date: now(), ..Default::default() });
        Ok(())
    })?;
    ok()
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    let all = bool_or(p, "all", false);
    let i = match p.get("index") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| bad("comment.delete", format!("`index` is not a valid comment index: {v}")))?,
        ),
    };
    s.edit(|doc, sel| {
        if all {
            for sl in &mut doc.slides {
                Arc::make_mut(sl).comments.clear();
            }
            return Ok(());
        }
        let sl = Arc::make_mut(doc.slides.get_mut(sel.slide).ok_or_else(|| bad("comment.delete", "no slide"))?);
        match i {
            Some(i) if i < sl.comments.len() => {
                sl.comments.remove(i);
            }
            None => sl.comments.clear(),
            _ => return Err(bad("comment.delete", "no such comment")),
        }
        Ok(())
    })?;
    ok()
}

fn resolve(s: &mut Session, p: &Value) -> Result<Value> {
    let i = usize_param(p, "index").ok_or_else(|| bad("comment.resolve", "missing `index`"))?;
    let v = bool_or(p, "resolved", true);
    s.edit(|doc, sel| {
        let sl = Arc::make_mut(doc.slides.get_mut(sel.slide).ok_or_else(|| bad("comment.resolve", "no slide"))?);
        sl.comments.get_mut(i).ok_or_else(|| bad("comment.resolve", "no such comment"))?.resolved = v;
        Ok(())
    })?;
    ok()
}

fn list(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let i = usize_param(p, "slide").unwrap_or(st.selection.slide);
    Ok(serde_json::to_value(st.doc.slides.get(i).map(|x| x.comments.clone()).unwrap_or_default()).unwrap_or_default())
}

/// Flat `(slide, comment index)` list in deck order.
fn comment_threads(doc: &deckcraft_model::Presentation) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (si, sl) in doc.slides.iter().enumerate() {
        for ci in 0..sl.comments.len() {
            out.push((si, ci));
        }
    }
    out
}

/// Step to the next or previous comment. With `{slide, index}` matching a thread, move one step
/// and stop at the ends. Without `index`, next is the first thread on or after `slide` (the
/// current slide when omitted) and previous is the last thread strictly before it.
fn neighbour(s: &mut Session, p: &Value, forward: bool) -> Result<Value> {
    let cmd = if forward { "comment.next" } else { "comment.prev" };
    let (threads, slide, index) = {
        let st = s.doc()?;
        (comment_threads(&st.doc), usize_param(p, "slide").unwrap_or(st.selection.slide), super::opt_usize_param(p, "index", cmd)?)
    };
    if threads.is_empty() {
        return Err(bad(cmd, "no comments"));
    }
    let pos = index.and_then(|i| threads.iter().position(|&(sl, c)| sl == slide && c == i));
    let target = match (pos, forward) {
        (Some(i), true) => threads.get(i + 1).copied(),
        (Some(i), false) => i.checked_sub(1).and_then(|j| threads.get(j).copied()),
        (None, true) => threads.iter().copied().find(|(sl, _)| *sl >= slide),
        (None, false) => threads.iter().copied().rev().find(|(sl, _)| *sl < slide),
    };
    let Some((slide, index)) = target else {
        return Err(bad(cmd, "no more comments"));
    };
    s.select(|doc, sel| {
        sel.slide = slide;
        sel.slides = doc.slides.get(slide).map(|x| vec![x.id]).unwrap_or_default();
        sel.shapes.clear();
        sel.text = None;
        sel.cells = None;
        sel.target = Target::Slides;
    })?;
    let text = s.doc()?.doc.slides.get(slide).and_then(|sl| sl.comments.get(index)).map(|c| c.text.clone()).unwrap_or_default();
    Ok(json!({"slide": slide, "index": index, "text": text}))
}

/// The picture file extensions an alt text may end in.
const PICTURE_EXTENSIONS: [&str; 15] = ["png", "jpg", "jpeg", "jpe", "gif", "bmp", "tif", "tiff", "webp", "svg", "emf", "wmf", "heic", "avif", "ico"];

/// Containers Insert Video and Insert Audio take, so a clip's default alt text (its file name,
/// `clip.mp4`) is reported the way a picture's is (#2549). The MP4 family is wider than `.mp4` and
/// `.mov`: `content_type` types any `ftyp` file as video/mp4 unless it is `.m4a`, `.m4b` or `.mov`.
/// The list can't name every file the commands take — bytes that probe as video pass under any
/// extension — and the picture list has the same kind of gap (`.jfif`), which is a separate issue.
const MEDIA_EXTENSIONS: [&str; 28] = [
    "mp4", "m4v", "m4p", "mov", "3gp", "3g2", "f4v", "ogv", "webm", "mkv", "avi", "wmv", "asf", "mp3", "m4a", "m4b", "aac", "wav", "aif", "aiff",
    "flac", "ogg", "oga", "opus", "wma", "mka", "weba", "caf",
];

/// Whether alternative text is a picture's file name and nothing else: one word ending in a
/// picture file's extension (`IMG_2041.png`, `C:\\photos\\a.JPG`), a spaced name with a file
/// name's shape (`Screenshot 2024 at 10.00.png`), or the exact name of the file the picture
/// came from, spaces and all.
fn is_file_name(alt: &str, file: Option<&str>) -> bool {
    is_file_name_with(alt, file, &PICTURE_EXTENSIONS, &[&PICTURE_EXTENSIONS])
}

/// Whether a clip's alt text is its media file's name. Media shapes keep the picture rule as well,
/// so an image file name in their alt text stays reported, and a description inside a clip's alt
/// text may name an image as well as the clip.
fn is_media_file_name(alt: &str, file: Option<&str>) -> bool {
    is_file_name_with(alt, file, &MEDIA_EXTENSIONS, &[&PICTURE_EXTENSIONS, &MEDIA_EXTENSIONS])
}

/// `extensions` are the containers that may end the alt text; `mentioned` are the lists a file
/// named inside a longer description may end in, which is wider for a clip's alt text.
fn is_file_name_with(alt: &str, file: Option<&str>, extensions: &[&str], mentioned: &[&[&str]]) -> bool {
    let alt = alt.trim();
    if alt.is_empty() {
        return false;
    }
    if file.is_some_and(|f| f.trim().eq_ignore_ascii_case(alt)) {
        return true;
    }
    let Some((stem, ext)) = alt.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() || !extensions.iter().any(|e| ext.eq_ignore_ascii_case(e)) {
        return false;
    }
    !alt.contains(char::is_whitespace) || is_spaced_file_name(stem, mentioned)
}

/// Whether a stem that ends in a known file extension has a file name's shape rather than a
/// sentence's. A path is a name even when a folder has spaces. Otherwise a stem of three words or
/// fewer is a name, and a longer stem must have at least two name parts: digits, `_`, `-`, an
/// internal `.`, an uppercase after the first letter, or a multi-letter all-caps word.
fn is_spaced_file_name(stem: &str, mentioned: &[&[&str]]) -> bool {
    // A path is a file name even when a folder has spaces; a slash inside a descriptive clause is
    // not, so the clause check still follows for non-path stems.
    if is_path_shaped(stem) {
        return true;
    }
    // A description that mentions a file inside a sentence is prose, not a file name.
    if mentions_a_file(stem, mentioned) {
        return false;
    }
    // Clause punctuation introduces a description: "A red square, from IMG_2041.png".
    if stem.contains([',', ';', ':', '!', '?']) {
        return false;
    }
    let words: Vec<&str> = stem.split_whitespace().collect();
    if words.len() <= 3 {
        return !words.is_empty();
    }
    words.iter().filter(|word| is_name_part(word)).count() >= 2
}

/// Whether the stem starts like a path: a root (`/`, `\`, `~`), a drive letter, or one unspaced
/// first segment followed by a separator. `"A red square, from photos/IMG_2041"` is a clause, not a
/// path, while `C:\Users\Jane, Doe\...` and `photos/IMG 2041` are paths.
fn is_path_shaped(stem: &str) -> bool {
    let Some(at) = stem.find(['/', '\\']) else {
        return false;
    };
    let head = &stem[..at];
    head.is_empty()
        || head == "~"
        || (head.len() == 2 && head.as_bytes()[0].is_ascii_alphabetic() && head.as_bytes()[1] == b':')
        || !head.contains(char::is_whitespace)
}

/// Whether a word names a file inside a longer description: a known extension follows its last
/// dot (`IMG_2041.png`). A trailing dot (`Dr.`) has no extension after it.
fn mentions_a_file(stem: &str, extension_lists: &[&[&str]]) -> bool {
    stem.split_whitespace().any(|word| {
        let Some((before, ext)) = word.rsplit_once('.') else {
            return false;
        };
        !before.is_empty() && extension_lists.iter().any(|list| list.iter().any(|e| ext.eq_ignore_ascii_case(e)))
    })
}

/// Whether one word looks like part of a file name rather than ordinary prose: a digit, a
/// separator, an internal dot, an uppercase after the first letter, or a multi-letter all-caps word.
fn is_name_part(word: &str) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let internal_dot = word.split('.').count() > 1 && !word.starts_with('.') && !word.ends_with('.');
    word.chars().any(|c| c.is_ascii_digit() || matches!(c, '_' | '-'))
        || internal_dot
        || chars.any(char::is_uppercase)
        || (word.len() > 1 && first.is_uppercase() && word.chars().all(|c| c.is_uppercase() || c.is_ascii_digit()))
}

/// The name of the file a shape's picture or clip came from, if it has one.
fn shape_file<'a>(doc: &'a deckcraft_model::Presentation, sh: &deckcraft_model::Shape) -> Option<&'a str> {
    match &sh.kind {
        deckcraft_model::ShapeKind::Picture { fill } => doc.media(fill.media).map(|m| m.name.as_str()),
        deckcraft_model::ShapeKind::Media(clip) => doc.media(clip.media).map(|m| m.name.as_str()),
        _ => None,
    }
}

/// Whether the alt text says nothing a screen reader can use: the name of the file behind the
/// shape. Insert Picture and Insert Video/Audio name a shape after its file (#2224); a clip's alt
/// text is checked for media containers as well, since Insert Video/Audio uses that file name
/// (#2549). A picture's own file name and image names stay reported by the picture rule.
fn alt_is_file_name(doc: &deckcraft_model::Presentation, sh: &deckcraft_model::Shape) -> bool {
    let file = shape_file(doc, sh);
    is_file_name(&sh.descr, file) || (matches!(sh.kind, deckcraft_model::ShapeKind::Media(_)) && is_media_file_name(&sh.descr, file))
}

fn raw_web_url(label: &str) -> bool {
    let Some((scheme, rest)) = label.split_once("://") else { return false };
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && rest.split(['/', '?', '#']).next().is_some_and(|host| !host.is_empty())
        && !rest.contains(char::is_whitespace)
}

fn non_descriptive_link(label: &str) -> bool {
    let label = label.trim();
    if raw_web_url(label) {
        return true;
    }
    let phrase = label.split_whitespace().collect::<Vec<_>>().join(" ");
    ["here", "click here", "link", "more", "read more"].iter().any(|generic| phrase.eq_ignore_ascii_case(generic))
}

fn non_descriptive_link_count(text: &TextBody, ctx: Option<&Ctx<'_>>, sh: &Shape, mut shape_link: Option<&Action>) -> usize {
    let mut count = 0;
    let mut report = |label: &str, link: Option<&Hyperlink>| {
        let navigates = |link: &&Hyperlink| matches!(link.action, Action::Url { .. } | Action::Slide { .. });
        if let Some(link) = link.filter(navigates).filter(|_| non_descriptive_link(label)) {
            count += 1;
            // The same destination already has a finding on the visible text.
            if shape_link == Some(&link.action) {
                shape_link = None;
            }
        }
    };
    let mut label = String::new();
    for paragraph in &text.paragraphs {
        let style_link = ctx.and_then(|ctx| resolve::level_style(ctx, sh, paragraph.level).run.link);
        let own_list_link = || text.list_style.level(paragraph.level).and_then(|style| style.run.link.as_ref());
        let default_link = paragraph.def_props.link.as_ref().or(style_link.as_ref()).or_else(own_list_link);
        let mut link = None;
        for run in &paragraph.runs {
            let content = run.content();
            if content.is_empty() {
                continue;
            }
            let effective_link = run.props.link.as_ref().or(default_link);
            if link != effective_link {
                report(&label, link);
                label.clear();
                link = effective_link;
            }
            if link.is_some() {
                label.push_str(content);
            }
        }
        report(&label, link);
        label.clear();
    }
    count + usize::from(shape_link.is_some())
}

fn shape_text_link_count(sh: &Shape, ctx: Option<&Ctx<'_>>) -> usize {
    let Some(text) = &sh.text else { return 0 };
    let shape_link = sh.click.as_ref().map(|link| &link.action).filter(|action| {
        matches!(sh.kind, ShapeKind::Shape) && matches!(action, Action::Url { .. } | Action::Slide { .. }) && non_descriptive_link(&text.text())
    });
    non_descriptive_link_count(text, ctx, sh, shape_link)
}

const TITLE_READING_ORDER_ISSUE: &str = "Check reading order: the slide title follows other content";

/// PresentationML §19.3.1.45 uses shape-tree sibling order for navigation.
/// Count each nondecorative group once and skip empty placeholder prompts.
fn title_after_content(shapes: &[Shape]) -> Option<&Shape> {
    let index = shapes.iter().position(|shape| shape.ph_type().is_some_and(|kind| kind.is_title()))?;
    let title = &shapes[index];
    let has_earlier_content = shapes[..index]
        .iter()
        .filter(|shape| !shape.decorative)
        .any(|shape| shape.ph.is_none() || !matches!(shape.kind, ShapeKind::Shape) || shape.text.as_ref().is_some_and(|text| !text.is_empty()));
    (!title.decorative && has_earlier_content).then_some(title)
}

fn accessibility(s: &mut Session, _p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let mut out = vec![];
    for (i, sl) in st.doc.slides.iter().enumerate() {
        let ctx = Ctx::for_slide(&st.doc, sl);
        if sl.title().trim().is_empty() {
            out.push(json!({"slide": i, "issue": "Missing slide title"}));
        } else if let Some(title) = title_after_content(&sl.shapes) {
            out.push(json!({"slide": i, "shape": title.id, "name": title.name, "issue": TITLE_READING_ORDER_ISSUE}));
        }
        deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
            let mut links = shape_text_link_count(sh, ctx.as_ref());
            if let deckcraft_model::ShapeKind::Table(table) = &sh.kind {
                links += table
                    .rows
                    .iter()
                    .flat_map(|row| &row.cells)
                    .filter(|cell| !cell.is_covered() && !cell.text.is_empty())
                    .map(|cell| {
                        // Like the renderer, resolve cell text with its own list style and the master's other-text style.
                        let style_shape = Shape::table_cell(TextBody { list_style: cell.text.list_style.clone(), ..Default::default() });
                        non_descriptive_link_count(&cell.text, ctx.as_ref(), &style_shape, None)
                    })
                    .sum::<usize>();
            }
            for _ in 0..links {
                out.push(json!({"slide": i, "shape": sh.id, "name": sh.name, "issue": "Link text is not descriptive"}));
            }
            let needs_alt = matches!(
                sh.kind,
                deckcraft_model::ShapeKind::Picture { .. }
                    | deckcraft_model::ShapeKind::Chart(_)
                    | deckcraft_model::ShapeKind::Media(_)
                    | deckcraft_model::ShapeKind::Group { .. }
            );
            if sh.descr.trim().is_empty() && !sh.decorative && (needs_alt || crate::icons::is_inserted_icon(sh)) {
                out.push(json!({"slide": i, "shape": sh.id, "name": sh.name, "issue": "Missing alternative text"}));
            } else if needs_alt && !sh.decorative && alt_is_file_name(&st.doc, sh) {
                // Insert Picture and Insert Video/Audio name a shape after its file, which is all
                // a screen reader would then say (#2224, #2549).
                out.push(json!({"slide": i, "shape": sh.id, "name": sh.name, "issue": "Alternative text is a file name"}));
            }
            if matches!(&sh.kind, deckcraft_model::ShapeKind::Table(table) if !table.first_row) {
                out.push(json!({"slide": i, "shape": sh.id, "name": sh.name, "issue": "Table has no header row"}));
            }
        });
        if let Some(ctx) = ctx {
            if let Some(sh) = spatial_order::first_out_of_order(&ctx, &sl.shapes) {
                out.push(json!({"slide": i, "shape": sh.id, "name": sh.name, "issue": spatial_order::ISSUE}));
            }
            // Low-contrast text against the slide background.
            let bg = match deckcraft_model::resolve::background(&ctx, Some(sl)) {
                (deckcraft_model::Fill::Solid { color }, ph) => Some(ctx.color(&color, ph)),
                _ => None,
            };
            if let Some(bg) = bg {
                deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
                    let Some(t) = &sh.text else { return };
                    let (fill, _) = deckcraft_model::resolve::fill(&ctx, sh);
                    if fill.as_ref().is_some_and(|f| !f.is_none()) {
                        return;
                    }
                    let low = t
                        .paragraphs
                        .iter()
                        .flat_map(|para| {
                            // A line break or blank run shows no glyphs, so its colour can't be hard to read.
                            para.runs.iter().filter(|run| run.kind != deckcraft_model::text::RunKind::Break && !run.text.trim().is_empty()).map(
                                |run| {
                                    let rp = deckcraft_model::resolve::run(&ctx, sh, para, &run.props);
                                    deckcraft_model::resolve::text_color(&ctx, &rp).contrast(bg)
                                },
                            )
                        })
                        .find(|contrast| *contrast < 3.0);
                    if let Some(contrast) = low {
                        out.push(
                            json!({"slide": i, "shape": sh.id, "name": sh.name, "issue": format!("Hard-to-read text contrast ({contrast:.1}:1)")}),
                        );
                    }
                });
            }
        }
    }
    Ok(Value::Array(out))
}

/// Frequent misspellings, used when no dictionary for the language is installed.
const COMMON: &[&str] = &[
    "teh",
    "recieve",
    "seperate",
    "occured",
    "untill",
    "wich",
    "becuase",
    "definately",
    "thier",
    "alot",
    "accomodate",
    "acheive",
    "adress",
    "begining",
    "beleive",
    "calender",
    "commited",
    "enviroment",
    "goverment",
    "independant",
    "neccessary",
    "occassion",
    "publically",
    "reccomend",
    "tommorow",
    "wierd",
];

/// The language a check uses: the `lang` parameter, else the first run that says, else US English.
fn check_lang(doc: &deckcraft_model::Presentation, p: &Value) -> String {
    if let Some(l) = str_param(p, "lang") {
        return l.to_string();
    }
    let mut found = None;
    for sl in &doc.slides {
        deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
            if found.is_none()
                && let Some(t) = &sh.text
            {
                found = t.paragraphs.iter().flat_map(|p| &p.runs).find_map(|r| r.props.lang.clone());
            }
        });
    }
    found.unwrap_or_else(|| "en-US".into())
}

fn spelling(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let default = check_lang(&st.doc, p);
    let ignore: Vec<String> =
        p.get("ignore").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_lowercase).collect()).unwrap_or_default();
    let mut dicts: std::collections::HashMap<String, Option<Arc<crate::spell::Dictionary>>> = Default::default();
    let mut out = vec![];
    // Each misspelt word of `para`, reported with `at` (where the paragraph is) merged in.
    let mut check = |para: &deckcraft_model::Paragraph, at: Value, out: &mut Vec<Value>| {
        for w in crate::spell::repeated(para, &default) {
            let mut v = json!({"start": w.start, "end": w.end, "word": w.text, "lang": w.lang, "repeated": true, "deleteFrom": w.repeated, "suggestions": []});
            if let (Some(o), Some(a)) = (v.as_object_mut(), at.as_object()) {
                o.extend(a.clone());
            }
            out.push(v);
        }
        let rep: std::collections::HashSet<usize> = crate::spell::repeated(para, &default).iter().map(|w| w.start).collect();
        for w in crate::spell::paragraph_words(para, &default) {
            if ignore.contains(&w.text.to_lowercase()) || rep.contains(&w.start) {
                continue;
            }
            let dict = dicts.entry(w.lang.clone()).or_insert_with(|| crate::spell::dictionary(&w.lang)).clone();
            let bad = match &dict {
                Some(d) => !crate::spell::word_is_correct(d, &w),
                None => COMMON.contains(&w.text.to_lowercase().as_str()),
            };
            if bad {
                let sug = dict.as_ref().map(|d| d.suggest(&w.text, 5)).unwrap_or_default();
                let mut v = json!({"start": w.start, "end": w.end, "word": w.text, "lang": w.lang, "suggestions": sug});
                if let (Some(o), Some(a)) = (v.as_object_mut(), at.as_object()) {
                    o.extend(a.clone());
                }
                out.push(v);
            }
        }
    };
    for (i, sl) in st.doc.slides.iter().enumerate() {
        deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
            if let Some(t) = &sh.text {
                for (pi, para) in t.paragraphs.iter().enumerate() {
                    check(para, json!({"slide": i, "shape": sh.id, "para": pi}), &mut out);
                }
            }
            if let deckcraft_model::ShapeKind::Table(tb) = &sh.kind {
                for (r, row) in tb.rows.iter().enumerate() {
                    for (c, cell) in row.cells.iter().enumerate().filter(|(_, c)| !c.is_covered()) {
                        for (pi, para) in cell.text.paragraphs.iter().enumerate() {
                            check(para, json!({"slide": i, "shape": sh.id, "row": r, "col": c, "para": pi}), &mut out);
                        }
                    }
                }
            }
        });
        // Speaker notes, a paragraph per line.
        for (pi, para) in sl.notes.paragraphs.iter().enumerate() {
            check(para, json!({"slide": i, "notes": true, "para": pi}), &mut out);
        }
    }
    Ok(Value::Array(out))
}

fn add_to_dictionary(_s: &mut Session, p: &Value) -> Result<Value> {
    let word = str_param(p, "word").filter(|w| !w.trim().is_empty()).ok_or_else(|| bad("review.addToDictionary", "missing `word`"))?;
    crate::spell::add_user_word(word).map_err(|e| bad("review.addToDictionary", e.to_string()))?;
    Ok(json!({"word": word.trim(), "file": crate::spell::user_dictionary_path().map(|p| p.display().to_string())}))
}

/// Replace whole-word `from` with `to` in `text`; how many were replaced.
fn replace_word(text: &mut String, from: &str, to: &str, all: bool) -> usize {
    let is_word = |c: char| c.is_alphanumeric() || c == '\'' || c == '’';
    // The result is built in one pass; the text is not edited in place for every match.
    let mut out = String::new();
    let (mut n, mut at, mut copied) = (0, 0, 0);
    while let Some(i) = text.get(at..).and_then(|t| t.find(from)).map(|i| i + at) {
        let end = i + from.len();
        // The character before the match as the edited text would have it.
        let before = text.get(copied..i).and_then(|t| t.chars().next_back()).or_else(|| out.chars().next_back()).is_some_and(is_word);
        let after = text.get(end..).and_then(|t| t.chars().next()).is_some_and(is_word);
        if before || after {
            at = end;
            continue;
        }
        out.push_str(text.get(copied..i).unwrap_or_default());
        out.push_str(to);
        n += 1;
        (at, copied) = (end, end);
        if !all {
            break;
        }
    }
    if n > 0 {
        out.push_str(text.get(copied..).unwrap_or_default());
        *text = out;
    }
    n
}

fn spelling_change(s: &mut Session, p: &Value) -> Result<Value> {
    let word = str_param(p, "word").filter(|w| !w.is_empty()).ok_or_else(|| bad("review.spellingChange", "missing `word`"))?.to_string();
    let to = str_param(p, "to").ok_or_else(|| bad("review.spellingChange", "missing `to`"))?.to_string();
    let all = bool_or(p, "all", false);
    let shape = p.get("shape").and_then(Value::as_u64);
    if shape.is_none() && !all {
        return Err(bad("review.spellingChange", "give `shape`, or `all: true`"));
    }
    // One exact occurrence (a squiggled word): paragraph `para`, from character `start`.
    if let (Some(id), Some(para), Some(start)) = (shape, usize_param(p, "para"), usize_param(p, "start")) {
        let id = deckcraft_model::ShapeId(u32::try_from(id).map_err(|_| bad("review.spellingChange", "bad `shape`"))?);
        let end = start.checked_add(word.chars().count()).ok_or_else(|| bad("review.spellingChange", "bad `start`"))?;
        let cell = usize_param(p, "row").zip(usize_param(p, "col"));
        let slide = {
            let st = s.doc()?;
            let found = st.doc.slides.iter().position(|sl| {
                deckcraft_model::find_shape(&sl.shapes, id)
                    .and_then(|sh| match (cell, &sh.kind) {
                        (Some((r, c)), deckcraft_model::ShapeKind::Table(tb)) => tb.cell(r, c)?.text.paragraphs.get(para),
                        (Some(_), _) => None,
                        (None, _) => sh.text.as_ref()?.paragraphs.get(para),
                    })
                    .is_some_and(|pp| pp.text().chars().skip(start).take(end - start).collect::<String>() == word)
            });
            found.ok_or_else(|| bad("review.spellingChange", "the word isn't there"))?
        };
        s.edit(|doc, _| {
            let sl = doc.slides.get_mut(slide).ok_or_else(|| bad("review.spellingChange", "no slide"))?;
            let sh = deckcraft_model::find_shape_mut(&mut Arc::make_mut(sl).shapes, id).ok_or_else(|| bad("review.spellingChange", "no shape"))?;
            let pp = match (cell, &mut sh.kind) {
                (Some((r, c)), deckcraft_model::ShapeKind::Table(tb)) => tb.cell_mut(r, c).and_then(|cl| cl.text.paragraphs.get_mut(para)),
                (Some(_), _) => None,
                (None, _) => sh.text.as_mut().and_then(|t| t.paragraphs.get_mut(para)),
            };
            if let Some(pp) = pp {
                replace_chars(pp, start, end, &to);
            }
            Ok(())
        })?;
        return Ok(json!({"changed": 1}));
    }
    // Nothing to change makes no undo step.
    let mut any = false;
    let st = s.doc()?;
    for sl in &st.doc.slides {
        deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
            if shape.is_none_or(|id| serde_json::to_value(sh.id).ok().and_then(|v| v.as_u64()) == Some(id))
                && let Some(t) = &sh.text
            {
                any |= t.paragraphs.iter().flat_map(|p| &p.runs).any(|r| replace_word(&mut r.text.clone(), &word, &to, false) > 0);
            }
        });
    }
    if !any {
        return Ok(json!({"changed": 0}));
    }
    let changed = s.edit(|doc, _| {
        let mut n = 0;
        let id_of = |sh: &deckcraft_model::Shape| serde_json::to_value(sh.id).ok().and_then(|v| v.as_u64());
        for sl in &mut doc.slides {
            let mut hit = false;
            deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
                hit |= shape.is_none_or(|id| id_of(sh) == Some(id)) && sh.text.as_ref().is_some_and(|t| t.text().contains(word.as_str()));
            });
            if !hit || (!all && n > 0) {
                continue;
            }
            walk_text_mut(&mut Arc::make_mut(sl).shapes, 0, &mut |sh| {
                if shape.is_some_and(|id| id_of(sh) != Some(id)) || (!all && n > 0) {
                    return;
                }
                let Some(t) = sh.text.as_mut() else { return };
                for r in t.paragraphs.iter_mut().flat_map(|p| p.runs.iter_mut()) {
                    if !all && n > 0 {
                        break;
                    }
                    n += replace_word(&mut r.text, &word, &to, all);
                }
            });
        }
        Ok(n)
    })?;
    Ok(json!({"changed": changed}))
}

/// Replace characters `start..end` of `p` with `to`, in the run where they start (later runs lose
/// the rest of the range).
fn replace_chars(p: &mut deckcraft_model::Paragraph, start: usize, end: usize, to: &str) {
    let mut at = 0;
    let mut placed = false;
    for r in &mut p.runs {
        let n = r.char_len();
        let (a, b) = (start.max(at), end.min(at + n));
        if a < b && r.kind == deckcraft_model::text::RunKind::Text {
            let byte = |c: usize| r.text.char_indices().nth(c).map_or(r.text.len(), |(i, _)| i);
            let (x, y) = (byte(a - at), byte(b - at));
            r.text.replace_range(x..y, if placed { "" } else { to });
            placed = true;
        }
        at += n;
    }
    p.runs.retain(|r| !(r.kind == deckcraft_model::text::RunKind::Text && r.text.is_empty()));
}

fn walk_text_mut(shapes: &mut [deckcraft_model::Shape], depth: usize, f: &mut dyn FnMut(&mut deckcraft_model::Shape)) {
    if depth > 64 {
        return;
    }
    for sh in shapes.iter_mut() {
        f(sh);
        if let deckcraft_model::ShapeKind::Group { children, .. } = &mut sh.kind {
            walk_text_mut(children, depth + 1, f);
        }
    }
}

fn dictionary_info(s: &mut Session, p: &Value) -> Result<Value> {
    let lang = match s.doc() {
        Ok(st) => check_lang(&st.doc, p),
        Err(_) => str_param(p, "lang").unwrap_or("en-US").to_string(),
    };
    let dirs = crate::spell::search_dirs();
    let found = crate::spell::find_in(&dirs, &lang).map(|(a, _)| a.with_extension("").display().to_string());
    let available = crate::spell::dictionary(&lang).is_some();
    Ok(json!({"lang": lang, "available": available, "found": found, "folders": dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>()}))
}

fn start(s: &mut Session, from: usize) -> Result<Value> {
    s.ui_requests.push(UiRequest::StartShow { from });
    Ok(json!({"from": from}))
}

fn setup(s: &mut Session, p: &Value) -> Result<Value> {
    s.edit(|doc, _| {
        let sh = &mut doc.show;
        if let Some(t) = str_param(p, "type") {
            sh.show_type = t.to_string();
            if t == "kiosk" {
                sh.loop_until_esc = true;
            }
        }
        if let Some(v) = bool_param(p, "loop") {
            sh.loop_until_esc = v;
        }
        if let Some(v) = bool_param(p, "noNarration") {
            sh.without_narration = v;
        }
        if let Some(v) = bool_param(p, "noAnimation") {
            sh.without_animation = v;
        }
        if let Some(v) = bool_param(p, "useTimings") {
            sh.use_timings = v;
        }
        if let Some(v) = bool_param(p, "showMediaControls") {
            sh.show_media_controls = v;
        }
        match (p.get("from").and_then(Value::as_u64), p.get("to").and_then(Value::as_u64)) {
            (Some(a), Some(b)) => sh.range = Some((a.min(u32::MAX as u64) as u32, b.min(u32::MAX as u64) as u32)),
            (None, None) if p.get("all").is_some() => sh.range = None,
            _ => {}
        }
        if p.get("all").and_then(Value::as_bool) == Some(true) {
            sh.range = None;
            sh.custom_show = None;
        }
        if p.get("custom").is_some() {
            let name = p.get("custom").and_then(Value::as_str).unwrap_or("");
            sh.custom_show = if name.is_empty() { None } else { Some(name.to_string()) };
            if sh.custom_show.is_some() {
                sh.range = None;
            }
        }
        Ok(serde_json::to_value(&*sh).unwrap_or_default())
    })
}

fn custom_show(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").ok_or_else(|| bad("show.customShow", "missing `name`"))?.to_string();
    let delete = bool_or(p, "delete", false);
    let idx: Vec<usize> =
        p.get("slides").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(|v| v as usize).collect()).unwrap_or_default();
    s.edit(|doc, _| {
        doc.custom_shows.retain(|c| c.name != name);
        if !delete {
            let slides = idx.iter().filter_map(|i| doc.slides.get(*i).map(|x| x.id)).collect();
            doc.custom_shows.push(deckcraft_model::CustomShow { name: name.clone(), slides });
        }
        Ok(())
    })?;
    ok()
}

/// The selected text when it lies in one paragraph, else the word at the caret.
fn word_under_caret(s: &Session) -> Option<String> {
    let st = s.doc().ok()?;
    let t = st.selection.text.clone()?;
    let body = super::text::body_of(st, &t)?;
    let (a, b) = if t.anchor != t.caret { t.ordered() } else { deckcraft_model::edit::word_at(body, t.caret) };
    if a.0 != b.0 {
        return None;
    }
    let text = body.paragraphs.get(a.0)?.text();
    let w: String = text.chars().skip(a.1).take(b.1.saturating_sub(a.1)).collect();
    let w = w.trim().to_string();
    (!w.is_empty()).then_some(w)
}

fn thesaurus(s: &mut Session, p: &Value) -> Result<Value> {
    let word = str_param(p, "word").map(str::to_string).or_else(|| word_under_caret(s)).unwrap_or_default();
    let senses = crate::thesaurus::lookup(&word);
    Ok(json!({"word": word, "senses": senses}))
}

fn insert_synonym(s: &mut Session, p: &Value) -> Result<Value> {
    let with = str_param(p, "with").filter(|w| !w.trim().is_empty()).ok_or_else(|| bad("review.replaceWord", "missing `with`"))?.to_string();
    if with.chars().count() > 200 {
        return Err(bad("review.replaceWord", "too long"));
    }
    let collapsed = s.doc()?.selection.text.as_ref().is_some_and(|t| t.anchor == t.caret);
    if collapsed {
        s.execute("text.selectWord", &json!({}))?;
    }
    s.execute("text.insert", &json!({"text": with}))
}

fn comparing(s: &Session) -> std::result::Result<(), String> {
    if s.active().is_some_and(|d| d.compare.is_some()) { Ok(()) } else { Err("not comparing".into()) }
}

fn revised_bytes(p: &Value) -> Result<(String, Vec<u8>)> {
    if let Some(data) = str_param(p, "data") {
        let bytes = base64_decode(data).ok_or_else(|| bad("review.compare", "invalid base64 `data`"))?;
        return Ok((str_param(p, "name").unwrap_or("Revised").to_string(), bytes));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(path) = str_param(p, "path") {
        let bytes = crate::io::read_file(path).map_err(crate::EngineError::Other)?;
        return Ok((path.to_string(), bytes));
    }
    Err(bad("review.compare", "give `path` or `data`"))
}

fn revisions_json(st: &crate::DocState) -> Result<Value> {
    let c = st.compare.as_ref().ok_or_else(|| bad("review.revisions", "not comparing"))?;
    let name = std::path::Path::new(&c.name).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| c.name.clone());
    Ok(json!({"name": name, "changes": crate::compare::pending(&st.doc, c), "byPosition": c.by_position}))
}

fn compare(s: &mut Session, p: &Value) -> Result<Value> {
    let (name, bytes) = revised_bytes(p)?;
    let revised = super::file::open_presentation(&name, &bytes)?;
    let st = s.doc_mut()?;
    let by_position = crate::compare::unrelated(&st.doc, &revised);
    st.compare = Some(crate::compare::Compare { name, revised: Arc::new(revised), by_position, rejected: Default::default() });
    s.ui_requests.push(UiRequest::Pane { id: "revisions".into() });
    revisions_json(s.doc()?)
}

fn revisions(s: &mut Session, _: &Value) -> Result<Value> {
    revisions_json(s.doc()?)
}

fn accept(s: &mut Session, p: &Value) -> Result<Value> {
    let cmp = s.doc()?.compare.clone().ok_or_else(|| bad("review.accept", "not comparing"))?;
    let rev = cmp.revised.clone();
    let all = bool_param(p, "all").unwrap_or(false);
    let index = usize_param(p, "index");
    if !all && index.is_none() {
        return Err(bad("review.accept", "give `index` or `all`"));
    }
    s.edit(|doc, sel| {
        let mut accepted = 0usize;
        // Each accept shifts indices, so the list is recomputed; bounded by the slide counts.
        let limit = doc.slides.len().saturating_add(rev.slides.len()).saturating_add(1);
        for _ in 0..limit {
            let changes = crate::compare::pending(doc, &cmp);
            let c = if all {
                changes.into_iter().find(|c| !(c.kind == crate::compare::ChangeKind::Deleted && doc.slides.len() <= 1))
            } else {
                changes.into_iter().nth(index.unwrap_or(0))
            };
            let Some(c) = c else { break };
            let Some(at) = crate::compare::accept(doc, &rev, &c)? else { break };
            accepted += 1;
            sel.slide = at;
            sel.shapes.clear();
            sel.text = None;
            if !all {
                break;
            }
        }
        if accepted == 0 {
            return Err(bad("review.accept", "no such revision"));
        }
        Ok(json!({"accepted": accepted}))
    })
}

fn reject(s: &mut Session, p: &Value) -> Result<Value> {
    let all = bool_param(p, "all").unwrap_or(false);
    let index = usize_param(p, "index");
    if !all && index.is_none() {
        return Err(bad("review.reject", "give `index` or `all`"));
    }
    let st = s.doc_mut()?;
    let doc = st.doc.clone();
    let c = st.compare.as_mut().ok_or_else(|| bad("review.reject", "not comparing"))?;
    let pending = crate::compare::pending(&doc, c);
    let picked: Vec<_> = if all { pending } else { pending.into_iter().nth(index.unwrap_or(0)).into_iter().collect() };
    if picked.is_empty() {
        return Err(bad("review.reject", "no such revision"));
    }
    c.rejected.extend(picked.iter().map(|ch| crate::compare::ChangeKey::of(&doc, ch)));
    Ok(json!({"rejected": picked.len()}))
}

fn end_compare(s: &mut Session, _: &Value) -> Result<Value> {
    s.doc_mut()?.compare = None;
    ok()
}

#[cfg(test)]
mod tests {
    /// The replacement as it ran before: edited in place for every match.
    fn replace_word_in_place(text: &mut String, from: &str, to: &str, all: bool) -> usize {
        let is_word = |c: char| c.is_alphanumeric() || c == '\'' || c == '’';
        let mut n = 0;
        let mut at = 0;
        while let Some(i) = text.get(at..).and_then(|t| t.find(from)).map(|i| i + at) {
            let end = i + from.len();
            let before = text.get(..i).and_then(|t| t.chars().next_back()).is_some_and(is_word);
            let after = text.get(end..).and_then(|t| t.chars().next()).is_some_and(is_word);
            if before || after {
                at = end;
                continue;
            }
            text.replace_range(i..end, to);
            n += 1;
            at = i + to.len();
            if !all {
                break;
            }
        }
        n
    }

    #[test]
    fn replace_word_matches_the_in_place_version() {
        let cases = [
            ("a a b a", "a", "x", true),
            ("aa a. a", "a", "bb", true),
            ("a-a -a-", "-", "ab", true),
            ("foo. foo.", "foo.", "", true),
            ("it's it", "it", "so", true),
            ("x.x. x.", "x.", "y", true),
            ("a a a", "a", "b", false),
            ("none", "z", "q", true),
            ("é é", "é", "e", true),
        ];
        for (text, from, to, all) in cases {
            let (mut a, mut b) = (text.to_string(), text.to_string());
            let (na, nb) = (replace_word(&mut a, from, to, all), replace_word_in_place(&mut b, from, to, all));
            assert_eq!((na, a), (nb, b), "{text:?} {from:?} -> {to:?}");
        }
    }

    use super::*;
    use serde_json::json;

    use crate::Session;

    #[test]
    fn previous_and_next_comment_walk_the_deck() {
        let mut s = Session::with_new();
        let err = s.execute("comment.next", &json!({})).unwrap_err();
        assert!(err.to_string().contains("no comments"), "{err}");

        s.execute("comment.add", &json!({"text": "on first"})).unwrap();
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 10.0, 40.0, 40.0]})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("comment.add", &json!({"text": "on second a"})).unwrap();
        s.execute("comment.add", &json!({"text": "on second b"})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection.slide, 2);

        let err = s.execute("comment.next", &json!({})).unwrap_err();
        assert!(err.to_string().contains("no more comments"), "{err}");

        let undo_before = s.doc().unwrap().history.undo.len();
        let back = s.execute("comment.prev", &json!({})).unwrap();
        assert_eq!(back["slide"], 1);
        assert_eq!(back["index"], 1);
        assert_eq!(back["text"], "on second b");
        assert_eq!(s.doc().unwrap().selection.slide, 1);
        assert!(s.doc().unwrap().selection.shapes.is_empty());
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);

        let prev = s.execute("comment.prev", &json!({"slide": 1, "index": 1})).unwrap();
        assert_eq!(prev["index"], 0);
        assert_eq!(prev["text"], "on second a");
        let first = s.execute("comment.prev", &json!({"slide": prev["slide"], "index": prev["index"]})).unwrap();
        assert_eq!(first["slide"], 0);
        assert_eq!(first["text"], "on first");
        let err = s.execute("comment.prev", &json!({"slide": 0, "index": 0})).unwrap_err();
        assert!(err.to_string().contains("no more comments"), "{err}");

        let next = s.execute("comment.next", &json!({"slide": 0, "index": 0})).unwrap();
        assert_eq!(next["slide"], 1);
        assert_eq!(next["text"], "on second a");
        s.execute("slide.go", &json!({"index": 0})).unwrap();
        let here = s.execute("comment.next", &json!({})).unwrap();
        assert_eq!(here["text"], "on first");
    }

    #[test]
    fn malformed_comment_navigation_index_does_not_change_selection() {
        let mut s = Session::with_new();
        s.execute("comment.add", &json!({"text": "first"})).unwrap();
        s.execute("shape.insert", &json!({"preset": "rect", "rect": [10.0, 10.0, 40.0, 40.0]})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("comment.add", &json!({"text": "second"})).unwrap();
        s.execute("slide.go", &json!({"index": 0})).unwrap();
        let shape = s.doc().unwrap().doc.slides.first().and_then(|slide| slide.shapes.first()).map(|shape| shape.id).unwrap();
        s.doc_mut().unwrap().selection.shapes = vec![shape];

        for (command, value) in [
            ("comment.next", json!(-1)),
            ("comment.next", json!(1.5)),
            ("comment.next", json!("bad")),
            ("comment.prev", json!(-1)),
            ("comment.prev", json!(1.5)),
            ("comment.prev", json!("bad")),
        ] {
            let before = s.doc().unwrap().selection.clone();
            let error = s.execute(command, &json!({"index": value})).unwrap_err();
            assert!(error.to_string().contains("valid index"), "{command} {value}: {error}");
            assert_eq!(s.doc().unwrap().selection, before, "{command} {value}");
        }

        let zero = s.execute("comment.next", &json!({"slide": 0, "index": 0})).unwrap();
        assert_eq!(zero["slide"], 1);
        assert_eq!(zero["index"], 0);
        s.execute("slide.go", &json!({"index": 0})).unwrap();
        let omitted = s.execute("comment.next", &json!({})).unwrap();
        assert_eq!(omitted["slide"], 0);
        assert_eq!(omitted["index"], 0);
    }

    #[test]
    fn timestamps_are_iso_utc() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(1_791_637_835), "2026-10-10T13:10:35Z");
    }

    #[test]
    fn the_clock_is_not_empty() {
        // On wasm this used to return an empty string, so browser comments were saved undated.
        assert!(now().starts_with("20"), "{}", now());
    }

    #[test]
    fn show_media_controls_follow_setup() {
        let mut s = Session::with_new();
        assert!(s.doc().expect("doc").doc.show.show_media_controls);
        let off = s.execute("show.setup", &json!({"showMediaControls": false})).expect("off");
        assert_eq!(off["showMediaControls"], false);
        assert_eq!(off["useTimings"], true, "other setup flags stay");
        let timings = s.execute("show.setup", &json!({"useTimings": false})).expect("timings");
        assert_eq!(timings["showMediaControls"], false);
        assert_eq!(timings["useTimings"], false);
        s.execute("show.setup", &json!({"showMediaControls": true})).expect("on");
        assert!(s.doc().expect("doc").doc.show.show_media_controls);
    }

    #[test]
    fn setup_remembers_a_custom_show() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("show.customShow", &json!({"name": "Short", "slides": [0, 1]})).unwrap();
        let v = s.execute("show.setup", &json!({"custom": "Short"})).unwrap();
        assert_eq!(v.get("customShow").and_then(Value::as_str), Some("Short"));
        assert!(s.active().unwrap().doc.show.range.is_none());
        s.execute("show.setup", &json!({"custom": ""})).unwrap();
        assert!(s.active().unwrap().doc.show.custom_show.is_none());
    }

    #[test]
    fn delete_rejects_an_invalid_index_and_keeps_the_comments() {
        let mut s = Session::with_new();
        s.execute("comment.add", &json!({"text": "a"})).unwrap();
        s.execute("comment.add", &json!({"text": "b"})).unwrap();
        for bad_index in [json!(-1), json!("2"), json!(1.5)] {
            let r = s.execute("comment.delete", &json!({"index": bad_index}));
            assert!(r.is_err(), "index {bad_index} gave {r:?}");
            assert_eq!(s.active().unwrap().doc.slides[0].comments.len(), 2, "index {bad_index}");
        }
        s.execute("comment.delete", &json!({})).unwrap();
        assert!(s.active().unwrap().doc.slides[0].comments.is_empty());
    }
}

#[cfg(test)]
mod spelling_change_range_tests {
    use crate::{EngineError, Session};
    use serde_json::json;

    #[test]
    fn spelling_change_huge_start_is_bad_params() {
        let mut s = Session::with_new();
        let r = s.execute("insert.textBox", &json!({"text": "Hello"})).unwrap();
        let id = r["id"].clone();
        let err = s.execute("review.spellingChange", &json!({"shape": id, "para": 0, "start": u64::MAX, "word": "Hello", "to": "x"})).unwrap_err();
        assert!(matches!(err, EngineError::BadParams { .. }), "{err:?}");
    }
}

#[cfg(test)]
mod accessibility_contrast_tests {
    use super::*;
    use deckcraft_model::text::{Paragraph, Run, RunKind, RunProps};
    use deckcraft_model::{ColorRef, Fill, Rgba, Shape, ShapeId, ShapeKind, TextBody};
    use serde_json::json;

    fn run(text: &str, color: Rgba) -> Run {
        Run::with(text, RunProps { fill: Some(Fill::solid(ColorRef::rgb(color))), ..Default::default() })
    }

    fn text_shape(id: u32, name: &str, paragraphs: Vec<Paragraph>) -> Shape {
        Shape { id: ShapeId(id), name: name.into(), text: Some(TextBody { paragraphs, ..Default::default() }), ..Default::default() }
    }

    #[test]
    fn accessibility_reports_only_the_table_without_a_header_row() {
        let mut s = Session::with_new();
        let table = json!({"rows": 2, "cols": 2, "data": [["Year", "Students"], ["2025", "412"]]});
        let with_header = s.execute("insert.table", &table).unwrap()["id"].clone();
        let without_header = s.execute("insert.table", &table).unwrap()["id"].clone();
        s.execute("table.options", &json!({"id": with_header, "headerRow": true})).unwrap();
        let baseline = s.execute("review.accessibility", &json!({})).unwrap();
        assert!(baseline.as_array().unwrap().contains(&json!({"slide": 0, "issue": "Missing slide title"})));

        s.execute("table.options", &json!({"id": without_header, "headerRow": false})).unwrap();
        let before = Arc::clone(&s.doc().unwrap().doc);
        let issues = s.execute("review.accessibility", &json!({})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc));
        let (header_issues, other_issues): (Vec<_>, Vec<_>) =
            issues.as_array().unwrap().iter().partition(|issue| issue["issue"] == "Table has no header row");
        assert_eq!(header_issues.len(), 1, "{issues}");
        assert_eq!(header_issues[0]["slide"], 0);
        assert_eq!(header_issues[0]["shape"], without_header);
        assert!(other_issues.into_iter().eq(baseline.as_array().unwrap()));

        s.execute("table.options", &json!({"id": without_header, "headerRow": true})).unwrap();
        assert_eq!(s.execute("review.accessibility", &json!({})).unwrap(), baseline);
    }

    #[test]
    fn contrast_checks_mixed_runs_later_paragraphs_and_group_descendants_once() {
        let mut s = Session::with_new();
        s.edit(|doc, _| {
            let black = Rgba::BLACK;
            let white = Rgba::WHITE;
            let mixed = Paragraph { runs: vec![run("visible", black), run("hidden", white)], ..Default::default() };
            let later = vec![
                Paragraph { runs: vec![run("visible", black)], ..Default::default() },
                Paragraph { runs: vec![run("hidden", white)], ..Default::default() },
            ];
            let child = text_shape(5, "nested text", vec![Paragraph { runs: vec![run("hidden", white)], ..Default::default() }]);
            let group = Shape {
                id: ShapeId(4),
                name: "group".into(),
                descr: "group of text".into(),
                kind: ShapeKind::Group {
                    children: vec![Shape {
                        id: ShapeId(7),
                        name: "nested group".into(),
                        descr: "nested group of text".into(),
                        kind: ShapeKind::Group { children: vec![child], child: Default::default() },
                        ..Default::default()
                    }],
                    child: Default::default(),
                },
                ..Default::default()
            };
            let sl = Arc::make_mut(doc.slides.get_mut(0).ok_or_else(|| bad("test", "no slide"))?);
            sl.shapes = vec![
                text_shape(2, "mixed", vec![mixed]),
                text_shape(3, "later paragraph", later),
                group,
                text_shape(6, "black control", vec![Paragraph { runs: vec![run("visible", black)], ..Default::default() }]),
                text_shape(
                    8,
                    "invisible white runs",
                    vec![Paragraph {
                        runs: vec![run("visible", black), Run { kind: RunKind::Break, ..run("\n", white) }, run("  ", white), run("visible", black)],
                        ..Default::default()
                    }],
                ),
            ];
            Ok(())
        })
        .unwrap();

        let issues = s.execute("review.accessibility", &json!({})).unwrap();
        let contrasts: Vec<_> = issues
            .as_array()
            .unwrap()
            .iter()
            .filter(|issue| issue["issue"].as_str().unwrap_or("").starts_with("Hard-to-read text contrast"))
            .collect();
        assert_eq!(contrasts.len(), 3, "{issues}");
        for id in [2, 3, 5] {
            assert!(contrasts.iter().any(|issue| issue["shape"] == id), "missing shape {id}: {issues}");
        }
        assert!(!contrasts.iter().any(|issue| issue["shape"] == 6), "black control warned: {issues}");
        assert!(!contrasts.iter().any(|issue| issue["shape"] == 8), "white break or spaces warned: {issues}");
    }

    /// #2224: Insert Picture's alt text is the file name, which says nothing; it is reported until
    /// it is described or marked decorative. A description that mentions a file is fine.
    #[test]
    fn alt_text_that_is_a_file_name_is_reported() {
        let png: Vec<u8> = vec![
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 8, 0, 0, 0, 8, 8, 2, 0, 0, 0, 75, 109, 41, 220, 0, 0, 0, 17, 73,
            68, 65, 84, 120, 156, 99, 184, 163, 161, 129, 21, 49, 12, 45, 9, 0, 123, 123, 75, 1, 251, 162, 81, 240, 0, 0, 0, 0, 73, 69, 78, 68, 174,
            66, 96, 130,
        ];
        let mut s = Session::with_new();
        let id = s.execute("insert.picture", &json!({"data": crate::cmd::base64_encode(&png), "name": "IMG_2041.png"})).unwrap()["id"].clone();
        let named = |s: &mut Session| {
            let issues = s.execute("review.accessibility", &json!({})).unwrap();
            issues.as_array().unwrap().iter().filter(|i| i["shape"] == id && i["issue"] == "Alternative text is a file name").count()
        };
        assert_eq!(named(&mut s), 1);
        for (text, decorative, expected) in [
            ("photo.JPEG", false, 1),
            ("C:\\Users\\me\\Pictures\\holiday.png", false, 1),
            ("A red square", false, 0),
            ("A red square, from IMG_2041.png", false, 0),
            ("IMG_2041.png", true, 0),
        ] {
            s.execute("shape.altText", &json!({"text": text, "decorative": decorative, "ids": [id]})).unwrap();
            assert_eq!(named(&mut s), expected, "{text:?} decorative {decorative}");
        }
        // A file name with spaces is reported when it is the picture's own file's.
        let mut s = Session::with_new();
        let id =
            s.execute("insert.picture", &json!({"data": crate::cmd::base64_encode(&png), "name": "Screenshot 2024 at 10.00.png"})).unwrap()["id"]
                .clone();
        let issues = s.execute("review.accessibility", &json!({})).unwrap();
        assert!(issues.as_array().unwrap().iter().any(|i| i["shape"] == id && i["issue"] == "Alternative text is a file name"), "{issues}");
        assert!(!is_file_name("Version 2.0", None), "a version number is not a picture's extension");
        assert!(!is_file_name(".png", None));
        assert!(!is_file_name("A red square, from IMG_2041.png", None));
        // A file name with spaces counts by its shape, with or without the picture's own name.
        assert!(is_file_name("Screenshot 2024 at 10.00.png", Some("Screenshot 2024 at 10.00.png")));
        assert!(is_file_name("Screenshot 2024 at 10.00.png", None), "a spaced name is recognised after the media item is renamed");
    }

    fn test_png() -> Vec<u8> {
        vec![
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 8, 0, 0, 0, 8, 8, 2, 0, 0, 0, 75, 109, 41, 220, 0, 0, 0, 17, 73,
            68, 65, 84, 120, 156, 99, 184, 163, 161, 129, 21, 49, 12, 45, 9, 0, 123, 123, 75, 1, 251, 162, 81, 240, 0, 0, 0, 0, 73, 69, 78, 68, 174,
            66, 96, 130,
        ]
    }

    fn file_name_issue_count(s: &mut Session) -> usize {
        s.execute("review.accessibility", &json!({}))
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter(|issue| issue["issue"] == "Alternative text is a file name")
            .count()
    }

    fn pptx_round_trip(s: &mut Session) {
        let saved = s.execute("file.saveBytes", &json!({"format": "pptx"})).unwrap();
        s.execute("file.openBytes", &json!({"name": "deck.pptx", "data": saved["data"]})).unwrap();
    }

    // Synthetic slides made with the engine's own authoring commands.
    fn reading_order_slide(s: &mut Session, group: bool, decorative: bool, title_last: bool) {
        let slide = s.execute("slide.new", &json!({"layout": "titleOnly", "title": "Project overview"})).unwrap();
        let index = slide["index"].as_u64().unwrap() as usize;
        let shapes = &s.doc().unwrap().doc.slides[index].shapes;
        let title = shapes.iter().find(|shape| shape.ph_type().is_some_and(|kind| kind.is_title())).unwrap().id;
        let body = s.execute("insert.textBox", &json!({"rect": [100, 220, 220, 80], "text": "First project step"})).unwrap()["id"].clone();
        let object = if group {
            let other = s.execute("insert.textBox", &json!({"rect": [350, 220, 220, 80], "text": "Second project step"})).unwrap()["id"].clone();
            s.execute("arrange.group", &json!({"ids": [body, other]})).unwrap()["id"].clone()
        } else {
            body
        };
        if group || decorative {
            s.execute("shape.altText", &json!({"ids": [object], "text": "Project steps", "decorative": decorative})).unwrap();
        }
        if title_last {
            s.execute("arrange.reorder", &json!({"id": title, "index": 1})).unwrap();
        }
    }

    #[test]
    fn accessibility_flags_a_late_title_after_pptx_round_trip() {
        let mut s = Session::with_new();
        reading_order_slide(&mut s, false, false, false);
        reading_order_slide(&mut s, false, false, true);
        reading_order_slide(&mut s, false, true, true);
        reading_order_slide(&mut s, true, true, true);
        reading_order_slide(&mut s, true, false, true);
        pptx_round_trip(&mut s);

        let before = Arc::clone(&s.doc().unwrap().doc);
        assert_eq!(before.slides.len(), 6);
        let expected: Vec<_> = [2, 5]
            .into_iter()
            .map(|i| {
                let title = &before.slides[i].shapes[1];
                assert!(title.ph_type().is_some_and(|kind| kind.is_title()));
                json!({"slide": i, "shape": title.id, "name": title.name, "issue": TITLE_READING_ORDER_ISSUE})
            })
            .collect();

        let findings = s.execute("review.accessibility", &json!({})).unwrap();
        let (reading_order, other): (Vec<_>, Vec<_>) =
            findings.as_array().unwrap().iter().partition(|item| item["issue"] == TITLE_READING_ORDER_ISSUE);
        assert!(reading_order.into_iter().eq(&expected), "{findings}");
        assert!(other.contains(&&json!({"slide": 0, "issue": "Missing slide title"})), "{findings}");
        assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc));
    }

    #[test]
    fn spaced_file_names_are_recognised_by_shape() {
        for name in [
            "Screenshot 2024 at 10.00.png",
            "rough draft preview.png",
            "Screen Shot 2024-11-30 at 09.41.12.png",
            r"C:\Users\Me\My Pictures\holiday.png",
            r"C:\Users\Jane, Doe\Pictures\holiday.png",
        ] {
            assert!(is_file_name(name, None), "{name:?} is a file name");
        }
        assert!(
            is_file_name("Screenshot 2024 at 10.00.png", Some("image1.png")),
            "the shape rule works when the media item was renamed by the round trip"
        );
        for text in [
            "A red square, from IMG_2041.png",
            "A red square, from photos/IMG_2041.png",
            "A red square from IMG_2041.png",
            "A Red Square From IMG_2041.png",
            "A comparison of IMG_2041.png and IMG_2042.png",
            "Portrait of Dr. A. Smith.png",
            "Three markers in the upper corner of caption alt.png",
            "The chart shows revenue in 2024.png",
            "Version 2.0",
            ".png",
            "A red square",
        ] {
            assert!(!is_file_name(text, None), "{text:?} is not a file name");
        }
        for name in ["IMG_2041.png", "photo.JPEG", r"C:\Users\me\Pictures\holiday.png"] {
            assert!(is_file_name(name, None), "{name:?} is still a file name");
        }
        assert!(is_file_name("Screenshot 2024 at 10.00.png", Some("Screenshot 2024 at 10.00.png")));
    }

    #[test]
    fn a_spaced_picture_file_name_is_still_reported_after_a_pptx_round_trip() {
        let png = test_png();
        let mut s = Session::with_new();
        s.execute("insert.picture", &json!({"data": crate::cmd::base64_encode(&png), "name": "Screenshot 2024 at 10.00.png"})).unwrap();
        assert_eq!(file_name_issue_count(&mut s), 1, "reported before the save");

        pptx_round_trip(&mut s);

        let doc = s.execute("document.inspect", &json!({})).unwrap();
        assert!(doc["media"].as_array().unwrap().iter().any(|m| m["name"] == "image1.png"), "the round trip renamed the media item: {doc}");
        let slide = s.execute("slide.inspect", &json!({"index": 0})).unwrap();
        assert!(
            slide["shapes"].as_array().unwrap().iter().any(|sh| sh["altText"] == "Screenshot 2024 at 10.00.png"),
            "the alt text survives the round trip: {slide}"
        );
        assert_eq!(file_name_issue_count(&mut s), 1, "reported after the save and reopen");
    }

    #[test]
    fn a_description_that_mentions_a_file_is_not_reported_after_a_pptx_round_trip() {
        let png = test_png();
        let mut s = Session::with_new();
        let id = s.execute("insert.picture", &json!({"data": crate::cmd::base64_encode(&png), "name": "IMG_2041.png"})).unwrap()["id"].clone();
        s.execute("shape.altText", &json!({"text": "A red square, from IMG_2041.png", "ids": [id]})).unwrap();
        assert_eq!(file_name_issue_count(&mut s), 0, "a description that mentions a file is clear");

        pptx_round_trip(&mut s);

        let slide = s.execute("slide.inspect", &json!({"index": 0})).unwrap();
        assert!(
            slide["shapes"].as_array().unwrap().iter().any(|sh| sh["altText"] == "A red square, from IMG_2041.png"),
            "the description survives the round trip: {slide}"
        );
        assert_eq!(file_name_issue_count(&mut s), 0, "the description stays clear after the round trip");
    }

    #[test]
    fn a_decorative_picture_with_a_spaced_file_name_is_not_reported_after_a_pptx_round_trip() {
        let png = test_png();
        let mut s = Session::with_new();
        let id =
            s.execute("insert.picture", &json!({"data": crate::cmd::base64_encode(&png), "name": "Screenshot 2024 at 10.00.png"})).unwrap()["id"]
                .clone();
        s.execute("shape.altText", &json!({"text": "Screenshot 2024 at 10.00.png", "decorative": true, "ids": [id]})).unwrap();
        assert_eq!(file_name_issue_count(&mut s), 0, "a decorative picture is exempt");

        pptx_round_trip(&mut s);

        let slide = s.execute("slide.inspect", &json!({"index": 0})).unwrap();
        assert!(
            slide["shapes"].as_array().unwrap().iter().any(|sh| sh["altText"] == "Screenshot 2024 at 10.00.png"),
            "the alt text survives, so only decorative suppresses the finding: {slide}"
        );
        assert_eq!(file_name_issue_count(&mut s), 0, "the decorative picture stays exempt after the round trip");
    }

    #[test]
    fn one_word_names_and_paths_are_still_reported_after_a_pptx_round_trip() {
        let png = test_png();
        let mut s = Session::with_new();
        let id = s.execute("insert.picture", &json!({"data": crate::cmd::base64_encode(&png), "name": "IMG_2041.png"})).unwrap()["id"].clone();
        assert_eq!(file_name_issue_count(&mut s), 1, "the inserted file name is reported");

        s.execute("shape.altText", &json!({"text": r"C:\Users\me\Pictures\holiday.png", "ids": [id]})).unwrap();
        assert_eq!(file_name_issue_count(&mut s), 1, "a one-word path is reported");

        pptx_round_trip(&mut s);

        let slide = s.execute("slide.inspect", &json!({"index": 0})).unwrap();
        assert!(
            slide["shapes"].as_array().unwrap().iter().any(|sh| sh["altText"] == r"C:\Users\me\Pictures\holiday.png"),
            "the path survives the round trip: {slide}"
        );
        assert_eq!(file_name_issue_count(&mut s), 1, "the one-word path is still reported after the round trip");
    }

    /// The file-name findings for one shape.
    fn named(s: &mut Session, id: &Value) -> usize {
        s.execute("review.accessibility", &json!({}))
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter(|issue| issue["shape"] == *id && issue["issue"] == "Alternative text is a file name")
            .count()
    }

    /// #2549: Insert Video and Insert Audio set the clip's alt text to its file name, the way
    /// Insert Picture does, and a clip's alt text keeps the image names the picture rule caught.
    #[test]
    fn a_clip_named_after_its_file_is_reported() {
        let mut s = Session::with_new();
        let video = s
            .execute(
                "insert.video",
                &json!({"name": "clip.mp4", "data": crate::cmd::base64_encode(include_bytes!("../../../media/tests/fixtures/clip-h264.mp4"))}),
            )
            .unwrap()["id"]
            .clone();
        let audio = s
            .execute(
                "insert.audio",
                &json!({"name": "tone.wma", "data": crate::cmd::base64_encode(include_bytes!("../../../media/tests/fixtures/tone.wma"))}),
            )
            .unwrap()["id"]
            .clone();
        assert_eq!(named(&mut s, &video), 1, "a video named after its file");
        assert_eq!(named(&mut s, &audio), 1, "an audio clip named after its file");

        // A spaced media name is caught by the media rule: three words and a media container.
        s.execute("shape.altText", &json!({"text": "Podcast Episode 12.wma", "ids": [audio]})).unwrap();
        assert_eq!(named(&mut s, &audio), 1, "a spaced media name is reported");
        s.execute("shape.altText", &json!({"text": "tone.wma", "ids": [audio]})).unwrap();

        // A description that only mentions the file is prose, as it is for a picture.
        s.execute("shape.altText", &json!({"text": "A clip of traffic, from clip.mp4", "ids": [video]})).unwrap();
        assert_eq!(named(&mut s, &video), 0, "a description that mentions the file is clear");

        // A description that names an image as well as the clip is prose too: the image name is a
        // file, so the sentence is not a file name (#2549).
        s.execute("shape.altText", &json!({"text": "A comparison of IMG_2041.png and Clip_2.mp4", "ids": [video]})).unwrap();
        assert_eq!(named(&mut s, &video), 0, "a description that names an image and the clip is clear");

        // An image file name in a clip's alt text was reported before and stays reported.
        for text in ["diagram.png", "IMG 2041.png"] {
            s.execute("shape.altText", &json!({"text": text, "ids": [video]})).unwrap();
            assert_eq!(named(&mut s, &video), 1, "{text:?} in a clip's alt text is still reported");
        }

        // The MP4 family is wider than `.mp4`, `.m4a`, `.m4b` and `.mov`: Insert Video types any
        // `ftyp` file as video/mp4, so its other container names are media file names too (#2549).
        for text in ["clip.3g2", "clip.f4v", "clip.m4p"] {
            s.execute("shape.altText", &json!({"text": text, "ids": [video]})).unwrap();
            assert_eq!(named(&mut s, &video), 1, "{text:?} is a media file name");
        }

        // A media container is a clip's file name, not a picture's.
        let picture =
            s.execute("insert.picture", &json!({"data": crate::cmd::base64_encode(&test_png()), "name": "IMG_2041.png"})).unwrap()["id"].clone();
        assert_eq!(named(&mut s, &picture), 1, "the picture's own file name is reported");
        s.execute("shape.altText", &json!({"text": "clip.mp4", "ids": [picture, video]})).unwrap();
        assert_eq!(named(&mut s, &picture), 0, "a video file name is not a picture's");
        assert_eq!(named(&mut s, &video), 1, "the clip is still reported");
    }

    /// #2549: Insert Audio takes the `.mka` and `.weba` containers as `audio/webm`, and a spaced
    /// media file name is still reported once the PPTX round trip has renamed the clip's media item,
    /// so only the extension rule can find it.
    #[test]
    fn a_spaced_media_file_name_is_still_reported_after_a_pptx_round_trip() {
        let mut s = Session::with_new();
        // An embedded Matroska header, which the extension types as audio/webm.
        let mka = vec![0x1A, 0x45, 0xDF, 0xA3, 0x01, 0x00, 0x00, 0x00];
        let id =
            s.execute("insert.audio", &json!({"name": "Podcast Episode 12.mka", "data": crate::cmd::base64_encode(&mka)})).unwrap()["id"].clone();
        assert_eq!(named(&mut s, &id), 1, "the inserted file name is reported");

        s.execute("shape.altText", &json!({"text": "Podcast Episode 12.weba", "ids": [id]})).unwrap();
        assert_eq!(named(&mut s, &id), 1, "a `.weba` name is a media file name");

        s.execute("shape.altText", &json!({"text": "Podcast Episode 12.wma", "ids": [id]})).unwrap();
        assert_eq!(file_name_issue_count(&mut s), 1, "a spaced media name is reported");

        pptx_round_trip(&mut s);

        let doc = s.execute("document.inspect", &json!({})).unwrap();
        let media_names: Vec<&str> = doc["media"].as_array().unwrap().iter().filter_map(|m| m["name"].as_str()).collect();
        assert!(
            media_names.iter().all(|name| !name.eq_ignore_ascii_case("Podcast Episode 12.mka")),
            "the round trip renamed the media item, as it does a picture's: {doc}"
        );
        assert!(
            media_names.iter().all(|name| !name.eq_ignore_ascii_case("Podcast Episode 12.wma")),
            "no media item carries the alt text, so the exact-name rule cannot report it: {doc}"
        );
        let slide = s.execute("slide.inspect", &json!({"index": 0})).unwrap();
        assert!(
            slide["shapes"].as_array().unwrap().iter().any(|sh| sh["altText"] == "Podcast Episode 12.wma"),
            "the alt text survives the round trip: {slide}"
        );
        assert_eq!(file_name_issue_count(&mut s), 1, "the spaced media name is still reported after the round trip");
    }

    #[test]
    fn accessibility_checks_the_complete_visible_label_of_each_text_link() {
        use deckcraft_model::Table;
        use deckcraft_model::text::{Action, Hyperlink, RunKind};

        let props = RunProps {
            link: Some(Hyperlink {
                action: Action::Url { url: "https://example.org/syllabus".into() },
                tooltip: String::new(),
                highlight_click: false,
                sound: None,
                stop_sound: false,
                zoom_return: None,
            }),
            ..Default::default()
        };
        let linked = |label| Run::with(label, props.clone());
        let bold = |label| Run::with(label, RunProps { bold: Some(true), ..props.clone() });
        let soft_break = || Run { kind: RunKind::Break, ..linked("") };
        let mut other = linked("Read more");
        other.props.link.as_mut().unwrap().action = Action::Url { url: "https://example.org/reading".into() };
        let cases = [
            (vec![linked(" HERE ")], 1),
            (vec![bold("ClIcK "), linked("HeRe")], 1),
            (vec![linked("Click"), soft_break(), linked("here")], 1),
            (vec![linked("link")], 1),
            (vec![linked("More")], 1),
            (vec![linked("read more")], 1),
            (vec![linked("HTTPS://"), bold("example.org/reading?term=2026")], 1),
            (vec![linked("https://example.org/"), soft_break(), linked("reading")], 0),
            (vec![bold("click here"), Run::new(""), linked(" for the syllabus")], 0),
            (vec![Run::new("here"), Run::new("https://example.org/")], 0),
            (vec![linked("https://example.org/"), bold(" is the course website")], 0),
            (vec![linked("Here"), other.clone()], 2),
            (vec![linked("Link"), Run::new(" / "), bold("More")], 2),
        ];
        let inherited_cases =
            [(vec![Run::new("Here")], 1), (vec![Run::new("Read more about "), linked("more")], 0), (vec![Run::new("Here "), other], 2)];
        let mut s = Session::with_new();
        let mut expected = Vec::new();
        s.edit(|doc, _| {
            let sl = Arc::make_mut(doc.slides.get_mut(0).ok_or_else(|| bad("test", "no slide"))?);
            let mut add_case = |id, kind, text, count| {
                let name = format!("Link {id}");
                for _ in 0..count {
                    expected.push(json!({"slide": 0, "shape": id, "name": name, "issue": "Link text is not descriptive"}));
                }
                sl.shapes.push(Shape { id: ShapeId(id), name, kind, text, ..Default::default() });
            };
            for (index, (runs, count)) in cases.into_iter().enumerate() {
                let text = TextBody { paragraphs: vec![Paragraph { runs, ..Default::default() }], ..Default::default() };
                add_case(index as u32 + 10, ShapeKind::Shape, Some(text), count);
            }
            for (index, (runs, count)) in inherited_cases.into_iter().enumerate() {
                let paragraph = Paragraph { runs, def_props: props.clone(), ..Default::default() };
                let text = TextBody { paragraphs: vec![paragraph], ..Default::default() };
                add_case(index as u32 + 40, ShapeKind::Shape, Some(text), count);
            }
            let mut table = Table::new(1, 2, 80.0, 20.0);
            let cells = &mut table.rows[0].cells;
            cells[0].grid_span = 2;
            cells[1].h_merge = true;
            for cell in cells {
                cell.text.paragraphs = vec![Paragraph { runs: vec![linked("Here")], ..Default::default() }];
            }
            add_case(30, ShapeKind::Table(table), None, 1);
            Ok(())
        })
        .unwrap();

        let before = Arc::clone(&s.doc().unwrap().doc);
        let issues = s.execute("review.accessibility", &json!({})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc));
        let actual: Vec<_> = issues.as_array().unwrap().iter().filter(|issue| issue["issue"] == "Link text is not descriptive").cloned().collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn accessibility_checks_list_style_and_whole_shape_link_labels() {
        use deckcraft_model::text::{Action, Hyperlink, LevelStyle};
        use deckcraft_model::{Table, TextBody};

        let url = "https://example.org/syllabus";
        let hyperlink =
            |action| Hyperlink { action, tooltip: String::new(), highlight_click: false, sound: None, stop_sound: false, zoom_return: None };
        let same = hyperlink(Action::Url { url: url.into() });
        let other = hyperlink(Action::Url { url: "https://example.org/reading".into() });
        let mut inherited = TextBody::from_text("Here");
        inherited.paragraphs[0].level = 1;
        inherited.list_style.set(1, LevelStyle { run: RunProps { link: Some(same.clone()), ..Default::default() }, ..Default::default() });
        let mut paragraph_override = inherited.clone();
        paragraph_override.paragraphs[0].def_props.link = Some(other.clone());
        let mut run_override = inherited.clone();
        run_override.paragraphs[0].def_props.link = Some(same.clone());
        run_override.paragraphs[0].runs[0].props.link = Some(other);
        let mut action_run = TextBody::from_text("More");
        action_run.paragraphs[0].runs[0].props.link = Some(hyperlink(Action::NextSlide));
        let mut same_with_tooltip = same.clone();
        same_with_tooltip.tooltip = "Syllabus".into();

        let cases = [
            (TextBody::from_text("Click\nhere"), None),
            (inherited.clone(), None),
            (inherited.clone(), Some(same_with_tooltip)),
            (paragraph_override, Some(same.clone())),
            (run_override, Some(same.clone())),
            (TextBody::from_text("Course syllabus"), Some(same)),
            (TextBody::from_text("More"), Some(hyperlink(Action::NextSlide))),
            (action_run.clone(), None),
        ];
        let mut s = Session::with_new();
        s.edit(|doc, _| {
            let sl = Arc::make_mut(doc.slides.get_mut(0).ok_or_else(|| bad("test", "no slide"))?);
            for (index, (text, click)) in cases.into_iter().enumerate() {
                sl.shapes.push(Shape { id: ShapeId(index as u32 + 60), text: Some(text), click, ..Default::default() });
            }
            let mut table = Table::new(1, 1, 80.0, 20.0);
            table.rows[0].cells[0].text = inherited;
            sl.shapes.push(Shape { id: ShapeId(70), kind: ShapeKind::Table(table), ..Default::default() });
            Ok(())
        })
        .unwrap();
        s.execute("edit.select", &json!({"ids": [60]})).unwrap();
        s.execute("insert.hyperlink", &json!({"url": url})).unwrap();
        let before = Arc::clone(&s.doc().unwrap().doc);
        let issues = s.execute("review.accessibility", &json!({})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc));
        let ids: Vec<_> = issues
            .as_array()
            .unwrap()
            .iter()
            .filter(|issue| issue["issue"] == "Link text is not descriptive")
            .map(|issue| issue["shape"].as_u64().unwrap())
            .collect();
        assert_eq!(ids, [60, 61, 62, 63, 63, 64, 64, 70]);
    }
}
