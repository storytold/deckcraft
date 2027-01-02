//! Review tab: comments, spelling, accessibility; Slide Show requests.

use std::sync::Arc;

use deckcraft_geom::Xfrm;
use deckcraft_model::resolve::{self, Ctx};
use deckcraft_model::text::{Action, Hyperlink, TextBody};
use deckcraft_model::{Comment, InkStroke, LaserSample, LaserTrace, MediaClip, Rgba, Shape, ShapeId, ShapeKind};
use serde_json::{Value, json};

use super::edit::walk_mut;
use super::{
    CommandSpec, NO_ID_SPACE, RECORDED_INK, always, bad, base64_decode, bool_or, bool_param, cmd, f64_or, has_doc, has_slide, has_text, id_param,
    is_recorded_ink, mark_recorded, ok, opt_usize_param, recording_tag, str_param, usize_param,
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
            "{type?: speaker|browsed|kiosk, loop?: bool, noNarration?, noAnimation?, useTimings?, showMediaControls?, from?, to?, custom?: name, laserColor?: red|green|blue|[r,g,b]}",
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
        cmd!(
            noundo "show.record",
            "Record Slide Show",
            ["Slide Show", "Record"],
            None,
            "{from?: index} → starts the show and keeps timings, narration, pen ink and laser",
            has_slide,
            record_show
        ),
        cmd!(
            noundo "show.preview",
            "Preview",
            ["Slide Show", "Record"],
            None,
            "{from?: index} → plays the deck with the timings and narration already recorded, saving nothing",
            has_slide,
            preview_show
        ),
        cmd!(
            "ink.stroke",
            "Record Ink",
            ["Slide Show", "Record"],
            None,
            "{points: [[x, y, pressure?]], index?: slide, width?, color?: [r, g, b], highlighter?, at?: ms from the slide's entry}",
            has_slide,
            ink_stroke
        ),
        cmd!(
            "show.narration",
            "Record Narration",
            ["Slide Show", "Record"],
            None,
            "{data: base64 wav | path | token (a staged media token), name?, index?: slide} → replaces the slide's Narration audio",
            has_slide,
            narration
        ),
        cmd!(
            "show.laser",
            "Record Laser",
            ["Slide Show", "Record"],
            None,
            "{points: [[x, y, tMs, hidden?]], index?: slide, color?: [r, g, b]} → replaces the slide's laser trace",
            has_slide,
            laser
        ),
        cmd!(
            "show.clearTiming",
            "Clear Timing on Current Slide",
            ["Slide Show", "Clear"],
            None,
            "{index?: slide} → clears that slide's advance-after time",
            has_slide,
            clear_timing
        ),
        cmd!(
            "show.clearTimingAll",
            "Clear Timing on All Slides",
            ["Slide Show", "Clear"],
            None,
            "{} → clears every slide's advance-after time",
            has_slide,
            clear_timing_all
        ),
        cmd!(
            "show.clearNarration",
            "Clear Narration on Current Slide",
            ["Slide Show", "Clear"],
            None,
            "{index?: slide} → removes that slide's narration audio",
            has_slide,
            clear_narration
        ),
        cmd!(
            "show.clearNarrationAll",
            "Clear Narration on All Slides",
            ["Slide Show", "Clear"],
            None,
            "{} → removes narration audio from every slide",
            has_slide,
            clear_narration_all
        ),
        cmd!(
            discover has_recording,
            "show.clearRecording",
            "Clear Recording",
            ["Record", "Edit"],
            None,
            "{scope?: current|all, index?: slide} → {cleared, slides} (narration, recorded camera/screen media, recorded ink, laser and advance timings; ordinary media and user ink stay)",
            has_doc,
            clear_recording
        ),
        cmd!(
            "show.resetCameo",
            "Reset to Cameo",
            ["Record", "Edit"],
            None,
            "{scope?: current|all, index?: slide} → {reset, slides} (drops a recorded camera clip, restores the live feed and the default bottom-right placement and size)",
            has_any_cameo,
            reset_cameo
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

fn accessibility(s: &mut Session, _p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let mut out = vec![];
    for (i, sl) in st.doc.slides.iter().enumerate() {
        let ctx = Ctx::for_slide(&st.doc, sl);
        if sl.title().trim().is_empty() {
            out.push(json!({"slide": i, "issue": "Missing slide title"}));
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
    s.ui_requests.push(UiRequest::StartShow { from, record: false, preview: false });
    Ok(json!({"from": from}))
}

fn record_show(s: &mut Session, p: &Value) -> Result<Value> {
    let n = s.doc()?.doc.slides.len();
    if n == 0 {
        return Err(bad("show.record", "no slides"));
    }
    // A `from` past the deck is refused, as the other show commands refuse an index that is not a
    // slide: a recording that quietly starts on the last slide records a take the caller did not ask for.
    let from = opt_usize_param(p, "from", "show.record")?.unwrap_or(0);
    if from >= n {
        return Err(bad("show.record", format!("`from` is not a slide: {from}")));
    }
    s.ui_requests.push(UiRequest::StartShow { from, record: true, preview: false });
    Ok(json!({"from": from, "record": true}))
}

fn preview_show(s: &mut Session, p: &Value) -> Result<Value> {
    let n = s.doc()?.doc.slides.len();
    if n == 0 {
        return Err(bad("show.preview", "no slides"));
    }
    let from = opt_usize_param(p, "from", "show.preview")?.unwrap_or(0).min(n - 1);
    s.ui_requests.push(UiRequest::StartShow { from, record: false, preview: true });
    Ok(json!({"from": from, "preview": true}))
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
        apply_laser_color(sh, p)?;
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

fn target_slide(s: &Session, p: &Value, id: &str) -> Result<usize> {
    // A malformed `index` is refused rather than read as "the current slide": these commands
    // overwrite recorded data, so a wrong type must not pick a slide. Absent or `null` keeps
    // the current slide, matching `slide_scope` and `recording_scope`.
    let st = s.doc()?;
    let index = opt_usize_param(p, "index", id)?.unwrap_or(st.selection.slide);
    if index >= st.doc.slides.len() {
        return Err(bad(id, format!("no slide {index}")));
    }
    Ok(index)
}

fn ink_stroke(s: &mut Session, p: &Value) -> Result<Value> {
    let index = target_slide(s, p, "ink.stroke")?;
    let st = s.doc()?;
    let points = ink_points(p)?;
    if points.len() < 2 {
        return Err(bad("ink.stroke", "need at least two points"));
    }
    let width = p.get("width").and_then(Value::as_f64).filter(|w| w.is_finite()).unwrap_or(2.25).clamp(0.25, 40.0);
    let color = ink_color(p).unwrap_or(st.doc.show.pen_color);
    let highlighter = bool_or(p, "highlighter", false);
    // A recording keeps when each stroke was drawn, so a preview can reveal it on time.
    let at_ms = p.get("at").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok());
    let n = points.len();
    let replace = bool_or(p, "replace", false);
    let stroke = InkStroke { points, color, width, highlighter, at_ms };
    s.edit(|doc, _| {
        let Some(sl) = doc.slides.get_mut(index) else {
            return Err(bad("ink.stroke", format!("no slide {index}")));
        };
        if replace {
            // A duplicated recorded-ink layer keeps its tag: clearing only the last one would
            // leave the earlier take's ink in the deck. Grouped tagged layers are cleared too,
            // and untagged user ink is never touched.
            walk_mut(&mut Arc::make_mut(sl).shapes, &mut |sh| {
                if is_recorded_ink(sh)
                    && let ShapeKind::Ink { strokes } = &mut sh.kind
                {
                    strokes.clear();
                }
            });
        }
        let existing = Arc::make_mut(sl).shapes.iter().rev().find(|sh| is_recorded_ink(sh)).map(|sh| sh.id);
        let id = if let Some(id) = existing {
            id
        } else {
            let id = ShapeId(doc.alloc_id().ok_or_else(|| bad("ink.stroke", NO_ID_SPACE))?);
            let size = doc.slide_size;
            let Some(sl) = doc.slides.get_mut(index) else {
                return Err(bad("ink.stroke", format!("no slide {index}")));
            };
            let mut sh = Shape {
                id,
                name: "Ink".into(),
                xfrm: Some(Xfrm::new(0.0, 0.0, size.width, size.height)),
                kind: ShapeKind::Ink { strokes: vec![] },
                ..Default::default()
            };
            mark_recorded(&mut sh, RECORDED_INK);
            Arc::make_mut(sl).shapes.push(sh);
            id
        };
        let Some(sl) = doc.slides.get_mut(index) else {
            return Err(bad("ink.stroke", format!("no slide {index}")));
        };
        if let Some(sh) = deckcraft_model::find_shape_mut(&mut Arc::make_mut(sl).shapes, id)
            && let ShapeKind::Ink { strokes } = &mut sh.kind
        {
            strokes.push(stroke);
        }
        Ok(())
    })?;
    Ok(json!({"index": index, "points": n}))
}

/// Up to 4096 finite points. A missing pressure is 0.5.
fn ink_points(p: &Value) -> Result<Vec<(f64, f64, f32)>> {
    let raw = p.get("points").and_then(Value::as_array).ok_or_else(|| bad("ink.stroke", "missing `points`"))?;
    let mut out = Vec::new();
    for pt in raw.iter().take(4096) {
        let Some(a) = pt.as_array() else { continue };
        let (Some(x), Some(y)) = (a.first().and_then(Value::as_f64), a.get(1).and_then(Value::as_f64)) else { continue };
        if !x.is_finite() || !y.is_finite() || x.abs() > 1.0e7 || y.abs() > 1.0e7 {
            continue;
        }
        let pressure = a.get(2).and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(0.5).clamp(0.0, 1.0);
        out.push((x, y, pressure as f32));
    }
    Ok(out)
}

fn ink_color(p: &Value) -> Option<Rgba> {
    p.get("color").and_then(rgba_value)
}

fn rgba_value(v: &Value) -> Option<Rgba> {
    let a = v.as_array()?;
    let byte = |i: usize| -> Option<u8> {
        let v = a.get(i)?;
        let n = v.as_u64().or_else(|| v.as_f64().filter(|x| x.is_finite()).map(|x| x.round() as u64))?;
        Some(n.min(255) as u8)
    };
    Some(Rgba::rgb(byte(0)?, byte(1)?, byte(2)?))
}

/// PowerPoint's three laser-pointer colours, or an explicit `[r, g, b]`.
fn apply_laser_color(sh: &mut deckcraft_model::ShowSettings, p: &Value) -> Result<()> {
    // `null` is how a control-channel client spells an optional key: it means "absent", as in
    // `slide_scope`, `recording_scope` and `target_slide`.
    let Some(v) = p.get("laserColor").filter(|v| !v.is_null()) else { return Ok(()) };
    let c = match v {
        Value::String(s) => match s.to_ascii_lowercase().as_str() {
            "red" => Rgba::rgb(255, 0, 0),
            "green" => Rgba::rgb(0, 255, 0),
            "blue" => Rgba::rgb(0, 0, 255),
            _ => return Err(bad("show.setup", "laserColor is red, green, blue, or [r, g, b]")),
        },
        Value::Array(_) => rgba_value(v).ok_or_else(|| bad("show.setup", "laserColor needs three channels"))?,
        _ => return Err(bad("show.setup", "laserColor is red, green, blue, or [r, g, b]")),
    };
    sh.laser_color = c;
    Ok(())
}

/// Embed a WAV as the slide's narration. A later recording replaces the slide's existing narration
/// clip (a media shape with `narration: true`); a shape merely named "Narration" stays.
fn narration(s: &mut Session, p: &Value) -> Result<Value> {
    let index = target_slide(s, p, "show.narration")?;
    let (name, bytes) = if let Some(token) = p.get("token").and_then(Value::as_u64) {
        let bytes = s.staged_media(token).ok_or_else(|| bad("show.narration", "the staged narration is no longer available"))?;
        let name = p.get("name").and_then(Value::as_str).filter(|n| !n.trim().is_empty()).unwrap_or("narration.wav").to_string();
        (name, bytes)
    } else {
        super::insert::media_bytes(p, "show.narration")?
    };
    if bytes.len() > 48_000_000 {
        return Err(bad("show.narration", "audio is too long"));
    }
    if bytes.len() < 44 {
        return Err(bad("show.narration", "audio is too short"));
    }
    let name = if name.is_empty() || name == "media" { "narration.wav".to_string() } else { name };
    // The bytes are typed from the source file's own name: `content_type` reads `.mka`, `.m4a`
    // and `.ogv` off it, so a display name (`name: "Narration"`) must not decide what the audio is.
    let ct = super::insert::content_type(&super::insert::detect_name(p, &name), &bytes);
    if !ct.starts_with("audio/") {
        return Err(bad("show.narration", format!("{name} is not an audio file")));
    }
    let owned = Arc::new(bytes);
    let info = deckcraft_media::probe(&owned).map_err(|e| bad("show.narration", e.to_string()))?;
    if info.audio.is_none() {
        return Err(bad("show.narration", format!("{name} has no audio")));
    }
    let duration_ms = info.duration_ms.min(u32::MAX as u64) as u32;
    if duration_ms < 200 {
        return Err(bad("show.narration", "shorter than 0.2 s"));
    }
    let data = Arc::try_unwrap(owned).unwrap_or_else(|a| (*a).clone());
    let bytes_len = data.len();
    let id = s.edit(|doc, _| {
        let media = doc.add_media(&name, ct, data).ok_or_else(|| bad("show.narration", NO_ID_SPACE))?;
        let size = doc.slide_size;
        let rect = Xfrm::new((size.width - 36.0).max(0.0), (size.height - 36.0).max(0.0), 32.0, 32.0);
        let clip = MediaClip {
            media,
            video: false,
            volume: 1.0,
            autoplay: true,
            narration: true,
            hide_while_not_playing: true,
            duration_ms,
            ..Default::default()
        };
        // Only clips this command wrote before are replaced: a shape merely named "Narration"
        // may be the user's text box, picture or group, and its content must survive. A take
        // grouped with other shapes keeps its tag and must still be found and replaced; a
        // duplicated group can leave several flagged clips on the slide, so every one is
        // collected: the first is replaced in place and the rest are removed with their
        // animations, and all their bytes are released unless something else still uses them.
        let mut found: Vec<(ShapeId, bool, deckcraft_model::MediaId, Option<deckcraft_model::MediaId>)> = Vec::new();
        if let Some(sl) = doc.slides.get(index) {
            deckcraft_model::walk(&sl.shapes, &mut |sh, depth| {
                if let ShapeKind::Media(c) = &sh.kind
                    && c.narration
                {
                    found.push((sh.id, depth > 0, c.media, c.poster));
                }
            });
        }
        let (existing, nested) = match found.first() {
            Some((id, nested, _, _)) => (Some(*id), *nested),
            None => (None, false),
        };
        let id = if let Some(id) = existing {
            id
        } else {
            let id = ShapeId(doc.alloc_id().ok_or_else(|| bad("show.narration", NO_ID_SPACE))?);
            let Some(sl) = doc.slides.get_mut(index) else {
                return Err(bad("show.narration", format!("no slide {index}")));
            };
            Arc::make_mut(sl).shapes.push(Shape {
                id,
                name: "Narration".into(),
                xfrm: Some(rect),
                kind: ShapeKind::Media(MediaClip::default()),
                hidden: true,
                ..Default::default()
            });
            id
        };
        let Some(sl) = doc.slides.get_mut(index) else {
            return Err(bad("show.narration", format!("no slide {index}")));
        };
        let sl = Arc::make_mut(sl);
        if let Some(sh) = deckcraft_model::find_shape_mut(&mut sl.shapes, id) {
            sh.name = "Narration".into();
            sh.hidden = true;
            // A grouped take stays in its owning group's coordinate space; the slide-space
            // bottom-right placement only applies to a top-level narration shape.
            if !nested {
                sh.xfrm = Some(rect);
            }
            sh.kind = ShapeKind::Media(clip);
        }
        let superseded: Vec<ShapeId> = found.iter().skip(1).map(|(id, ..)| *id).collect();
        if !superseded.is_empty() {
            remove_shapes_and_animations(sl, &superseded);
        }
        // Every replaced take's bytes go with it: old clips' media would otherwise stay in the
        // file with nothing drawing them.
        let mut old_media = Vec::new();
        for (_, _, media, poster) in &found {
            old_media.push(*media);
            old_media.extend(poster);
        }
        drop_unused_media(doc, old_media);
        Ok(id.0)
    })?;
    Ok(json!({"index": index, "id": id, "bytes": bytes_len, "durationMs": duration_ms}))
}

/// Replace the slide's recorded laser trace.
fn laser(s: &mut Session, p: &Value) -> Result<Value> {
    let index = target_slide(s, p, "show.laser")?;
    let st = s.doc()?;
    let points = laser_points(p)?;
    if points.is_empty() {
        return Err(bad("show.laser", "need at least one point"));
    }
    let color = ink_color(p).unwrap_or(st.doc.show.laser_color);
    let n = points.len();
    let trace = LaserTrace { color, points };
    s.edit(|doc, _| {
        let Some(sl) = doc.slides.get_mut(index) else {
            return Err(bad("show.laser", format!("no slide {index}")));
        };
        Arc::make_mut(sl).laser = Some(trace);
        Ok(())
    })?;
    Ok(json!({"index": index, "points": n}))
}

fn laser_points(p: &Value) -> Result<Vec<LaserSample>> {
    let raw = p.get("points").and_then(Value::as_array).ok_or_else(|| bad("show.laser", "missing `points`"))?;
    let mut out = Vec::new();
    for pt in raw.iter().take(4096) {
        let Some(a) = pt.as_array() else { continue };
        let (Some(x), Some(y)) = (a.first().and_then(Value::as_f64), a.get(1).and_then(Value::as_f64)) else { continue };
        if !x.is_finite() || !y.is_finite() || x.abs() > 1.0e7 || y.abs() > 1.0e7 {
            continue;
        }
        let t = a
            .get(2)
            .and_then(|v| v.as_u64().or_else(|| v.as_f64().filter(|x| x.is_finite() && *x >= 0.0).map(|x| x.round().clamp(0.0, 3_600_000.0) as u64)))
            .unwrap_or(0);
        let hidden = a.get(3).and_then(Value::as_bool).unwrap_or(false);
        out.push(LaserSample { x, y, t_ms: t.min(3_600_000) as u32, hidden });
    }
    out.sort_by_key(|p| p.t_ms);
    Ok(out)
}

fn with_all(p: &Value) -> Value {
    let mut q = p.clone();
    if let Some(obj) = q.as_object_mut() {
        obj.insert("all".into(), Value::Bool(true));
        q
    } else {
        json!({"all": true})
    }
}

/// The same request without the `all` flag, so an explicit scope stays authoritative.
fn without_all(p: &Value) -> Value {
    let mut q = p.clone();
    if let Some(obj) = q.as_object_mut() {
        obj.remove("all");
        q
    } else {
        Value::Null
    }
}

fn slide_scope(s: &Session, p: &Value, id: &str) -> Result<Vec<usize>> {
    let st = s.doc()?;
    // An `index` that is present but not a slide number is refused, not read as "the current
    // slide": these commands delete data, so a wrong type must not pick a slide.
    // `null` is how a control-channel client spells an optional key; only a real value is checked.
    let explicit = match p.get("index").filter(|v| !v.is_null()) {
        Some(_) => Some(usize_param(p, "index").ok_or_else(|| bad(id, "index must be a slide number"))?),
        None => None,
    };
    if bool_or(p, "all", false) {
        return Ok((0..st.doc.slides.len()).collect());
    }
    let index = explicit.unwrap_or(st.selection.slide);
    if index >= st.doc.slides.len() {
        return Err(bad(id, format!("no slide {index}")));
    }
    Ok(vec![index])
}

fn clear_timing_all(s: &mut Session, p: &Value) -> Result<Value> {
    let q = with_all(p);
    clear_timing(s, &q)
}

fn clear_narration_all(s: &mut Session, p: &Value) -> Result<Value> {
    let q = with_all(p);
    clear_narration(s, &q)
}

/// Drop advance-after on the current slide, or on every slide. A transition effect stays.
fn clear_timing(s: &mut Session, p: &Value) -> Result<Value> {
    let list = slide_scope(s, p, "show.clearTiming")?;
    let any = {
        let st = s.doc()?;
        list.iter().any(|i| st.doc.slides.get(*i).and_then(|sl| sl.transition.as_ref()).is_some_and(|t| t.advance_after_ms.is_some()))
    };
    if !any {
        return Ok(json!({"cleared": 0}));
    }
    let n = s.edit(|doc, _| {
        let mut n = 0u32;
        for i in &list {
            let Some(sl) = doc.slides.get_mut(*i) else { continue };
            let sl = Arc::make_mut(sl);
            let had = sl.transition.as_ref().is_some_and(|t| t.advance_after_ms.is_some());
            if let Some(t) = sl.transition.as_mut() {
                t.advance_after_ms = None;
            }
            if had {
                n += 1;
            }
            let bare = sl.transition.as_ref().is_some_and(|t| {
                t.kind == "none"
                    && t.option.is_empty()
                    && t.advance_on_click
                    && t.sound.is_none()
                    && t.raw.is_none()
                    && !t.stop_sound
                    && !t.sound_loop
            });
            if bare {
                sl.transition = None;
            }
        }
        Ok(n)
    })?;
    Ok(json!({"cleared": n}))
}

/// Remove shapes and every animation that referenced a removed shape: direct hits,
/// group descendants, and groups emptied as a consequence. Effects triggered by a
/// removed shape fall back to the main sequence (as `edit.delete` does).
fn remove_shapes_and_animations(sl: &mut deckcraft_model::Slide, ids: &[ShapeId]) -> usize {
    let mut before = Vec::new();
    deckcraft_model::walk(&sl.shapes, &mut |sh, _| before.push(sh.id));
    let n = super::edit::remove_shapes(&mut sl.shapes, ids);
    let mut left = Vec::new();
    deckcraft_model::walk(&sl.shapes, &mut |sh, _| left.push(sh.id));
    let mut gone = ids.to_vec();
    gone.extend(before.into_iter().filter(|id| !left.contains(id)));
    sl.animations.retain(|a| !gone.contains(&a.shape));
    for a in sl.animations.iter_mut().filter(|a| a.trigger.is_some_and(|t| gone.contains(&t))) {
        a.trigger = None;
    }
    n
}

/// Remove narration clips (the flag Record Slide Show sets). Other audio stays.
fn clear_narration(s: &mut Session, p: &Value) -> Result<Value> {
    let list = slide_scope(s, p, "show.clearNarration")?;
    let any = {
        let st = s.doc()?;
        list.iter().any(|i| st.doc.slides.get(*i).is_some_and(|sl| !narration_ids(&sl.shapes).is_empty()))
    };
    if !any {
        return Ok(json!({"cleared": 0}));
    }
    let n = s.edit(|doc, _sel| {
        let mut n = 0u32;
        let mut media = Vec::new();
        for i in &list {
            let Some(sl) = doc.slides.get(*i) else { continue };
            let found = narration_ids(&sl.shapes);
            if found.is_empty() {
                continue;
            }
            let ids: Vec<ShapeId> = found.iter().map(|(id, _, _)| *id).collect();
            for (_, m, poster) in &found {
                media.push(*m);
                if let Some(p) = poster {
                    media.push(*p);
                }
            }
            n += ids.len() as u32;

            let Some(sl) = doc.slides.get_mut(*i) else { continue };
            let sl = Arc::make_mut(sl);
            remove_shapes_and_animations(sl, &ids);
        }
        media.sort_by_key(|m| m.0);
        media.dedup();
        let keep: std::collections::HashSet<_> = crate::media_refs::presentation_media(doc).into_iter().collect();
        let drop: Vec<_> = media.into_iter().filter(|id| !keep.contains(id) && !media_used(doc, *id)).collect();
        doc.media.retain(|m| !drop.contains(&m.id));
        Ok(n)
    })?;
    Ok(json!({"cleared": n}))
}

fn narration_ids(shapes: &[Shape]) -> Vec<(ShapeId, deckcraft_model::MediaId, Option<deckcraft_model::MediaId>)> {
    let mut out = Vec::new();
    deckcraft_model::walk(shapes, &mut |sh, _| {
        if let ShapeKind::Media(c) = &sh.kind
            && c.narration
        {
            out.push((sh.id, c.media, c.poster));
        }
    });
    out
}

fn media_used(doc: &deckcraft_model::Presentation, id: deckcraft_model::MediaId) -> bool {
    let mut used = false;
    // The shared visitor covers a Cameo's recorded clip on slides, layouts and masters.
    crate::media_refs::visit_presentation(doc, &mut |m: &deckcraft_model::MediaId| used |= *m == id);
    used
}

/// The slides a recording command applies to: `scope: "current"|"all"`, or the old `all: true`
/// and `index` forms.
fn recording_scope(s: &Session, p: &Value, id: &str) -> Result<Vec<usize>> {
    // An explicit slide is validated even for `scope: "all"`, so a bad index is never ignored.
    if p.get("index").filter(|v| !v.is_null()).is_some() {
        let index = usize_param(p, "index").ok_or_else(|| bad(id, "index must be a slide number"))?;
        if index >= s.doc()?.doc.slides.len() {
            return Err(bad(id, format!("no slide {}", index.saturating_add(1))));
        }
    }
    match p.get("scope").filter(|v| !v.is_null()) {
        None => slide_scope(s, p, id),
        Some(Value::String(scope)) if scope == "all" => slide_scope(s, &with_all(p), id),
        Some(Value::String(scope)) if scope == "current" => slide_scope(s, &without_all(p), id),
        Some(_) => Err(bad(id, "scope must be \"current\" or \"all\"")),
    }
}

/// Every media item `sh` draws, so a cleared recording drops only what nothing else uses.
fn shape_media_ids(sh: &Shape) -> Vec<deckcraft_model::MediaId> {
    let mut out = Vec::new();
    if let Some(c) = &sh.cameo
        && let Some(m) = c.recorded
    {
        out.push(m);
    }
    crate::media_refs::visit::shape(sh, &mut |m: &deckcraft_model::MediaId| out.push(*m));
    out
}

/// Shapes Record Slide Show added: narration clips, the tagged camera/screen media and the tagged
/// ink layer. The user's ordinary media and ink carry no recording tag.
fn recorded_shape_ids(shapes: &[Shape]) -> Vec<ShapeId> {
    let mut out = Vec::new();
    deckcraft_model::walk(shapes, &mut |sh, _| {
        let narration = matches!(&sh.kind, ShapeKind::Media(c) if c.narration);
        let tagged = recording_tag(sh).is_some() && !is_recorded_ink(sh);
        if narration || tagged || is_recorded_ink(sh) {
            out.push(sh.id);
        }
    });
    out
}

fn cameo_recorded(shapes: &[Shape]) -> bool {
    let mut found = false;
    deckcraft_model::walk(shapes, &mut |sh, _| {
        found |= sh.cameo.as_ref().is_some_and(|c| c.recorded.is_some());
    });
    found
}

fn shapes_have_cameo(shapes: &[Shape]) -> bool {
    // `resetCameo` only touches top-level Cameos (a grouped one keeps its group's coordinates), so
    // the pre-check must see exactly those, or a slide whose only Cameo is grouped reports work
    // that does not happen.
    shapes.iter().any(|sh| sh.cameo.is_some())
}

fn slide_has_recording(sl: &Arc<deckcraft_model::Slide>) -> bool {
    !recorded_shape_ids(&sl.shapes).is_empty()
        || sl.laser.is_some()
        || sl.transition.as_ref().is_some_and(|t| t.advance_after_ms.is_some())
        || cameo_recorded(&sl.shapes)
}

/// Whether any slide holds recorded material (narration, camera/screen media, recorded ink,
/// a laser trace or an advance timing): the Record tab's Clear Recording menu reads disabled
/// when there is nothing to clear.
pub fn deck_has_recording(doc: &deckcraft_model::Presentation) -> bool {
    doc.slides.iter().any(slide_has_recording)
}

/// Discovery/menu predicate for Clear Recording: the deck has something recorded. Dispatch keeps
/// `has_doc` so no-op clear entries in a take's `edit.batch` still succeed.
fn has_recording(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    let st = s.doc().map_err(|e| e.to_string())?;
    if deck_has_recording(&st.doc) { Ok(()) } else { Err("no recording".into()) }
}

/// Enabled state of Reset to Cameo: the deck has a Cameo on some slide.
fn has_any_cameo(s: &Session) -> std::result::Result<(), String> {
    has_slide(s)?;
    let st = s.doc().map_err(|e| e.to_string())?;
    if st.doc.slides.iter().any(|sl| shapes_have_cameo(&sl.shapes)) { Ok(()) } else { Err("no Cameo".into()) }
}

fn drop_unused_media(doc: &mut deckcraft_model::Presentation, mut media: Vec<deckcraft_model::MediaId>) {
    media.sort_by_key(|m| m.0);
    media.dedup();
    let keep: std::collections::HashSet<_> = crate::media_refs::presentation_media(doc).into_iter().collect();
    let drop: Vec<_> = media.into_iter().filter(|id| !keep.contains(id) && !media_used(doc, *id)).collect();
    doc.media.retain(|m| !drop.contains(&m.id));
}

/// Clear Recording: remove recorded narration, camera/screen media, recorded ink, the laser trace
/// and recorded advance timings from the chosen slides, in one undo step. Ordinary media and the
/// user's own ink stay.
fn clear_recording(s: &mut Session, p: &Value) -> Result<Value> {
    let list = recording_scope(s, p, "show.clearRecording")?;
    let any = {
        let st = s.doc()?;
        list.iter().any(|i| st.doc.slides.get(*i).is_some_and(slide_has_recording))
    };
    if !any {
        return Ok(json!({"cleared": 0, "slides": 0}));
    }
    let (cleared, slides) = s.edit(|doc, _sel| {
        let mut cleared = 0u32;
        let mut slides = 0u32;
        let mut media = Vec::new();
        for i in &list {
            let Some(sl) = doc.slides.get_mut(*i) else { continue };
            let sl = Arc::make_mut(sl);
            let ids = recorded_shape_ids(&sl.shapes);
            let mut touched = false;
            if !ids.is_empty() {
                // The ids come from a tree walk, so the media must too: a recorded shape inside a
                // group would otherwise leave its media behind.
                deckcraft_model::walk(&sl.shapes, &mut |sh, _| {
                    if ids.contains(&sh.id) {
                        media.extend(shape_media_ids(sh));
                    }
                });
                let n = remove_shapes_and_animations(sl, &ids);
                cleared = cleared.saturating_add(n as u32);
                touched |= n > 0;
            }
            if sl.laser.take().is_some() {
                cleared = cleared.saturating_add(1);
                touched = true;
            }
            if sl.transition.as_ref().is_some_and(|t| t.advance_after_ms.is_some()) {
                if let Some(t) = sl.transition.as_mut() {
                    t.advance_after_ms = None;
                }
                cleared = cleared.saturating_add(1);
                touched = true;
            }
            let bare = sl.transition.as_ref().is_some_and(|t| {
                t.kind == "none"
                    && t.option.is_empty()
                    && t.advance_on_click
                    && t.sound.is_none()
                    && t.raw.is_none()
                    && !t.stop_sound
                    && !t.sound_loop
            });
            if bare {
                sl.transition = None;
            }
            walk_mut(&mut sl.shapes, &mut |sh| {
                let Some(c) = &mut sh.cameo else { return };
                if let Some(m) = c.recorded.take() {
                    media.push(m);
                    c.live = true;
                    cleared = cleared.saturating_add(1);
                    touched = true;
                }
            });
            if touched {
                slides = slides.saturating_add(1);
            }
        }
        drop_unused_media(doc, media);
        Ok((cleared, slides))
    })?;
    Ok(json!({"cleared": cleared, "slides": slides}))
}

/// Reset to Cameo: drop a recorded camera clip so the live feed returns for a retake, and put the
/// Cameo back at its default bottom-right placement and size. One undo step per scope.
fn reset_cameo(s: &mut Session, p: &Value) -> Result<Value> {
    let list = recording_scope(s, p, "show.resetCameo")?;
    let any = {
        let st = s.doc()?;
        list.iter().any(|i| st.doc.slides.get(*i).is_some_and(|sl| shapes_have_cameo(&sl.shapes)))
    };
    if !any {
        return Ok(json!({"reset": 0, "slides": 0}));
    }
    let (reset, slides) = s.edit(|doc, _| {
        let mut reset = 0u32;
        let mut slides = 0u32;
        let mut media = Vec::new();
        let default = super::camera::default_rect(doc.slide_size);
        for i in &list {
            let Some(sl) = doc.slides.get_mut(*i) else { continue };
            let sl = Arc::make_mut(sl);
            let mut n = 0u32;
            // Only top-level Cameos: a grouped one holds its box in the group's child space, so a
            // slide-space default would move it to the wrong place.
            for sh in &mut sl.shapes {
                let Some(c) = &mut sh.cameo else { continue };
                if let Some(m) = c.recorded.take() {
                    media.push(m);
                }
                c.live = true;
                let xfrm = sh.xfrm.unwrap_or_default();
                sh.xfrm = Some(Xfrm { rot: xfrm.rot, flip_h: xfrm.flip_h, flip_v: xfrm.flip_v, ..default });
                n = n.saturating_add(1);
            }
            if n > 0 {
                reset = reset.saturating_add(n);
                slides = slides.saturating_add(1);
            }
        }
        drop_unused_media(doc, media);
        Ok((reset, slides))
    })?;
    Ok(json!({"reset": reset, "slides": slides}))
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
    use crate::cmd::base64_encode;
    use crate::sample::open_sample;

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
    fn record_requests_a_recording_show() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let v = s.execute("show.record", &json!({"from": 2})).unwrap();
        assert_eq!(v["from"], 2);
        assert_eq!(v["record"], true);
        assert!(matches!(s.ui_requests.last(), Some(UiRequest::StartShow { from: 2, record: true, preview: false })));
        // A `from` past the deck is refused instead of starting on the last slide.
        s.ui_requests.clear();
        let n = s.doc().unwrap().doc.slides.len();
        for malformed in [json!({"from": n}), json!({"from": 99}), json!({"from": -1}), json!({"from": "2"})] {
            let e = s.execute("show.record", &malformed).expect_err("not a slide").to_string();
            assert!(e.contains("`from`"), "{malformed}: {e}");
        }
        assert!(s.ui_requests.is_empty(), "a refused request starts no show");
    }

    #[test]
    fn a_malformed_from_is_refused_not_treated_as_omitted() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        for id in ["show.record", "show.preview"] {
            let err = s.execute(id, &json!({"from": "2"})).unwrap_err();
            assert!(err.to_string().contains("`from` is not a valid index"), "{id}: {err}");
            assert!(s.ui_requests.is_empty(), "{id} must not start a show");
        }
        // Omission and `null` still start on the first slide.
        for p in [json!({}), json!({"from": null})] {
            let v = s.execute("show.record", &p).unwrap();
            assert_eq!(v["from"], 0, "{p}");
        }
    }

    #[test]
    fn preview_requests_a_show_that_saves_nothing() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let v = s.execute("show.preview", &json!({"from": 2})).unwrap();
        assert_eq!(v["from"], 2);
        assert_eq!(v["preview"], true);
        assert_eq!(v.get("record"), None, "a preview is not a recording");
        assert!(matches!(s.ui_requests.last(), Some(UiRequest::StartShow { from: 2, record: false, preview: true })));
        // The start slide is clamped to the deck.
        let last = s.execute("show.preview", &json!({"from": 99})).unwrap();
        assert_eq!(last["from"].as_u64(), Some(s.doc().unwrap().doc.slides.len() as u64 - 1));
        // A malformed present `from` is refused instead of silently previewing slide zero.
        s.ui_requests.clear();
        for malformed in [json!({"from": "2"}), json!({"from": -1}), json!({"from": 1.5})] {
            let e = s.execute("show.preview", &malformed).expect_err("malformed index").to_string();
            assert!(e.contains("`from`"), "{malformed}: {e}");
        }
        assert!(s.ui_requests.is_empty(), "a refused preview starts no show");
        let first = s.execute("show.preview", &json!({})).unwrap();
        assert_eq!(first["from"], 0, "an absent `from` still starts on the first slide");
    }

    #[test]
    fn recorded_ink_joins_one_layer_and_undoes() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        s.execute(
            "ink.stroke",
            &json!({"index": 0, "points": [[10.0, 20.0, 0.8], [30.0, 40.0, 0.2], [null, 1.0], [1.0e20, 0.0]], "width": 2.0, "color": [200, 30, 30]}),
        )
        .unwrap();
        s.execute("ink.stroke", &json!({"index": 0, "points": [[50.0, 60.0], [70.0, 80.0]]})).unwrap();
        let strokes = ink_on(&s, 0);
        assert_eq!(strokes.len(), 2);
        assert_eq!(strokes[0].points, vec![(10.0, 20.0, 0.8), (30.0, 40.0, 0.2)]);
        assert_eq!(strokes[0].color, Rgba::rgb(200, 30, 30));
        assert!((strokes[0].width - 2.0).abs() < 1e-9);
        assert_eq!(strokes[1].points[0].2, 0.5);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(ink_on(&s, 0).len(), 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(ink_on(&s, 0).is_empty());
    }

    #[test]
    fn recorded_ink_replace_clears_the_old_layer_in_one_step() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        s.execute("ink.stroke", &json!({"index": 0, "points": [[0.0, 0.0], [10.0, 10.0]]})).unwrap();
        s.execute("ink.stroke", &json!({"index": 0, "points": [[20.0, 20.0], [30.0, 30.0]], "replace": true})).unwrap();
        let strokes = ink_on(&s, 0);
        assert_eq!(strokes.len(), 1, "replace starts a fresh recorded ink layer");
        assert_eq!(strokes[0].points[0].0, 20.0);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(ink_on(&s, 0).len(), 1);
        assert_eq!(ink_on(&s, 0)[0].points[0].0, 0.0, "undo restores the replaced layer");
    }

    /// Duplicating the recorded ink layer keeps its tag, so a later take must clear every tagged
    /// layer — otherwise the earlier take's ink survives beside the replacement.
    #[test]
    fn recorded_ink_replace_clears_every_tagged_layer() {
        fn layers(s: &Session) -> Vec<Vec<InkStroke>> {
            s.doc().unwrap().doc.slides[0]
                .shapes
                .iter()
                .filter(|sh| is_recorded_ink(sh))
                .filter_map(|sh| match &sh.kind {
                    ShapeKind::Ink { strokes } => Some(strokes.clone()),
                    _ => None,
                })
                .collect()
        }
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        s.execute("ink.stroke", &json!({"index": 0, "points": [[0.0, 0.0], [10.0, 10.0]]})).unwrap();
        let ink = s.doc().unwrap().doc.slides[0].shapes.iter().find(|sh| is_recorded_ink(sh)).unwrap().id.0;
        s.execute("edit.duplicate", &json!({"ids": [ink]})).unwrap();
        let before = layers(&s);
        assert_eq!(before.len(), 2, "the duplicate keeps the recording tag");
        assert!(before.iter().all(|l| l.len() == 1), "{before:?}");
        s.execute("ink.stroke", &json!({"index": 0, "points": [[20.0, 20.0], [30.0, 30.0]], "replace": true})).unwrap();
        let after = layers(&s);
        assert_eq!(after.len(), 2);
        let kept: Vec<_> = after.iter().filter(|l| !l.is_empty()).collect();
        assert_eq!(kept.len(), 1, "only the replacement layer keeps strokes: {after:?}");
        assert_eq!(kept[0].len(), 1);
        assert_eq!(kept[0][0].points[0].0, 20.0);
        s.execute("edit.undo", &json!({})).unwrap();
        let undone = layers(&s);
        assert_eq!(undone.len(), 2);
        assert!(undone.iter().all(|l| l.len() == 1 && l[0].points[0].0 == 0.0), "undo restores every layer: {undone:?}");
    }

    /// A grouped recorded-ink layer keeps its tag, so a later take must clear its strokes too.
    #[test]
    fn recorded_ink_replace_clears_a_grouped_tagged_layer() {
        fn all_strokes(s: &Session) -> Vec<InkStroke> {
            let doc = s.doc().unwrap();
            let mut out = Vec::new();
            deckcraft_model::walk(&doc.doc.slides[0].shapes, &mut |sh, _| {
                if let ShapeKind::Ink { strokes } = &sh.kind {
                    out.extend(strokes.iter().cloned());
                }
            });
            out
        }
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        s.execute("ink.stroke", &json!({"index": 0, "points": [[0.0, 0.0], [10.0, 10.0]]})).unwrap();
        let ink = s.doc().unwrap().doc.slides[0].shapes.iter().find(|sh| is_recorded_ink(sh)).unwrap().id.0;
        let rect = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 40.0, 40.0]})).unwrap()["id"].as_u64().unwrap();
        s.execute("arrange.group", &json!({"ids": [ink, rect]})).unwrap();
        assert_eq!(all_strokes(&s).len(), 1);
        s.execute("ink.stroke", &json!({"index": 0, "points": [[20.0, 20.0], [30.0, 30.0]], "replace": true})).unwrap();
        let strokes = all_strokes(&s);
        assert_eq!(strokes.len(), 1, "the grouped tagged layer is cleared, leaving only the replacement: {strokes:?}");
        assert_eq!(strokes[0].points[0].0, 20.0);
        let top = s.doc().unwrap().doc.slides[0]
            .shapes
            .iter()
            .filter(|sh| is_recorded_ink(sh) && matches!(&sh.kind, ShapeKind::Ink { strokes } if !strokes.is_empty()))
            .count();
        assert_eq!(top, 1, "the replacement stays in a slide-space layer");
    }

    #[test]
    fn recorded_ink_rejects_a_short_or_missing_stroke() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        assert!(s.execute("ink.stroke", &json!({"points": [[1.0, 2.0]]})).is_err());
        assert!(s.execute("ink.stroke", &json!({"points": [[1.0e20, 0.0], ["no", 2.0]]})).is_err());
        assert!(s.execute("ink.stroke", &json!({"index": 99, "points": [[0.0, 0.0], [1.0, 1.0]]})).is_err());
    }

    fn ink_on(s: &Session, slide: usize) -> Vec<InkStroke> {
        let st = s.doc().unwrap();
        st.doc.slides[slide]
            .shapes
            .iter()
            .find_map(|sh| match &sh.kind {
                ShapeKind::Ink { strokes } => Some(strokes.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    fn tone(n: usize) -> Vec<u8> {
        let samples: Vec<f32> = (0..n).map(|i| (i as f32 * 0.2).sin() * 0.3).collect();
        deckcraft_media::wav_mono(8000, &samples).unwrap()
    }

    fn narrations(s: &Session, slide: usize) -> Vec<MediaClip> {
        s.doc().unwrap().doc.slides[slide]
            .shapes
            .iter()
            .filter(|sh| sh.name == "Narration" && sh.hidden)
            .filter_map(|sh| match &sh.kind {
                ShapeKind::Media(m) => Some(m.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn narration_embeds_replaces_and_undoes() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let wav = tone(4000);
        let v = s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        assert_eq!(v["durationMs"], 500);
        let clips = narrations(&s, 0);
        assert_eq!(clips.len(), 1);
        assert!(clips[0].autoplay && clips[0].narration && !clips[0].video);
        assert!((clips[0].volume - 1.0).abs() < 1e-9);
        let longer = tone(8000);
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&longer)})).unwrap();
        let clips = narrations(&s, 0);
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].duration_ms, 1000);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(narrations(&s, 0)[0].duration_ms, 500);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(narrations(&s, 0).is_empty());
    }

    /// A shape the user happens to have named "Narration" is not the recording's clip: the take
    /// lands in a new media shape and the user's own shape keeps its kind and content.
    #[test]
    fn narration_does_not_overwrite_a_user_shape_named_narration() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let user = ShapeId(4242);
        s.edit(|doc, _| {
            let sl = Arc::make_mut(doc.slides.get_mut(0).ok_or_else(|| bad("test", "no slide"))?);
            sl.shapes.push(Shape {
                id: user,
                name: "Narration".into(),
                xfrm: Some(Xfrm::new(10.0, 20.0, 300.0, 80.0)),
                text: Some(deckcraft_model::TextBody::default()),
                hidden: false,
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        let wav = tone(4000);
        let v = s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        assert_ne!(v["id"].as_u64(), Some(4242), "the take gets its own shape");
        let sh = doc_shape(&s, user).expect("the user's shape stays");
        assert!(matches!(sh.kind, ShapeKind::Shape), "its kind is untouched");
        assert!(!sh.hidden);
        assert_eq!(sh.xfrm, Some(Xfrm::new(10.0, 20.0, 300.0, 80.0)));
        assert_eq!(narrations(&s, 0).len(), 1);
    }

    /// A grouped narration clip keeps its tag, so a later take must replace it in place and leave
    /// its xfrm in the owning group's coordinate space.
    #[test]
    fn narration_replaces_a_grouped_take_in_place() {
        fn any_narrations(s: &Session, slide: usize) -> Vec<Shape> {
            let doc = s.doc().unwrap();
            let mut out = Vec::new();
            deckcraft_model::walk(&doc.doc.slides[slide].shapes, &mut |sh, _| {
                if matches!(&sh.kind, ShapeKind::Media(c) if c.narration) {
                    out.push(sh.clone());
                }
            });
            out
        }
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let first = s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&tone(4000))})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let rect = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0.0, 0.0, 40.0, 40.0]})).unwrap()["id"].as_u64().unwrap();
        s.execute("arrange.group", &json!({"ids": [first, rect]})).unwrap();
        let before = any_narrations(&s, 0);
        assert_eq!(before.len(), 1);
        let xfrm = before[0].xfrm;
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&tone(8000))})).unwrap();
        let after = any_narrations(&s, 0);
        assert_eq!(after.len(), 1, "the grouped take is replaced, not duplicated");
        assert_eq!(after[0].id.0, first as u32);
        assert_eq!(after[0].xfrm, xfrm, "the grouped take keeps its transform in its owning group's space");
        let ShapeKind::Media(clip) = &after[0].kind else { panic!("the grouped take is media") };
        assert_eq!(clip.duration_ms, 1000);
    }

    /// Duplicating a group can leave several narration-flagged clips on the slide: the next
    /// take replaces one, removes the rest with their animations, and drops the old bytes.
    #[test]
    fn narration_replaces_every_flagged_clip_on_the_slide() {
        use deckcraft_model::Animation;
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let first = s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&tone(4000))})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let first_media = narrations(&s, 0)[0].media;
        let (second, second_media) = s
            .edit(|doc, _| {
                let media = doc.add_media("narration.wav", "audio/wav", tone(8000)).ok_or_else(|| bad("test", "no media id"))?;
                let id = ShapeId(doc.alloc_id().ok_or_else(|| bad("test", "no id"))?);
                let sl = Arc::make_mut(doc.slides.get_mut(0).ok_or_else(|| bad("test", "no slide"))?);
                sl.shapes.push(Shape {
                    id,
                    name: "Narration".into(),
                    hidden: true,
                    kind: ShapeKind::Media(MediaClip {
                        media,
                        video: false,
                        volume: 1.0,
                        autoplay: true,
                        narration: true,
                        hide_while_not_playing: true,
                        duration_ms: 1000,
                        ..Default::default()
                    }),
                    ..Default::default()
                });
                sl.animations.push(Animation { shape: id, ..Default::default() });
                Ok((id, media))
            })
            .unwrap();
        assert_eq!(narrations(&s, 0).len(), 2);
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&tone(12000))})).unwrap();
        let after = narrations(&s, 0);
        assert_eq!(after.len(), 1, "one flagged clip survives: {after:?}");
        assert_eq!(after[0].duration_ms, 1500);
        let st = s.doc().unwrap();
        assert!(st.shape(ShapeId(first as u32)).is_some(), "the first clip is replaced in place");
        assert!(st.shape(second).is_none(), "the duplicated flagged clip is removed");
        assert!(st.doc.slides[0].animations.iter().all(|a| a.shape != second), "its animation is removed");
        assert!(st.doc.media(second_media).is_none(), "the duplicated clip's bytes are dropped");
        assert!(st.doc.media(first_media).is_none(), "the replaced take's bytes are dropped");
        s.execute("edit.undo", &json!({})).unwrap();
        let undone = s.doc().unwrap();
        assert_eq!(narrations(&s, 0).len(), 2, "undo restores both flagged clips");
        assert!(undone.shape(second).is_some());
        assert!(undone.shape(ShapeId(first as u32)).is_some());
        assert!(undone.doc.media(second_media).is_some());
        assert!(undone.doc.media(first_media).is_some());
    }

    /// A surviving shape's picture fill keeps an old take's shared media bytes alive through a
    /// narration replacement and clearNarration cleanup.
    #[test]
    fn narration_replacement_keeps_media_a_surviving_shape_fill_references() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&tone(4000))})).unwrap();
        let old = narrations(&s, 0)[0].media;
        s.edit(|doc, _| {
            let id = ShapeId(doc.alloc_id().ok_or_else(|| bad("test", "no id"))?);
            let sl = Arc::make_mut(doc.slides.get_mut(0).ok_or_else(|| bad("test", "no slide"))?);
            sl.shapes.push(Shape {
                id,
                fill: Some(deckcraft_model::Fill::Picture(deckcraft_model::style::PictureFill { media: old, ..Default::default() })),
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&tone(8000))})).unwrap();
        assert!(s.doc().unwrap().doc.media(old).is_some(), "the surviving picture fill keeps the replaced take's bytes");
        s.execute("show.clearNarration", &json!({"index": 0})).unwrap();
        assert!(s.doc().unwrap().doc.media(old).is_some(), "clearNarration keeps the surviving picture fill's bytes");
    }

    #[test]
    fn narration_rejects_short_junk_and_a_missing_slide() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        assert!(s.execute("show.narration", &json!({})).is_err());
        assert!(s.execute("show.narration", &json!({"data": base64_encode(b"hello"), "name": "x.wav"})).is_err());
        let short = tone(100);
        assert!(s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&short)})).is_err());
        assert!(s.execute("show.narration", &json!({"index": 99, "name": "narration.wav", "data": base64_encode(&tone(4000))})).is_err());
        assert!(narrations(&s, 0).is_empty());
    }

    /// The audio is typed from the source file's name, not from a display name the caller supplied:
    /// `content_type` reads `.ogv` / `.mka` / `.m4a` off the name, so a display name that replaces
    /// it would call an Ogg recording a video and refuse it.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn narration_types_the_bytes_from_the_path_not_a_display_name() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../media/tests/fixtures/tone.ogg");
        let path = path.to_str().expect("fixture path");
        let v = s.execute("show.narration", &json!({"index": 0, "path": path, "name": "take.ogv"})).unwrap();
        assert!(v["durationMs"].as_u64().is_some_and(|ms| ms >= 200), "{v}");
        let clips = narrations(&s, 0);
        assert_eq!(clips.len(), 1, "the take is embedded");
        assert!(clips[0].narration && !clips[0].video);
    }

    #[test]
    fn narration_and_laser_round_trip_through_pptx() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let before = s.doc().unwrap().doc.slides[0].animations.len();
        let wav = tone(4000);
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        s.execute(
            "show.laser",
            &json!({"index": 0, "points": [[30.0, 40.0, 500], [10.0, 20.0, 0], [1.0e20, 0.0, 1], [0.0, 0.0, 750, true]], "color": [0, 180, 40]}),
        )
        .unwrap();
        let inserted = s.execute("insert.audio", &json!({"name": "tone.wav", "data": base64_encode(&wav)})).unwrap();
        let id = inserted["id"].as_u64().unwrap();
        s.execute("media.options", &json!({"autoplay": true, "ids": [id]})).unwrap();
        let bytes = deckcraft_pptx::export(&s.doc().unwrap().doc).unwrap();
        let q = deckcraft_pptx::import(&bytes).unwrap();
        assert_eq!(q.slides[0].animations.len(), before);
        let narr = q.slides[0].shapes.iter().find(|sh| sh.name == "Narration").unwrap();
        let m = match &narr.kind {
            ShapeKind::Media(m) => m,
            _ => {
                assert!(narr.name.is_empty(), "narration shape is media");
                return;
            }
        };
        assert!(m.autoplay && m.narration);
        let item = q.media(m.media).unwrap();
        assert_eq!(&item.data[..], &wav[..]);
        let laser = q.slides[0].laser.as_ref().unwrap();
        assert_eq!(laser.color, Rgba::rgb(0, 180, 40));
        assert_eq!(laser.points.len(), 3);
        assert_eq!(laser.points[0].t_ms, 0);
        assert!((laser.points[0].x - 10.0).abs() < 0.01);
        assert_eq!(laser.points[1].t_ms, 500);
        assert!(!laser.points[1].hidden);
        assert_eq!(laser.points[2].t_ms, 750);
        assert!(laser.points[2].hidden, "the laser-off event survives the PPTX round trip");
        let auto = q.slides[0]
            .shapes
            .iter()
            .find_map(|sh| match &sh.kind {
                ShapeKind::Media(c) if !c.narration && c.autoplay => Some(c),
                _ => None,
            })
            .unwrap();
        assert!(!auto.narration && auto.autoplay);
    }

    #[test]
    fn laser_replaces_and_undoes() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        s.execute("show.laser", &json!({"index": 0, "points": [[1.0, 2.0, 10], [3.0, 4.0, 20], [0.0, 0.0, 25, true]]})).unwrap();
        assert!(s.doc().unwrap().doc.slides[0].laser.as_ref().unwrap().points[2].hidden);
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("show.laser", &json!({"index": 0, "points": [[1.0, 2.0, 10], [3.0, 4.0, 20]]})).unwrap();
        s.execute("show.laser", &json!({"index": 0, "points": [[8.0, 9.0, 30]]})).unwrap();
        let trace = s.doc().unwrap().doc.slides[0].laser.clone().unwrap();
        assert_eq!(trace.points.len(), 1);
        assert!((trace.points[0].x - 8.0).abs() < 1e-9);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides[0].laser.as_ref().unwrap().points.len(), 2);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.slides[0].laser.is_none());
        assert!(s.execute("show.laser", &json!({"points": []})).is_err());
        assert!(s.execute("show.laser", &json!({"index": 99, "points": [[0.0, 0.0, 0]]})).is_err());
    }
    /// #1836 review: a malformed `index` must not silently act on the current slide.
    #[test]
    fn recording_index_rejects_the_wrong_type() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        // `null` and an absent index keep the current slide; anything else must fail.
        assert!(s.execute("show.laser", &json!({"index": null, "points": [[0.0, 0.0, 0]]})).is_ok());
        for bad_index in [json!(-1), json!("2"), json!(1.5), json!(true)] {
            assert!(s.execute("show.laser", &json!({"index": bad_index, "points": [[0.0, 0.0, 0]]})).is_err(), "{bad_index}");
            assert!(s.execute("show.narration", &json!({"index": bad_index, "name": "n.wav", "data": ""})).is_err(), "{bad_index}");
            assert!(s.execute("ink.stroke", &json!({"index": bad_index, "points": [[0.0, 0.0], [1.0, 1.0]]})).is_err(), "{bad_index}");
        }
        // The failed commands left the current slide's laser alone.
        assert!(s.doc().unwrap().doc.slides[0].laser.is_some());
    }

    #[test]
    fn laser_color_choices_round_trip_and_reject_unknown_names() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        assert_eq!(s.doc().unwrap().doc.show.laser_color, Rgba::rgb(255, 0, 0));
        s.execute("show.setup", &json!({"laserColor": "green"})).unwrap();
        assert_eq!(s.doc().unwrap().doc.show.laser_color, Rgba::rgb(0, 255, 0));
        s.execute("show.setup", &json!({"laserColor": [0, 0, 255]})).unwrap();
        assert_eq!(s.doc().unwrap().doc.show.laser_color, Rgba::rgb(0, 0, 255));
        assert!(s.execute("show.setup", &json!({"laserColor": "purple"})).is_err());
        assert_eq!(s.doc().unwrap().doc.show.laser_color, Rgba::rgb(0, 0, 255));
        // #1836 review: `null` is an absent optional, not a bad color, and leaves the rest of
        // the call's settings to apply.
        s.execute("show.setup", &json!({"laserColor": null, "useTimings": true})).unwrap();
        assert_eq!(s.doc().unwrap().doc.show.laser_color, Rgba::rgb(0, 0, 255));
        let bytes = deckcraft_pptx::export(&s.doc().unwrap().doc).unwrap();
        let q = deckcraft_pptx::import(&bytes).unwrap();
        assert_eq!(q.show.laser_color, Rgba::rgb(0, 0, 255));
        // The `null`-color call above pushed its own undo step (applying `useTimings`); walk the
        // stack back past it to the blue-to-green change.
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.show.laser_color, Rgba::rgb(0, 255, 0));
    }

    #[test]
    fn clear_timing_keeps_the_effect_and_can_cover_every_slide() {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({})).unwrap();
        s.execute("transition.timing", &json!({"index": 0, "after": 800})).unwrap();
        s.execute("transition.set", &json!({"kind": "fade", "index": 1})).unwrap();
        s.execute("transition.timing", &json!({"index": 1, "after": 2500})).unwrap();
        let use_timings = s.doc().unwrap().doc.show.use_timings;
        let v = s.execute("show.clearTiming", &json!({"index": 0})).unwrap();
        assert_eq!(v["cleared"], 1);
        assert!(s.doc().unwrap().doc.slides[0].transition.is_none());
        assert_eq!(s.doc().unwrap().doc.slides[1].transition.as_ref().unwrap().advance_after_ms, Some(2500));
        assert_eq!(s.doc().unwrap().doc.show.use_timings, use_timings);
        s.execute("show.clearTiming", &json!({"index": 1})).unwrap();
        let t = s.doc().unwrap().doc.slides[1].transition.clone().unwrap();
        assert_eq!(t.kind, "fade");
        assert!(t.advance_after_ms.is_none());
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("transition.timing", &json!({"index": 0, "after": 400})).unwrap();
        s.execute("show.clearTimingAll", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.slides[0].transition.is_none());
        assert!(s.doc().unwrap().doc.slides[1].transition.as_ref().unwrap().advance_after_ms.is_none());
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.slides[1].transition.as_ref().unwrap().advance_after_ms, Some(2500));
        assert!(s.execute("show.clearTiming", &json!({"index": 99})).is_err());
        assert_eq!(s.execute("show.clearTiming", &json!({"index": 1})).unwrap()["cleared"], 1);
        assert_eq!(s.execute("show.clearTiming", &json!({"index": 1})).unwrap()["cleared"], 0);
    }

    /// Clearing timing must keep a transition that stops the previous sound: the sound behaviour
    /// is not "bare" and must not be dropped with the advance-after time.
    #[test]
    fn clearing_timing_keeps_a_transition_with_a_sound_stop() {
        let mut s = Session::with_new();
        s.execute("transition.timing", &json!({"index": 0, "after": 800})).unwrap();
        s.execute("transition.sound", &json!({"index": 0, "stopPrevious": true})).unwrap();
        let v = s.execute("show.clearTiming", &json!({"index": 0})).unwrap();
        assert_eq!(v["cleared"], 1);
        let t = s.doc().unwrap().doc.slides[0].transition.clone().expect("a transition that stops the previous sound is not bare");
        assert!(t.stop_sound);
        assert!(t.advance_after_ms.is_none());
        s.execute("transition.timing", &json!({"index": 0, "after": 500})).unwrap();
        s.execute("show.clearRecording", &json!({"index": 0})).unwrap();
        let t = s.doc().unwrap().doc.slides[0].transition.clone().expect("the sound stop survives clearRecording");
        assert!(t.stop_sound);
        assert!(t.advance_after_ms.is_none());
    }

    #[test]
    fn clear_narration_leaves_other_audio_and_undoes() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let wav = tone(4000);
        let other = tone(3200);
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        s.execute("show.narration", &json!({"index": 1, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        s.execute("slide.go", &json!({"index": 0})).unwrap();
        s.execute("insert.audio", &json!({"name": "tone.wav", "data": base64_encode(&other)})).unwrap();
        let shared = narrations(&s, 0)[0].media;
        assert_eq!(narrations(&s, 1)[0].media, shared);
        let v = s.execute("show.clearNarration", &json!({"index": 0})).unwrap();
        assert_eq!(v["cleared"], 1);
        assert!(narrations(&s, 0).is_empty());
        assert_eq!(narrations(&s, 1).len(), 1);
        assert!(s.doc().unwrap().doc.media(shared).is_some());
        assert!(s.doc().unwrap().doc.slides[0].shapes.iter().any(|sh| matches!(&sh.kind, ShapeKind::Media(m) if !m.narration)));
        s.execute("show.clearNarrationAll", &json!({})).unwrap();
        assert!(narrations(&s, 1).is_empty());
        assert!(s.doc().unwrap().doc.media(shared).is_none());
        assert!(s.doc().unwrap().doc.slides[0].shapes.iter().any(|sh| matches!(&sh.kind, ShapeKind::Media(_))));
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(narrations(&s, 0).len(), 0);
        assert_eq!(narrations(&s, 1).len(), 1);
        assert!(s.doc().unwrap().doc.media(shared).is_some());
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(narrations(&s, 0).len(), 1);
        assert!(s.execute("show.clearNarration", &json!({"index": 99})).is_err());
    }

    /// #1836 review: a hyperlink sound that reuses narration bytes keeps those bytes when the
    /// narration clip is cleared.
    #[test]
    fn clear_narration_keeps_a_shared_hyperlink_sound() {
        use deckcraft_model::text::{Action, Hyperlink};
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let wav = tone(4000);
        let other = tone(3200);
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        s.execute("slide.go", &json!({"index": 0})).unwrap();
        s.execute("insert.audio", &json!({"name": "tone.wav", "data": base64_encode(&other)})).unwrap();
        let clip = narrations(&s, 0)[0].clone();
        // A surviving audio shape's click action plays the narration's own bytes (`a:snd`):
        // clearing the narration removes its shape but must keep the shared media item.
        let doc = s.doc().unwrap();
        let target = doc.doc.slides[0].shapes.iter().find(|sh| matches!(&sh.kind, ShapeKind::Media(m) if !m.narration)).expect("inserted audio").id;
        s.edit(|doc, _| {
            let Some(sl) = doc.slides.first_mut() else { return Err(crate::cmd::bad("test", "no slide")) };
            let sl = Arc::make_mut(sl);
            let sh = sl.shapes.iter_mut().find(|sh| sh.id == target).expect("inserted audio");
            sh.click = Some(Hyperlink {
                action: Action::NextSlide,
                tooltip: String::new(),
                highlight_click: false,
                sound: Some(clip.media),
                stop_sound: false,
                zoom_return: None,
            });
            Ok(())
        })
        .unwrap();
        s.execute("show.clearNarration", &json!({"index": 0})).unwrap();
        assert!(narrations(&s, 0).is_empty(), "the narration clip is gone");
        assert!(s.doc().unwrap().doc.media(clip.media).is_some(), "the hyperlink sound keeps the shared bytes");
    }

    /// A text run's click sound keeps its bytes through the same cleanup path: the narration
    /// clip stays flagged and is removed, and a separate surviving text shape carries the sound.
    #[test]
    fn clear_narration_keeps_a_shared_text_run_sound() {
        use deckcraft_model::text::{Action, Hyperlink, Paragraph, Run, RunProps, TextBody};
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let wav = tone(4000);
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        let clip = narrations(&s, 0)[0].clone();
        let narration = s.doc().unwrap().doc.slides[0]
            .shapes
            .iter()
            .find(|sh| matches!(&sh.kind, ShapeKind::Media(m) if m.narration))
            .expect("narration shape")
            .id;
        s.edit(|doc, _| {
            let id = ShapeId(doc.alloc_id().ok_or_else(|| crate::cmd::bad("test", "no id"))?);
            let Some(sl) = doc.slides.first_mut() else { return Err(crate::cmd::bad("test", "no slide")) };
            let sl = Arc::make_mut(sl);
            let mut body = TextBody::default();
            body.paragraphs.push(Paragraph {
                runs: vec![Run::with(
                    "play",
                    RunProps {
                        link: Some(Hyperlink {
                            action: Action::NextSlide,
                            tooltip: String::new(),
                            highlight_click: false,
                            sound: Some(clip.media),
                            stop_sound: false,
                            zoom_return: None,
                        }),
                        ..Default::default()
                    },
                )],
                ..Default::default()
            });
            // A separate surviving text shape carries the hyperlink; the narration keeps its
            // flag so Clear Narration actually reaches the media cleanup.
            sl.shapes.push(Shape { id, name: "Link".into(), kind: ShapeKind::Shape, text: Some(body), ..Default::default() });
            Ok(())
        })
        .unwrap();
        let v = s.execute("show.clearNarration", &json!({"index": 0})).unwrap();
        assert_eq!(v["cleared"], 1, "the narration clip was removed");
        assert!(narrations(&s, 0).is_empty(), "the narration clip is gone");
        assert!(s.doc().unwrap().doc.media(clip.media).is_some(), "the run's sound keeps the shared bytes");
    }
    /// #1836 review: a table cell run's click sound shares narration bytes, so clearing the
    /// narration must keep the media item the cell hyperlink still points at.
    #[test]
    fn clear_narration_keeps_a_shared_table_cell_sound() {
        use deckcraft_model::Table;
        use deckcraft_model::text::{Action, Hyperlink, Paragraph, Run, RunProps, TextBody};
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let wav = tone(4000);
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        let clip = narrations(&s, 0)[0].clone();
        s.edit(|doc, _| {
            let id = ShapeId(doc.alloc_id().ok_or_else(|| crate::cmd::bad("test", "no id"))?);
            let Some(sl) = doc.slides.first_mut() else { return Err(crate::cmd::bad("test", "no slide")) };
            let sl = Arc::make_mut(sl);
            // A table cell keeps its text in the row's cells, not in the shape body: the
            // surviving run's click sound shares the narration clip's media item.
            let mut table = Table::new(1, 1, 200.0, 40.0);
            let mut body = TextBody::default();
            body.paragraphs.push(Paragraph {
                runs: vec![Run::with(
                    "play",
                    RunProps {
                        link: Some(Hyperlink {
                            action: Action::NextSlide,
                            tooltip: String::new(),
                            highlight_click: false,
                            sound: Some(clip.media),
                            stop_sound: false,
                            zoom_return: None,
                        }),
                        ..Default::default()
                    },
                )],
                ..Default::default()
            });
            table.rows[0].cells[0].text = body;
            sl.shapes.push(Shape { id, name: "Table".into(), kind: ShapeKind::Table(table), ..Default::default() });
            Ok(())
        })
        .unwrap();
        s.execute("show.clearNarration", &json!({"index": 0})).unwrap();
        assert!(narrations(&s, 0).is_empty(), "the narration clip is gone");
        assert!(s.doc().unwrap().doc.media(clip.media).is_some(), "the cell's sound keeps the shared bytes");
    }

    /// A shape by id, whichever slide of the deck holds it.
    fn doc_shape(s: &Session, id: ShapeId) -> Option<Shape> {
        let doc = s.doc().unwrap();
        doc.doc.slides.iter().find_map(|sl| sl.shape(id)).cloned()
    }

    fn shape_mut(doc: &mut deckcraft_model::Presentation, id: ShapeId) -> Option<&mut Shape> {
        for sl in &mut doc.slides {
            let sl = Arc::make_mut(sl);
            if let Some(sh) = sl.shape_mut(id) {
                return Some(sh);
            }
        }
        None
    }

    /// Ordinary ink the user drew on the slide, with no recording tag.
    fn add_user_ink(s: &mut Session, slide: usize) -> ShapeId {
        s.edit(|doc, _| {
            let id = ShapeId(doc.alloc_id().ok_or_else(|| bad("test", NO_ID_SPACE))?);
            let size = doc.slide_size;
            let Some(sl) = doc.slides.get_mut(slide) else { return Err(bad("test", "no slide")) };
            Arc::make_mut(sl).shapes.push(Shape {
                id,
                name: "Ink".into(),
                xfrm: Some(Xfrm::new(0.0, 0.0, size.width, size.height)),
                kind: ShapeKind::Ink {
                    strokes: vec![InkStroke {
                        points: vec![(1.0, 2.0, 0.5), (3.0, 4.0, 0.5)],
                        color: Rgba::rgb(10, 20, 30),
                        width: 2.0,
                        highlighter: false,
                        at_ms: None,
                    }],
                },
                ..Default::default()
            });
            Ok(id)
        })
        .unwrap()
    }

    /// Mark a shape as a camera/screen recording, the way the recorder tags its media.
    fn mark_recorded_shape(s: &mut Session, id: ShapeId) {
        s.edit(|doc, _| {
            let sh = shape_mut(doc, id).ok_or_else(|| bad("test", "no shape"))?;
            mark_recorded(sh, crate::cmd::RECORDED_MEDIA);
            Ok(())
        })
        .unwrap();
    }

    /// Give a Cameo a recorded clip instead of the live feed.
    fn record_cameo(s: &mut Session, id: ShapeId) -> deckcraft_model::MediaId {
        s.edit(|doc, _| {
            let m = doc.add_media("camera.mp4", "video/mp4", vec![1, 2, 3]).ok_or_else(|| bad("test", NO_ID_SPACE))?;
            let sh = shape_mut(doc, id).ok_or_else(|| bad("test", "no shape"))?;
            let c = sh.cameo.as_mut().ok_or_else(|| bad("test", "not a Cameo"))?;
            c.recorded = Some(m);
            c.live = false;
            Ok(m)
        })
        .unwrap()
    }

    fn ink_layers(s: &Session, slide: usize) -> Vec<Shape> {
        s.doc().unwrap().doc.slides[slide].shapes.iter().filter(|sh| matches!(sh.kind, ShapeKind::Ink { .. })).cloned().collect()
    }

    fn cameo(s: &Session, id: ShapeId) -> deckcraft_model::Cameo {
        doc_shape(s, id).and_then(|sh| sh.cameo.clone()).unwrap()
    }

    /// A recorded narration and an opaque part can share one media item when their bytes match.
    /// Clearing the recording must not take the part's bytes with it.
    /// A recorded stroke carries the slide clock it was drawn on, so a preview can reveal it then.
    #[test]
    fn a_recorded_stroke_keeps_its_time() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        s.execute("ink.stroke", &json!({"index": 0, "points": [[10, 10], [40, 40]], "at": 1500})).unwrap();
        let doc = s.doc().unwrap();
        let at = doc.doc.slides[0].shapes.iter().find_map(|sh| match &sh.kind {
            ShapeKind::Ink { strokes } => strokes.last().and_then(|k| k.at_ms),
            _ => None,
        });
        assert_eq!(at, Some(1500));
    }

    #[test]
    fn clearing_recorded_narration_keeps_an_opaque_part_that_shares_its_media() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let wav = tone(4000);
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        let media = {
            let st = s.doc().unwrap();
            st.doc.slides[0]
                .shapes
                .iter()
                .find_map(|sh| match &sh.kind {
                    ShapeKind::Media(c) if c.narration => Some(c.media),
                    _ => None,
                })
                .expect("narration clip")
        };
        s.edit(|doc, _| {
            let id = ShapeId(doc.alloc_id().ok_or_else(|| crate::cmd::bad("test", "no id"))?);
            let sl = std::sync::Arc::make_mut(&mut doc.slides[0]);
            sl.shapes.push(deckcraft_model::Shape {
                id,
                name: "Embedded object".into(),
                kind: ShapeKind::Opaque {
                    xml: "<p:oleObj/>".into(),
                    preview: Some(media),
                    label: "Object".into(),
                    parts: vec![("rId1".into(), "oleObject".into(), media)],
                },
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        s.execute("show.clearRecording", &json!({"scope": "current", "index": 0})).unwrap();
        assert!(s.doc().unwrap().doc.media.iter().any(|m| m.id == media), "the part still resolves to its media");
    }
    /// A narration poster that shares its media item with an artistic picture's original must not
    /// take that item when the recording is cleared: Reset Picture still needs it to restore or
    /// re-apply the effect, and PPTX export writes `a14:imgLayer` from it. Second half: the same
    /// cleanup drops the narration's bytes when no picture references them.
    #[test]
    fn clearing_recorded_narration_keeps_an_artistic_original_that_shares_its_media() {
        use deckcraft_model::style::Artistic;
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let wav = tone(4000);
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        let media = {
            let st = s.doc().unwrap();
            st.doc.slides[0]
                .shapes
                .iter()
                .find_map(|sh| match &sh.kind {
                    ShapeKind::Media(c) if c.narration => Some(c.media),
                    _ => None,
                })
                .expect("narration clip")
        };
        // An artistic picture whose effect original is the narration's own media item — the
        // sharing the cleanup must survive, as in the report. A distinct processed copy
        // keeps the sharing exact (`add_media` dedups identical bytes).
        let shown = s
            .edit(|doc, _| {
                let id = doc.alloc_id().ok_or_else(|| crate::cmd::bad("test", "no id"))?;
                let shown = doc.add_media("effect.png", "image/png", vec![0x89, 0x50, 0x4E, 0x47]).expect("effect bytes");
                let sl = std::sync::Arc::make_mut(&mut doc.slides[0]);
                sl.shapes.push(deckcraft_model::Shape {
                    id: ShapeId(id),
                    name: "Artistic picture".into(),
                    xfrm: Some(deckcraft_geom::Xfrm::new(10.0, 10.0, 100.0, 100.0)),
                    kind: ShapeKind::Picture {
                        fill: deckcraft_model::style::PictureFill {
                            media: shown,
                            artistic: Some(Artistic { effect: "artisticBlur".into(), original: media }),
                            ..Default::default()
                        },
                    },
                    ..Default::default()
                });
                Ok(shown)
            })
            .unwrap();
        s.execute("show.clearRecording", &json!({"scope": "current", "index": 0})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        assert!(doc.media.iter().any(|m| m.id == media), "the artistic original still resolves to its media");
        assert!(doc.media.iter().any(|m| m.id == shown), "the picture's processed copy stays");
        // Without the picture the same cleanup drops the narration's bytes: remove the picture,
        // re-add narration, and clear again.
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        let media2 = s.doc().unwrap().doc.slides[0]
            .shapes
            .iter()
            .find_map(|sh| match &sh.kind {
                ShapeKind::Media(c) if c.narration => Some(c.media),
                _ => None,
            })
            .expect("second narration clip");
        s.edit(|doc, _| {
            let sl = std::sync::Arc::make_mut(&mut doc.slides[0]);
            sl.shapes.retain(|sh| !matches!(&sh.kind, ShapeKind::Picture { .. }));
            Ok(())
        })
        .unwrap();
        s.execute("show.clearRecording", &json!({"scope": "current", "index": 0})).unwrap();
        assert!(s.doc().unwrap().doc.media.iter().all(|m| m.id != media2), "an unused narration item is still dropped");
    }

    #[test]
    fn clear_recording_removes_only_recorded_material_per_scope_and_undoes() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let wav = tone(4000);
        let other = tone(3200);

        // Slide 0: recorded narration, laser, advance timing, ink, screen media and a Cameo clip.
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        s.execute("show.laser", &json!({"index": 0, "points": [[10.0, 20.0, 0], [30.0, 40.0, 500]]})).unwrap();
        s.execute("transition.timing", &json!({"index": 0, "after": 1200})).unwrap();
        s.execute("ink.stroke", &json!({"index": 0, "points": [[10.0, 10.0], [40.0, 40.0]], "width": 2.0})).unwrap();
        let user_ink = add_user_ink(&mut s, 0);
        let ordinary = s.execute("insert.audio", &json!({"name": "tone.wav", "data": base64_encode(&other)})).unwrap();
        let ordinary_id = ShapeId(ordinary["id"].as_u64().unwrap() as u32);
        let screen = s.execute("insert.audio", &json!({"name": "screen.wav", "data": base64_encode(&other)})).unwrap();
        let screen_id = ShapeId(screen["id"].as_u64().unwrap() as u32);
        mark_recorded_shape(&mut s, screen_id);
        let screen_media = doc_shape(&s, screen_id).and_then(|sh| match &sh.kind {
            ShapeKind::Media(m) => Some(m.media),
            _ => None,
        });
        let cam = s.execute("insert.cameo", &json!({"slide": 0})).unwrap();
        let cam_id = ShapeId(cam["id"].as_u64().unwrap() as u32);
        let cam_media = record_cameo(&mut s, cam_id);

        // Slide 1 stays recorded when only the current slide is cleared.
        s.execute("show.narration", &json!({"index": 1, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        s.execute("transition.timing", &json!({"index": 1, "after": 900})).unwrap();
        s.execute("slide.go", &json!({"index": 0})).unwrap();

        let v = s.execute("show.clearRecording", &json!({"scope": "current"})).unwrap();
        assert_eq!(v["cleared"], 6, "narration, laser, timing, recorded ink, screen media and the Cameo clip");
        assert_eq!(v["slides"], 1);
        let d = s.doc().unwrap();
        assert!(narrations(&s, 0).is_empty());
        assert!(d.doc.slides[0].laser.is_none());
        // The recording's advance time goes; the deck's own transition stays.
        assert!(d.doc.slides[0].transition.as_ref().is_none_or(|t| t.advance_after_ms.is_none()));
        assert_eq!(ink_layers(&s, 0).len(), 1, "the user's ink layer stays");
        assert_eq!(ink_layers(&s, 0)[0].id, user_ink);
        assert!(d.doc.slides[0].shapes.iter().any(|sh| sh.id == ordinary_id), "ordinary audio stays");
        assert!(d.doc.slides[0].shapes.iter().all(|sh| sh.id != screen_id), "recorded screen media goes");
        assert!(d.doc.media(cam_media).is_none(), "the Cameo's recorded clip goes");
        let c = cameo(&s, cam_id);
        assert!(c.live && c.recorded.is_none());
        assert_eq!(narrations(&s, 1).len(), 1, "the other slide keeps its recording");
        assert_eq!(s.doc().unwrap().doc.slides[1].transition.as_ref().unwrap().advance_after_ms, Some(900));

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(narrations(&s, 0).len(), 1);
        assert!(s.doc().unwrap().doc.slides[0].laser.is_some());
        assert_eq!(s.doc().unwrap().doc.slides[0].transition.as_ref().unwrap().advance_after_ms, Some(1200));
        assert_eq!(ink_layers(&s, 0).len(), 2);
        assert!(doc_shape(&s, screen_id).is_some());
        assert!(s.doc().unwrap().doc.media(cam_media).is_some());
        assert!(cameo(&s, cam_id).recorded.is_some());
        assert!(screen_media.is_some_and(|m| s.doc().unwrap().doc.media(m).is_some()));

        s.execute("edit.redo", &json!({})).unwrap();
        assert!(narrations(&s, 0).is_empty());

        let v = s.execute("show.clearRecording", &json!({"scope": "all"})).unwrap();
        assert_eq!(v["cleared"], 2, "the other slide's narration and timing");
        assert_eq!(v["slides"], 1);
        assert!(narrations(&s, 1).is_empty());
        assert!(s.doc().unwrap().doc.slides[1].transition.as_ref().is_none_or(|t| t.advance_after_ms.is_none()));

        let v = s.execute("show.clearRecording", &json!({"scope": "all"})).unwrap();
        assert_eq!((v["cleared"].as_u64(), v["slides"].as_u64()), (Some(0), Some(0)));
        assert!(s.execute("show.clearRecording", &json!({"scope": "folder"})).is_err());
        assert!(s.execute("show.clearRecording", &json!({"scope": "current", "index": 99})).is_err());
    }

    #[test]
    fn an_explicit_scope_wins_over_all() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let wav = tone(4000);
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        s.execute("show.narration", &json!({"index": 1, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        s.execute("slide.go", &json!({"index": 0})).unwrap();

        // `scope: "current"` names the slide; `all` must not widen it to the whole deck.
        let v = s.execute("show.clearRecording", &json!({"scope": "current", "all": true})).unwrap();
        assert_eq!(v["slides"], 1, "the explicit scope keeps the command on one slide");
        assert!(narrations(&s, 0).is_empty(), "the current slide's recording goes");
        assert_eq!(narrations(&s, 1).len(), 1, "the other slide keeps its recording");

        // Without a scope, `all` still selects the whole deck.
        s.execute("slide.go", &json!({"index": 0})).unwrap();
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        let v = s.execute("show.clearRecording", &json!({"all": true})).unwrap();
        assert_eq!(v["slides"], 2, "without a scope, `all` clears every slide");
    }

    #[test]
    fn reset_cameo_drops_the_recording_and_restores_placement_per_scope() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let first = s.execute("insert.cameo", &json!({"slide": 0})).unwrap();
        let first = ShapeId(first["id"].as_u64().unwrap() as u32);
        let second = s.execute("insert.cameo", &json!({"slide": 1})).unwrap();
        let second = ShapeId(second["id"].as_u64().unwrap() as u32);
        let default = doc_shape(&s, first).and_then(|sh| sh.xfrm).unwrap();
        let media = record_cameo(&mut s, first);

        // Shape commands edit the slide they are on, so go to each Cameo's slide first.
        s.execute("slide.go", &json!({"index": 0})).unwrap();
        s.execute("shape.setBounds", &json!({"x": 20.0, "y": 30.0, "w": 220.0, "h": 160.0, "ids": [first.0]})).unwrap();
        s.execute("slide.go", &json!({"index": 1})).unwrap();
        s.execute("shape.setBounds", &json!({"x": 40.0, "y": 50.0, "w": 120.0, "h": 80.0, "ids": [second.0]})).unwrap();
        let moved = doc_shape(&s, first).and_then(|sh| sh.xfrm).unwrap();
        let second_moved = doc_shape(&s, second).and_then(|sh| sh.xfrm).unwrap();
        assert_ne!(moved, default);

        s.execute("slide.go", &json!({"index": 0})).unwrap();
        let v = s.execute("show.resetCameo", &json!({"scope": "current"})).unwrap();
        assert_eq!((v["reset"].as_u64(), v["slides"].as_u64()), (Some(1), Some(1)));
        assert_eq!(doc_shape(&s, first).and_then(|sh| sh.xfrm), Some(default));
        assert!(cameo(&s, first).live && cameo(&s, first).recorded.is_none());
        assert!(s.doc().unwrap().doc.media(media).is_none(), "the recorded clip's media goes");
        assert_eq!(doc_shape(&s, second).and_then(|sh| sh.xfrm), Some(second_moved), "the other slide keeps its placement");

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(doc_shape(&s, first).and_then(|sh| sh.xfrm), Some(moved));
        assert!(cameo(&s, first).recorded.is_some());
        assert!(s.doc().unwrap().doc.media(media).is_some());

        let v = s.execute("show.resetCameo", &json!({"scope": "all"})).unwrap();
        assert_eq!((v["reset"].as_u64(), v["slides"].as_u64()), (Some(2), Some(2)));
        assert_eq!(doc_shape(&s, second).and_then(|sh| sh.xfrm), Some(default));

        // A slide with no Cameo is a no-op reported as zero.
        s.execute("slide.new", &json!({})).unwrap();
        let last = s.doc().unwrap().doc.slides.len() - 1;
        s.execute("slide.go", &json!({"index": last})).unwrap();
        let v = s.execute("show.resetCameo", &json!({"scope": "current"})).unwrap();
        assert_eq!((v["reset"].as_u64(), v["slides"].as_u64()), (Some(0), Some(0)));
        assert!(s.execute("show.resetCameo", &json!({"scope": "all", "index": 99})).is_err());
    }

    #[test]
    fn cleared_recording_stays_cleared_through_pptx() {
        let mut s = Session::new();
        open_sample(&mut s).unwrap();
        let wav = tone(4000);
        let other = tone(3200);
        s.execute("show.narration", &json!({"index": 0, "name": "narration.wav", "data": base64_encode(&wav)})).unwrap();
        s.execute("show.laser", &json!({"index": 0, "points": [[1.0, 2.0, 0], [3.0, 4.0, 250]]})).unwrap();
        s.execute("transition.timing", &json!({"index": 0, "after": 700})).unwrap();
        s.execute("insert.audio", &json!({"name": "tone.wav", "data": base64_encode(&other)})).unwrap();

        let before = deckcraft_pptx::import(&deckcraft_pptx::export(&s.doc().unwrap().doc).unwrap()).unwrap();
        assert!(before.slides[0].shapes.iter().any(|sh| matches!(&sh.kind, ShapeKind::Media(m) if m.narration)));
        assert!(before.slides[0].laser.is_some());
        assert_eq!(before.slides[0].transition.as_ref().unwrap().advance_after_ms, Some(700));

        s.execute("show.clearRecording", &json!({"scope": "all"})).unwrap();
        let after = deckcraft_pptx::import(&deckcraft_pptx::export(&s.doc().unwrap().doc).unwrap()).unwrap();
        assert!(!after.slides[0].shapes.iter().any(|sh| matches!(&sh.kind, ShapeKind::Media(m) if m.narration)));
        assert!(after.slides[0].laser.is_none());
        assert!(after.slides.iter().all(|sl| sl.transition.as_ref().is_none_or(|t| t.advance_after_ms.is_none())));
        assert!(after.slides[0].shapes.iter().any(|sh| matches!(&sh.kind, ShapeKind::Media(m) if !m.narration)), "ordinary audio stays");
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
            media_names.iter().any(|name| name.eq_ignore_ascii_case("Podcast Episode 12.mka")),
            "the inserted file name survives as the shape's explicit original filename: {doc}"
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
