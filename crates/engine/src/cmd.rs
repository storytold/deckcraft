//! The command registry. Ids follow PowerPoint's ribbon and menu structure.

pub mod animation;
pub mod arrange;
pub mod artistic;
pub mod background;
pub mod compress;
pub mod design;
pub mod edit;
pub mod file;
pub mod find;
pub mod format;
pub mod ideas;
pub mod insert;
pub mod inspect;
pub mod media;
pub mod merge;
pub mod picture_style;
pub mod points;
pub mod recolor;
pub mod reuse;
pub mod review;
mod richclip;
pub mod selection;
pub mod shape;
pub mod slide;
pub mod smartart;
pub mod table;
pub mod text;
pub mod three_d;
pub mod transition;
pub mod zoom;

use deckcraft_geom::Xfrm;
use deckcraft_model::ShapeId;
use serde::Serialize;
use serde_json::{Value, json};

use crate::{EngineError, Result, Session};

pub type Run = fn(&mut Session, &Value) -> Result<Value>;
pub type Enabled = fn(&Session) -> std::result::Result<(), String>;

pub struct CommandSpec {
    pub id: &'static str,
    pub label: &'static str,
    /// Where it lives: `["Home", "Font"]` (ribbon tab and group) or `["Arrange"]` (menu).
    pub menu: &'static [&'static str],
    pub shortcut: Option<&'static str>,
    /// The parameters as `describe` and `commands` show them, read by [`parse_params`]: `?` marks
    /// an optional key, a spaced ` | ` separates alternative sets of keys (so alternative values
    /// are written unspaced, `ms|null`), `(…)` is a remark and `→` starts the answer.
    pub params: &'static str,
    pub enabled: Enabled,
    pub run: Run,
    pub journal: bool,
    pub undoable: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct CommandInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub menu: Vec<&'static str>,
    pub shortcut: Option<&'static str>,
    pub params: &'static str,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<String>,
    /// What the command acts on when its selection check fails but `ids`/`id` is given.
    #[serde(rename = "actsOn", skip_serializing_if = "Option::is_none")]
    pub acts_on: Option<String>,
}

impl CommandSpec {
    /// Holds because `Session::execute` skips the selection check when `id` or `ids` is given.
    pub fn acts_on(&self) -> Option<String> {
        let keys = param_keys(self.params).unwrap_or_default();
        let named = if keys.contains(&"ids") {
            Some("the shapes in `ids`")
        } else if keys.contains(&"id") {
            Some("the shape in `id`")
        } else {
            None
        };
        let reason = (self.enabled)(&Session::with_new()).err()?;
        Some(match (reason.as_str(), named) {
            (SELECT_TEXT_OR_SHAPE, _) => "Acts on the selected text or shapes.".into(),
            (NOTHING_SELECTED, Some(n)) => format!("Acts on {n}, else on the selected shapes."),
            (NOTHING_SELECTED, None) => "Acts on the selected shapes.".into(),
            (SELECT_TWO, Some(n)) => format!("Acts on two or more shapes: {n}, else the selected ones."),
            (SELECT_TWO, None) => "Acts on two or more selected shapes.".into(),
            (NO_TEXT_POINT, _) => "Acts on the text being edited; text.edit starts editing a shape's text.".into(),
            _ => return None,
        })
    }

    pub fn info(&self, s: &Session) -> CommandInfo {
        let e = (self.enabled)(s);
        CommandInfo {
            id: self.id,
            label: self.label,
            menu: self.menu.to_vec(),
            shortcut: self.shortcut,
            params: self.params,
            enabled: e.is_ok(),
            disabled_reason: e.err(),
            acts_on: acts_on_cached(self.id),
        }
    }
}

/// [`CommandSpec::acts_on`] for every command, computed once: it needs a fresh session per
/// command, which is too slow to redo on every list_commands.
fn acts_on_cached(id: &str) -> Option<String> {
    static ACTS: std::sync::OnceLock<std::collections::HashMap<&'static str, String>> = std::sync::OnceLock::new();
    ACTS.get_or_init(|| command_specs().iter().filter_map(|c| c.acts_on().map(|a| (c.id, a))).collect()).get(id).cloned()
}

pub fn always(_: &Session) -> std::result::Result<(), String> {
    Ok(())
}
pub fn has_doc(s: &Session) -> std::result::Result<(), String> {
    s.active().map(|_| ()).ok_or_else(|| "no presentation open".into())
}
pub fn has_slide(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    if s.active().is_some_and(|d| !d.doc.slides.is_empty() || d.selection.target != crate::Target::Slides) { Ok(()) } else { Err("no slides".into()) }
}
pub const NOTHING_SELECTED: &str = "nothing selected";
pub const SELECT_TWO: &str = "select two or more objects";
pub const NO_TEXT_POINT: &str = "no text insertion point";
pub const SELECT_TEXT_OR_SHAPE: &str = "select text or a shape";
pub fn has_selection(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    if s.active().is_some_and(|d| !d.selection.shapes.is_empty()) { Ok(()) } else { Err(NOTHING_SELECTED.into()) }
}
pub fn has_two(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    if s.active().is_some_and(|d| d.selection.shapes.len() >= 2) { Ok(()) } else { Err(SELECT_TWO.into()) }
}
pub fn has_text(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    if s.active().is_some_and(|d| d.selection.text.is_some()) { Ok(()) } else { Err(NO_TEXT_POINT.into()) }
}
/// Text editing or selected shapes (formatting commands apply to either).
pub fn has_text_or_shapes(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    if s.active().is_some_and(|d| d.selection.text.is_some() || !d.selection.shapes.is_empty()) { Ok(()) } else { Err(SELECT_TEXT_OR_SHAPE.into()) }
}

pub fn can_undo(s: &Session) -> std::result::Result<(), String> {
    if s.active().is_some_and(|d| !d.history.undo.is_empty()) { Ok(()) } else { Err("nothing to undo".into()) }
}
pub fn can_redo(s: &Session) -> std::result::Result<(), String> {
    if s.active().is_some_and(|d| !d.history.redo.is_empty()) { Ok(()) } else { Err("nothing to redo".into()) }
}

macro_rules! cmd {
    ($id:literal, $label:literal, [$($m:literal),*], $sc:expr, $params:literal, $en:expr, $run:expr) => {
        $crate::cmd::CommandSpec { id: $id, label: $label, menu: &[$($m),*], shortcut: $sc, params: $params, enabled: $en, run: $run, journal: true, undoable: true }
    };
    (query $id:literal, $label:literal, [$($m:literal),*], $sc:expr, $params:literal, $en:expr, $run:expr) => {
        $crate::cmd::CommandSpec { id: $id, label: $label, menu: &[$($m),*], shortcut: $sc, params: $params, enabled: $en, run: $run, journal: false, undoable: false }
    };
    (noundo $id:literal, $label:literal, [$($m:literal),*], $sc:expr, $params:literal, $en:expr, $run:expr) => {
        $crate::cmd::CommandSpec { id: $id, label: $label, menu: &[$($m),*], shortcut: $sc, params: $params, enabled: $en, run: $run, journal: true, undoable: false }
    };
}
pub(crate) use cmd;

pub fn command_specs() -> &'static [CommandSpec] {
    static SPECS: std::sync::OnceLock<Vec<CommandSpec>> = std::sync::OnceLock::new();
    SPECS.get_or_init(|| {
        let mut v = Vec::new();
        v.extend(file::specs());
        v.extend(edit::specs());
        v.extend(slide::specs());
        v.extend(reuse::specs());
        v.extend(insert::specs());
        v.extend(smartart::specs());
        v.extend(shape::specs());
        v.extend(background::specs());
        v.extend(picture_style::specs());
        v.extend(recolor::specs());
        v.extend(arrange::specs());
        v.extend(selection::specs());
        v.extend(merge::specs());
        v.extend(points::specs());
        v.extend(text::specs());
        v.extend(format::specs());
        v.extend(design::specs());
        v.extend(ideas::specs());
        v.extend(transition::specs());
        v.extend(animation::specs());
        v.extend(table::specs());
        v.extend(find::specs());
        v.extend(review::specs());
        v.extend(inspect::specs());
        v.extend(media::specs());
        v.extend(artistic::specs());
        v.extend(zoom::specs());
        v.extend(compress::specs());
        v
    })
}

pub fn find_command(id: &str) -> Option<&'static CommandSpec> {
    command_specs().iter().find(|c| c.id == id)
}

/// Commands named like `id`, for the unknown-command answer (#298): `new` names file.new and
/// slide.new, `slide.nw` names slide.new. Empty when nothing is close.
pub fn like_it(id: &str) -> String {
    let id = id.to_ascii_lowercase();
    let last = id.rsplit('.').next().unwrap_or(&id);
    let mut found: Vec<(usize, &str)> = command_specs()
        .iter()
        .filter_map(|c| {
            let cid = c.id.to_ascii_lowercase();
            let clast = cid.rsplit('.').next().unwrap_or(&cid);
            let rank = if clast == last || cid == id {
                0
            } else if cid.contains(&id) || (last.len() >= 3 && clast.contains(last)) {
                1
            } else {
                let d = edit_distance(&cid, &id).min(edit_distance(clast, last) + 1);
                if d > 2 {
                    return None;
                }
                1 + d
            };
            Some((rank, c.id))
        })
        .collect();
    found.sort_unstable();
    found.truncate(6);
    if found.is_empty() {
        String::new()
    } else {
        format!("; commands named like it: {}", found.iter().map(|(_, id)| *id).collect::<Vec<_>>().join(", "))
    }
}

/// Levenshtein distance of two short ids.
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().take(64).collect();
    let b: Vec<char> = b.chars().take(64).collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let above = prev.get(j + 1).copied().unwrap_or(0);
            let diag = prev.get(j).copied().unwrap_or(0);
            let left = cur.last().copied().unwrap_or(0);
            cur.push((above + 1).min(left + 1).min(diag + usize::from(ca != cb)));
        }
        prev = cur;
    }
    prev.last().copied().unwrap_or(0)
}

/// The "not available" reason with how to make the command available, naming only the
/// parameters it takes (#298).
pub(crate) fn how_to_enable(spec: &CommandSpec, reason: &str) -> String {
    let keys = param_keys(spec.params).unwrap_or_default();
    let pass = if keys.contains(&"ids") {
        ", or pass `ids` to act on those shapes"
    } else if keys.contains(&"id") {
        ", or pass `id` to act on that shape"
    } else {
        ""
    };
    match reason {
        NOTHING_SELECTED => format!("{reason}: edit.select {{\"ids\": [id, …]}} selects shapes{pass}"),
        SELECT_TWO => format!("{reason}: edit.select {{\"ids\": [id, id, …]}} selects them{pass}"),
        SELECT_TEXT_OR_SHAPE => {
            format!("{reason}: edit.select {{\"ids\": [id, …]}} selects shapes, text.edit {{\"id\": id}} starts editing a shape's text{pass}")
        }
        NO_TEXT_POINT => format!("{reason}: text.edit {{\"id\": id}} starts editing a shape's text"),
        "no presentation open" => format!("{reason}: file.new {{}} or file.open {{\"path\": …}} opens one"),
        "no slides" => format!("{reason}: slide.new adds one"),
        _ => reason.to_string(),
    }
}

/// The refusal for a shape id that isn't on the current slide: where it is when it is on another
/// slide, with the call that gets there, because ids are looked up on the current slide only (#298).
pub(crate) fn no_such_shape(doc: &deckcraft_model::Presentation, sel: &crate::Selection, id: ShapeId, cmd: &str) -> EngineError {
    let cur = sel.slide;
    let elsewhere = doc.slides.iter().enumerate().find(|(i, sl)| *i != cur && deckcraft_model::find_shape(&sl.shapes, id).is_some()).map(|(i, _)| i);
    bad(
        cmd,
        match elsewhere {
            Some(i) => format!(
                "shape {id} is on slide index {i}, but shape ids are looked up on the current slide (index {cur}); slide.go {{\"index\": {i}}} switches to it"
            ),
            None => format!("no shape {id} on the current slide (index {cur}); slide.inspect lists its shapes and their ids"),
        },
    )
}

/// The refusal for keys a command doesn't take, with the parameters it does (#298).
pub(crate) fn not_taken(spec: &CommandSpec, unknown: &[&str]) -> String {
    let quoted: Vec<String> = unknown.iter().map(|k| format!("`{k}`")).collect();
    let list = match quoted.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    };
    let takes = spec.params.split('→').next().unwrap_or_default().trim();
    let takes = if takes.is_empty() || takes == "{}" { "no parameters" } else { takes };
    format!("`{}` was given {list}, which it doesn't take. `{}` takes {takes}", spec.id, spec.id)
}

/// The keys a command accepts: the ones its params doc lists, plus `id` wherever `ids?` is
/// optional, because [`targets`] reads either.
pub(crate) fn accepted_keys(spec: &CommandSpec) -> std::result::Result<Vec<&'static str>, String> {
    let params = parse_params(spec.params)?;
    let mut keys: Vec<&'static str> = vec![];
    for p in &params {
        if !keys.contains(&p.name) {
            keys.push(p.name);
        }
    }
    if params.iter().any(|p| p.name == "ids" && p.optional) && !keys.contains(&"id") {
        keys.push("id");
    }
    if spec.id == "format.paragraph" {
        keys.extend(format::paragraph::DIALOG_ONLY);
    }
    Ok(keys)
}

pub(crate) fn param_keys(doc: &str) -> std::result::Result<Vec<&str>, String> {
    let mut keys = vec![];
    for p in parse_params(doc)? {
        if !keys.contains(&p.name) {
            keys.push(p.name);
        }
    }
    Ok(keys)
}

#[derive(Debug, PartialEq)]
pub struct Param<'a> {
    pub name: &'a str,
    pub optional: bool,
    /// What the doc says of it: its values, unit or remark (`rect|roundRect|…`, `[x,y,w,h] pt`).
    pub about: &'a str,
    /// An alternative to the parameter before it in the same object (`color? | none?`).
    pub or: bool,
    /// Which of the doc's alternative objects it belongs to: `{index} | {id}` puts id in object 1.
    pub object: usize,
}

/// The top-level parameters of a params doc: `{preset, rect?: [x,y,w,h] pt} | {id}` gives preset,
/// rect (optional, `[x,y,w,h] pt`) and id (in the second object). Text after `→` is the result
/// and is skipped. Errs where the doc strays from that grammar.
pub fn parse_params(doc: &str) -> std::result::Result<Vec<Param<'_>>, String> {
    let doc = doc.split('→').next().unwrap_or_default();
    let mut params: Vec<Param> = vec![];
    let mut open: Vec<char> = vec![];
    let mut expect_key = false;
    let mut or = false;
    let mut objects: usize = 0;
    let mut about_from: Option<usize> = None;
    let mut chars = doc.char_indices().peekable();
    let mut prev = ' ';
    fn end_about<'a>(doc: &'a str, params: &mut [Param<'a>], from: &mut Option<usize>, to: usize) {
        if let (Some(f), Some(p)) = (from.take(), params.last_mut()) {
            p.about = doc.get(f..to).unwrap_or_default().trim();
        }
    }
    while let Some((i, c)) = chars.next() {
        let in_object = open == ['{'];
        match c {
            '{' | '[' | '(' => {
                open.push(c);
                if open == ['{'] {
                    expect_key = true;
                    objects += 1;
                    or = false;
                }
            }
            '}' | ']' | ')' => {
                if in_object {
                    end_about(doc, &mut params, &mut about_from, i);
                }
                open.pop();
            }
            ',' if in_object => {
                end_about(doc, &mut params, &mut about_from, i);
                expect_key = true;
            }
            '|' if in_object && prev == ' ' && chars.peek().is_some_and(|(_, n)| *n == ' ') => {
                end_about(doc, &mut params, &mut about_from, i);
                expect_key = true;
                or = true;
            }
            c if in_object && expect_key && (c.is_ascii_alphabetic() || c == '_') => {
                let mut end = i + c.len_utf8();
                while let Some((j, n)) = chars.peek().copied().filter(|(_, n)| n.is_ascii_alphanumeric() || *n == '_') {
                    end = j + n.len_utf8();
                    chars.next();
                }
                let after = doc.get(end..).unwrap_or_default();
                let rest = after.trim_start_matches('?').trim_start();
                let at = doc.len() - rest.len();
                about_from = match rest.chars().next() {
                    Some(':') => Some(at + 1),
                    Some('(') => Some(at),
                    Some(',' | '}' | '|') => None,
                    _ => return Err(format!("`{}` is followed by `{}`", &doc[i..end], rest.chars().take(12).collect::<String>())),
                };
                params.push(Param { name: &doc[i..end], optional: after.starts_with('?'), about: "", or, object: objects.saturating_sub(1) });
                or = false;
                expect_key = false;
            }
            c if in_object && expect_key && !c.is_whitespace() => return Err(format!("expected a key at `{}`", &doc[i..])),
            _ => {}
        }
        prev = c;
    }
    Ok(params)
}

// ---------- param helpers ----------

/// The deck has used every object id (a hostile file can arrive that way): it cannot grow, and
/// growing would duplicate ids (#407).
pub(crate) const NO_ID_SPACE: &str = "the presentation has used every object id and can hold no more";

/// A style command whose keys are all optional is refused when it is given none of them, rather
/// than answering `changed` for a call that sets nothing.
pub(crate) fn require_any(p: &Value, cmd: &str, keys: &[&str]) -> Result<()> {
    if keys.iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null())) {
        return Ok(());
    }
    let (last, rest) = keys.split_last().map_or(("", &[][..]), |(l, r)| (*l, r));
    Err(bad(cmd, format!("`{cmd}` was given nothing to set: pass {} or {last}", rest.join(", "))))
}

pub(crate) fn bad(cmd: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.into(), msg: msg.into() }
}
/// A slide index past the end, naming the range that is valid (`n` is the slide count).
pub(crate) fn no_slide(cmd: &str, i: usize, n: usize) -> EngineError {
    let has = match n {
        0 => "no slides".to_string(),
        1 => "1 slide (index 0)".to_string(),
        n => format!("{n} slides (indices 0 through {})", n - 1),
    };
    bad(cmd, format!("no slide at index {i}: the presentation has {has}"))
}
pub(crate) fn f64_param(p: &Value, key: &str) -> Option<f64> {
    p.get(key).and_then(Value::as_f64).filter(|v| v.is_finite())
}
pub(crate) fn f64_or(p: &Value, key: &str, default: f64) -> f64 {
    f64_param(p, key).unwrap_or(default)
}
pub(crate) fn bool_param(p: &Value, key: &str) -> Option<bool> {
    p.get(key).and_then(Value::as_bool)
}
pub(crate) fn bool_or(p: &Value, key: &str, default: bool) -> bool {
    bool_param(p, key).unwrap_or(default)
}
pub(crate) fn str_param<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str)
}
pub(crate) fn usize_param(p: &Value, key: &str) -> Option<usize> {
    p.get(key).and_then(Value::as_u64).and_then(|v| usize::try_from(v).ok())
}
/// An index param: `Ok(None)` when absent (callers may fall back to the selection), `Err` when
/// present but not a valid index (negative, non-integer), so a bad index never acts on the selection.
pub(crate) fn opt_usize_param(p: &Value, key: &str, cmd: &str) -> Result<Option<usize>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().and_then(|v| usize::try_from(v).ok()).map(Some).ok_or_else(|| bad(cmd, format!("`{key}` is not a valid index: {v}"))),
    }
}
/// A shape id param: `Ok(None)` when absent (callers may fall back to the selection), `Err` when
/// present but not a valid id (negative, non-integer, beyond `u32`), so a bad id never edits the selection.
pub(crate) fn id_param(p: &Value, key: &str, cmd: &str) -> Result<Option<ShapeId>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .map(|v| Some(ShapeId(v)))
            .ok_or_else(|| bad(cmd, format!("`{key}` is not a valid shape id: {v}"))),
    }
}
/// A box as commands answer it: `[x, y, w, h]` in slide points.
pub(crate) fn rect_json(x: &Xfrm) -> Value {
    json!([x.x, x.y, x.w, x.h])
}
/// A list of shape ids: `Ok(None)` when absent, `Err` naming the entry when one is not an integer
/// id (a `$name` left unsubstituted, a float, a negative number), so `edit.select {ids:
/// ["$sl.placeholders.title"]}` is refused instead of selecting nothing and answering ok.
pub(crate) fn ids_param(p: &Value, key: &str) -> Result<Option<Vec<ShapeId>>> {
    let Some(a) = p.get(key).filter(|v| !v.is_null()) else { return Ok(None) };
    let a = a.as_array().ok_or_else(|| bad(CALLING_COMMAND, format!("`{key}` must be a list of shape ids, not {a}")))?;
    a.iter()
        .map(|v| {
            v.as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .map(ShapeId)
                .ok_or_else(|| bad(CALLING_COMMAND, format!("`{key}` entry {v} is not a shape id (an integer, as slide.inspect lists them)")))
        })
        .collect::<Result<Vec<_>>>()
        .map(Some)
}
/// `[x, y, w, h]` in points.
pub(crate) fn rect_param(p: &Value, key: &str) -> Option<Xfrm> {
    let a = p.get(key)?.as_array()?;
    let f = |i: usize| a.get(i).and_then(Value::as_f64).filter(|v| v.is_finite());
    Some(Xfrm::new(f(0)?, f(1)?, f(2)?.abs(), f(3)?.abs()))
}
pub(crate) fn with_param(p: &Value, key: &str, v: Value) -> Value {
    let mut m = p.as_object().cloned().unwrap_or_default();
    m.insert(key.to_string(), v);
    Value::Object(m)
}

/// Targets: `ids` / `id` params, else the selection.
pub(crate) fn targets(s: &Session, p: &Value) -> Result<Vec<ShapeId>> {
    // `ids_param` refuses an entry that is no shape id, naming it.
    if let Some(ids) = ids_param(p, "ids")? {
        // An explicit empty list is a caller's mistake, not "the selection": acting on the
        // selection instead was a trap an agent fell into (#298).
        if ids.is_empty() {
            return Err(EngineError::Other("`ids` is empty: pass the shape ids, or leave `ids` out to act on the selected shapes".into()));
        }
        return Ok(ids);
    }
    if let Some(id) = id_param(p, "id", CALLING_COMMAND)? {
        return Ok(vec![id]);
    }
    Ok(s.doc()?.selection.shapes.clone())
}

/// The command [`targets`] and [`ids_param`] give their refusals: they are not told which command
/// reads the ids, so `Session::execute` puts the id of the command that ran in its place
/// ([`for_command`]) and the refusal names the call that failed.
pub(crate) const CALLING_COMMAND: &str = "shape";

/// `e` with the command that ran in place of [`CALLING_COMMAND`].
pub(crate) fn for_command(e: EngineError, id: &str) -> EngineError {
    match e {
        EngineError::BadParams { cmd, msg } if cmd == CALLING_COMMAND => EngineError::BadParams { cmd: id.into(), msg },
        e => e,
    }
}

/// The shape tree an ID-targeted command edits. An explicit slide is scoped to that slide's
/// shape tree and never changes the session's visible slide or selection. Only the commands in
/// [`SLIDE_TARGETED`] read `slide` as the slide to edit; for any other command `slide` means
/// something else (a link's destination, say) and the active selection is used.
pub(crate) fn target_selection(s: &Session, p: &Value, cmd: &str) -> Result<crate::Selection> {
    match named_slide_target(s, p, cmd)? {
        Some(selection) => Ok(selection),
        None => Ok(s.doc()?.selection.clone()),
    }
}

/// The selection an explicit `slide` names for a command in [`target_selection`]'s list, `None`
/// when the call gives no `slide` or the command reads `slide` as something else.
pub(crate) fn named_slide_target(s: &Session, p: &Value, cmd: &str) -> Result<Option<crate::Selection>> {
    const SLIDE_TARGETED: [&str; 5] = ["text.set", "shape.move", "shape.setBounds", "shape.fill", "format.painterApply"];
    let st = s.doc()?;
    if !SLIDE_TARGETED.contains(&cmd) {
        return Ok(None);
    }
    let Some(slide) = opt_usize_param(p, "slide", cmd)? else { return Ok(None) };
    let has_id = id_param(p, "id", cmd)?.is_some();
    let has_ids = p.get("ids").and_then(Value::as_array).is_some_and(|ids| !ids.is_empty());
    if !has_id && !has_ids {
        return Err(bad(cmd, "`slide` requires `id` or non-empty `ids`"));
    }
    if slide >= st.doc.slides.len() {
        return Err(bad(cmd, format!("no slide {slide}")));
    }
    let mut selection = st.selection.clone();
    selection.slide = slide;
    selection.target = crate::Target::Slides;
    Ok(Some(selection))
}

pub(crate) fn ok() -> Result<Value> {
    Ok(Value::Null)
}

/// Parse a colour param: `"#RRGGBB"`, `"accent1"`…, or `{"scheme":"accent2","lumMod":75000}`.
/// A preset or system colour keeps its base: `{"preset":"red"}`,
/// `{"system":"windowText","last":"#000000"}`. `"mods"` lists transforms in order:
/// `{"preset":"red","mods":[{"op":"inv"},{"op":"inv"}]}`. A list longer than [`MAX_COLOR_MODS`]
/// makes the color invalid.
pub(crate) fn color_param(p: &Value, key: &str) -> Option<deckcraft_model::ColorRef> {
    let v = p.get(key)?;
    color_value(v)
}

/// Most transforms a color param's `"mods"` list may hold.
pub(crate) const MAX_COLOR_MODS: usize = 256;

pub(crate) fn color_value(v: &Value) -> Option<deckcraft_model::ColorRef> {
    use deckcraft_model::ColorRef;
    match v {
        Value::String(s) => {
            if let Some(slot) = deckcraft_color::SchemeSlot::from_xml(s) {
                return Some(ColorRef::scheme(slot));
            }
            if let Some(c) = deckcraft_color::Rgba::from_hex(s) {
                return Some(ColorRef::rgb(c));
            }
            deckcraft_color::preset(s).map(ColorRef::rgb)
        }
        Value::Object(o) => {
            let mut c = if let Some(s) = o.get("scheme").and_then(Value::as_str) {
                ColorRef::scheme(deckcraft_color::SchemeSlot::from_xml(s)?)
            } else if let Some(name) = o.get("preset").and_then(Value::as_str) {
                if !deckcraft_color::is_preset_name(name) {
                    return None;
                }
                ColorRef { base: deckcraft_model::ColorBase::Preset { name: name.to_string() }, mods: vec![] }
            } else if let Some(name) = o.get("system").and_then(Value::as_str) {
                if !deckcraft_color::is_system_name(name) {
                    return None;
                }
                let last = deckcraft_color::Rgba::from_hex(o.get("last").and_then(Value::as_str)?)?;
                ColorRef { base: deckcraft_model::ColorBase::System { name: name.to_string(), last }, mods: vec![] }
            } else {
                ColorRef::rgb(deckcraft_color::Rgba::from_hex(o.get("rgb").and_then(Value::as_str)?)?)
            };
            for (k, val) in o {
                let n = val.as_i64().and_then(|x| i32::try_from(x).ok());
                if let Some(t) = deckcraft_color::ColorTransform::from_xml(k, n) {
                    // A value-bearing transform without a usable integer is skipped, not zeroed.
                    if n.is_some() || t.value().is_none() {
                        c.mods.push(t);
                    }
                }
            }
            // `mods` lists transforms in order, repeats included: `[{"op":"inv"},{"op":"lumMod","val":50000}]`.
            if let Some(list) = o.get("mods") {
                let list = list.as_array()?;
                if list.len() > MAX_COLOR_MODS {
                    return None;
                }
                for m in list {
                    c.mods.push(<deckcraft_color::ColorTransform as serde::Deserialize>::deserialize(m).ok()?);
                }
            }
            Some(c)
        }
        _ => None,
    }
}

/// Look a shape up by id in the edited tree.
pub(crate) fn shape_of(s: &Session, id: ShapeId) -> Result<deckcraft_model::Shape> {
    s.doc()?.shape(id).cloned().ok_or_else(|| EngineError::Other(format!("no shape {id}")))
}

/// Effective box of a shape (placeholders inherit theirs). A table's box is at least as tall as its
/// rows are drawn (rows grow to fit their text), so handles and hit tests match what is shown.
pub fn xfrm_of(doc: &deckcraft_model::Presentation, sel: &crate::Selection, shape: &deckcraft_model::Shape) -> Xfrm {
    let mut x = shape.xfrm.unwrap_or_else(|| ctx_xfrm(doc, sel, shape));
    if let deckcraft_model::ShapeKind::Table(t) = &shape.kind {
        // A loaded table may not be normalized yet: measure the bounded grid an edit will
        // leave, not every cell the file stored.
        let normalized;
        let t = if t.is_normalized() {
            t
        } else {
            normalized = t.normalized();
            &normalized
        };
        let drawn: f64 = table_drawn_heights(doc, sel, t).iter().sum();
        if drawn.is_finite() && drawn > x.h {
            x.h = drawn;
        }
    }
    x
}

/// Row heights of table `t` as drawn: a stored height is a minimum, rows grow to fit their text.
pub fn table_drawn_heights(doc: &deckcraft_model::Presentation, sel: &crate::Selection, t: &deckcraft_model::Table) -> Vec<f64> {
    match text::ctx_for(doc, sel) {
        Some(ctx) => deckcraft_render::table_row_heights(&ctx, t, &deckcraft_text::NoFields),
        None => t.rows.iter().map(|r| r.height).collect(),
    }
}

fn ctx_xfrm(doc: &deckcraft_model::Presentation, sel: &crate::Selection, shape: &deckcraft_model::Shape) -> Xfrm {
    use deckcraft_model::resolve::{self, Ctx};
    match sel.target {
        crate::Target::Slides => doc.slides.get(sel.slide).and_then(|s| Ctx::for_slide(doc, s)).map(|c| resolve::xfrm(&c, shape)),
        crate::Target::Master { master } => doc.masters.get(master).map(|m| resolve::xfrm(&Ctx::for_master(doc, m), shape)),
        t @ (crate::Target::Handout | crate::Target::NotesMaster) => {
            crate::page_master(doc, t).map(|m| resolve::xfrm(&Ctx::for_master(doc, m), shape))
        }
        crate::Target::Layout { master, layout } => {
            doc.masters.get(master).and_then(|m| m.layouts.get(layout).map(|l| resolve::xfrm(&Ctx::for_layout(doc, m, l), shape)))
        }
    }
    .unwrap_or_default()
}

/// Run `f` on each target shape (copy-on-write), materialising inherited boxes first.
pub(crate) fn edit_shapes(s: &mut Session, p: &Value, cmd: &str, f: impl Fn(&mut deckcraft_model::Shape) -> Result<()>) -> Result<Value> {
    edit_shapes_inner(s, p, cmd, false, f)
}

fn edit_shapes_inner(
    s: &mut Session,
    p: &Value,
    cmd: &str,
    reroute_target: bool,
    f: impl Fn(&mut deckcraft_model::Shape) -> Result<()>,
) -> Result<Value> {
    let mut ids = targets(s, p)?;
    if ids.is_empty() {
        return Err(bad(cmd, "no shapes selected"));
    }
    // A shape named twice is edited once.
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| seen.insert(*id));
    // An explicit `slide` scopes the edit to that slide's shapes and leaves the visible slide and
    // the selection as they are.
    if let Some(target) = named_slide_target(s, p, cmd)? {
        return s.edit_with_reroute_selection(reroute_target.then_some(&target), |doc, _sel| {
            // The boxes are read from the shapes in place: no copy of a shape (and its text) per id.
            let boxes: std::collections::HashMap<ShapeId, Xfrm> = ids
                .iter()
                .filter_map(|id| current_shapes(doc, &target).and_then(|v| deckcraft_model::find_shape(v, *id)))
                .map(|sh| (sh.id, xfrm_of(doc, &target, sh)))
                .collect();
            let shapes = crate::shapes_mut(doc, &target).ok_or_else(|| bad(cmd, "no slide"))?;
            let mut n = 0;
            for id in &ids {
                if let Some(sh) = deckcraft_model::find_shape_mut(shapes, *id) {
                    if sh.xfrm.is_none() {
                        sh.xfrm = boxes.get(id).copied();
                    }
                    f(sh)?;
                    n += 1;
                }
            }
            if n == 0 {
                return Err(bad(cmd, "no such shape"));
            }
            Ok(Value::from(n))
        });
    }
    s.edit(|doc, sel| {
        // Without `slide`, each id is looked for where the selection is (the current slide, or the
        // layout or master being edited) first, then on every slide: ids are unique in the
        // presentation, so an id from slide.inspect works from anywhere (#298). The edit makes the
        // shape's slide current, so the window shows the change and later commands act there, and
        // the answer says so.
        let mut n = 0;
        let mut elsewhere: Vec<usize> = vec![];
        let mut missing: Option<ShapeId> = None;
        let origin = sel.clone();
        let mut changed_here = false;
        for id in &ids {
            let here = current_shapes(doc, sel).and_then(|v| deckcraft_model::find_shape(v, *id)).is_some();
            let on_slide = if here { None } else { doc.slides.iter().position(|sl| deckcraft_model::find_shape(&sl.shapes, *id).is_some()) };
            if !here && on_slide.is_none() {
                missing.get_or_insert(*id);
                continue;
            }
            let ctx = match on_slide {
                Some(i) => crate::Selection { slide: i, target: crate::Target::Slides, ..sel.clone() },
                None => sel.clone(),
            };
            let xfrm = current_shapes(doc, &ctx).and_then(|v| deckcraft_model::find_shape(v, *id)).map(|sh| xfrm_of(doc, &ctx, sh));
            let shapes = crate::shapes_mut(doc, &ctx).ok_or_else(|| bad(cmd, "no slide"))?;
            if let Some(sh) = deckcraft_model::find_shape_mut(shapes, *id) {
                if sh.xfrm.is_none() {
                    sh.xfrm = xfrm;
                }
                f(sh)?;
                n += 1;
                match on_slide {
                    Some(i) if !elsewhere.contains(&i) => elsewhere.push(i),
                    Some(_) => {}
                    None => changed_here = true,
                }
            }
        }
        if n == 0 {
            return Err(no_such_shape(doc, sel, missing.or(ids.first().copied()).unwrap_or_default(), cmd));
        }
        if let Some(&i) = elsewhere.last() {
            // The edit reroutes the connectors of the slide the selection ends on; the other slides
            // it changed (where the selection was, and every slide before the last) are rerouted here.
            if changed_here {
                crate::connect::reroute(doc, &origin);
            }
            for &j in elsewhere.iter().filter(|j| **j != i) {
                crate::connect::reroute(doc, &crate::Selection { slide: j, target: crate::Target::Slides, ..origin.clone() });
            }
            sel.slide = i;
            sel.target = crate::Target::Slides;
            sel.slides = doc.slides.get(i).map(|x| vec![x.id]).unwrap_or_default();
            sel.shapes = ids
                .iter()
                .filter(|id| doc.slides.get(i).is_some_and(|sl| deckcraft_model::find_shape(&sl.shapes, **id).is_some()))
                .copied()
                .collect();
            sel.text = None;
            sel.cells = None;
        }
        Ok(if elsewhere.is_empty() { Value::from(n) } else { json!({"changed": n, "onSlides": elsewhere, "currentSlide": sel.slide}) })
    })
}

/// [`edit_shapes`] for edits a locked object refuses (move, size, rotate, flip, reshape, crop):
/// locked targets are left out, and when every target is locked nothing changes. The lock is
/// looked up wherever the shape is, like the edit itself, so a locked shape on another slide
/// stays put.
pub(crate) fn edit_geometry(s: &mut Session, p: &Value, cmd: &str, f: impl Fn(&mut deckcraft_model::Shape) -> Result<()>) -> Result<Value> {
    let ids = targets(s, p)?;
    let target = named_slide_target(s, p, cmd)?;
    let st = s.doc()?;
    let locked = |id: ShapeId| match &target {
        Some(target) => current_shapes(&st.doc, target).and_then(|v| deckcraft_model::find_shape(v, id)).is_some_and(|x| x.locked),
        None => st.shape_anywhere(id).is_some_and(|(x, _)| x.locked),
    };
    let free: Vec<u32> = ids.iter().filter(|id| !locked(**id)).map(|id| id.0).collect();
    if !ids.is_empty() && free.is_empty() {
        return Err(bad(cmd, "the object is locked"));
    }
    edit_shapes_inner(s, &with_param(p, "ids", Value::from(free)), cmd, true, f)
}

pub(crate) fn current_shapes<'a>(doc: &'a deckcraft_model::Presentation, sel: &crate::Selection) -> Option<&'a Vec<deckcraft_model::Shape>> {
    match sel.target {
        crate::Target::Slides => doc.slides.get(sel.slide).map(|s| &s.shapes),
        crate::Target::Master { master } => doc.masters.get(master).map(|m| &m.shapes),
        t @ (crate::Target::Handout | crate::Target::NotesMaster) => crate::page_master(doc, t).map(|m| &m.shapes),
        crate::Target::Layout { master, layout } => doc.masters.get(master).and_then(|m| m.layouts.get(layout)).map(|l| &l.shapes),
    }
}

/// Every name on the slide, group members included, and the number of shapes (which exceeds the
/// number of names when two shapes share one).
pub(crate) fn current_names(doc: &deckcraft_model::Presentation, sel: &crate::Selection) -> (std::collections::HashSet<String>, usize) {
    let mut names = std::collections::HashSet::new();
    let mut count = 0;
    if let Some(v) = current_shapes(doc, sel) {
        deckcraft_model::walk(v, &mut |sh, _| {
            names.insert(sh.name.clone());
            count += 1;
        });
    }
    (names, count)
}

/// The command palette runs a command with `{}`. True when the params doc names a value that
/// call would have to supply (`path`, `rows`, `path? | data`), so the palette must not offer it.
/// A name ending in `?` is optional. Text after `→` is the result, not an input.
pub fn needs_arguments(params: &str) -> bool {
    let input = params.split('→').next().unwrap_or(params);
    // Every key optional, but the command refuses a call that gives none of them.
    if input.contains("(at least one key)") {
        return true;
    }
    let Some(start) = input.find('{') else { return false };
    let inside = input.get(start + 1..).unwrap_or("");
    let inside = inside.split('}').next().unwrap_or(inside);
    split_fields(inside).iter().any(|f| field_requires(f.trim()))
}

fn split_fields(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut depth = 0i32;
    let mut quote = false;
    for (i, c) in s.char_indices() {
        if quote {
            if c == '"' {
                quote = false;
            }
            continue;
        }
        match c {
            '"' => quote = true,
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(s.get(start..i).unwrap_or(""));
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(s.get(start..).unwrap_or(""));
    out
}

/// A field needs a value unless every alternative (`path? | data`) is an optional parameter.
fn field_requires(field: &str) -> bool {
    if field.is_empty() {
        return false;
    }
    let alts: Vec<&str> = if field.contains(" | ") { field.split(" | ").map(str::trim).filter(|s| !s.is_empty()).collect() } else { vec![field] };
    let mut saw = false;
    let mut all_optional = true;
    for alt in alts {
        let Some(optional) = param_optional(alt) else { continue };
        saw = true;
        all_optional &= optional;
    }
    saw && !all_optional
}

/// `Some(true)` when `alt` starts with an optional parameter name, `Some(false)` when required.
fn param_optional(alt: &str) -> Option<bool> {
    let alt = alt.trim();
    let name_end = alt.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(alt.len());
    let name = alt.get(..name_end).unwrap_or("");
    if name.is_empty() || !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let rest = alt.get(name_end..).unwrap_or("").trim_start();
    if rest.starts_with('?') {
        Some(true)
    } else if rest.is_empty() || rest.starts_with(':') {
        Some(false)
    } else {
        None
    }
}

/// Base64 (standard alphabet) for binary payloads in JSON params and results.
pub fn base64_encode(data: &[u8]) -> String {
    craft_mime::base64::STANDARD.encode(data)
}

pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.split_once("base64,").map(|(_, b)| b).unwrap_or(s);
    // Preserve the command transport's admission rules before the shared legacy decoder:
    // padding ends the payload and one trailing symbol cannot encode a byte.
    let (mut symbols_mod_four, mut padded) = (0u8, false);
    for c in s.bytes() {
        match c {
            b'=' => padded = true,
            b'\n' | b'\r' | b' ' => {}
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'+' | b'-' | b'/' | b'_' if !padded => {
                symbols_mod_four = (symbols_mod_four + 1) % 4;
            }
            _ => return None,
        }
    }
    if symbols_mod_four == 1 {
        return None;
    }
    craft_mime::base64_compat::decode(s).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Frozen pre-cutover implementation (Brandon Thomas, with Mex's padding/tail fixes).
    fn previous_base64_decode(s: &str) -> Option<Vec<u8>> {
        let s = s.split_once("base64,").map(|(_, b)| b).unwrap_or(s);
        let mut out = Vec::with_capacity(s.len() / 4 * 3);
        let mut acc = 0u32;
        let mut bits = 0;
        let mut padded = false;
        for c in s.bytes() {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' | b'-' => 62,
                b'/' | b'_' => 63,
                b'=' => {
                    padded = true;
                    continue;
                }
                b'\n' | b'\r' | b' ' => continue,
                _ => return None,
            } as u32;
            // Padding ends the payload; no further data may be decoded.
            if padded {
                return None;
            }
            acc = (acc << 6) | v;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push(((acc >> bits) & 0xff) as u8);
            }
        }
        // A trailing lone Base64 character cannot encode another byte.
        (bits != 6).then_some(out)
    }

    #[test]
    fn shared_decoder_preserves_command_transport_admission() {
        for text in ["", "=", "Zg== \r\n==", "Zg==A", "A", "AAAAA", "AB", "+_8=", "Z=m9v", "Zm9v\t", "Zm9v!", "data:text/plain;base64,Zm9v"] {
            assert_eq!(base64_decode(text), previous_base64_decode(text), "{text:?}");
        }
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/-_= \r\n!\t";
        let mut seed = 0x1234_5678u32;
        for n in 0..50_000 {
            let mut text = String::new();
            for _ in 0..n % 65 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                text.push(char::from(alphabet[(seed as usize) % alphabet.len()]));
            }
            assert_eq!(base64_decode(&text), previous_base64_decode(&text), "{text:?}");
        }
    }

    #[test]
    fn shared_encoder_preserves_rfc4648_and_all_byte_remainders() {
        for (input, expected) in
            [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")]
        {
            assert_eq!(base64_encode(input.as_bytes()), expected);
        }
        // The decoder accepts both alphabets, so pin the standard one explicitly.
        assert_eq!(base64_encode(&[0xfb, 0xff]), "+/8=");
        let all: Vec<u8> = (0..=255).cycle().take(513).collect();
        for len in 0..=all.len() {
            let encoded = base64_encode(&all[..len]);
            assert_eq!(encoded.len(), len.div_ceil(3) * 4);
            assert_eq!(encoded.bytes().rev().take_while(|b| *b == b'=').count(), (3 - len % 3) % 3);
            assert_eq!(base64_decode(&encoded).as_deref(), Some(&all[..len]));
        }
    }

    #[test]
    fn base64_rejects_a_single_character_tail() {
        for (encoded, decoded) in [
            ("", b"".as_slice()),
            ("Zg==", b"f"),
            ("Zg", b"f"),
            ("Zm8=", b"fo"),
            ("Zm8", b"fo"),
            (" Zm9v \r\n", b"foo"),
            ("data:text/plain;base64,Zm9v", b"foo"),
            ("+/8=", &[0xfb, 0xff]),
            ("-_8=", &[0xfb, 0xff]),
        ] {
            assert_eq!(base64_decode(encoded).as_deref(), Some(decoded), "{encoded:?}");
        }
        for encoded in ["A", "AAAAA", "Zm9vZ", " Zm9vZ \r\n", "data:text/plain;base64,Z"] {
            assert!(base64_decode(encoded).is_none(), "{encoded:?}");
        }
    }

    #[test]
    fn base64_rejects_data_after_padding() {
        assert_eq!(base64_decode("Zg== \r\n=="), Some(b"f".to_vec()));
        for encoded in ["Zg==A", "Zg== Zm8=", "Zm8=A", "=Zg", "Zg==\r\nA", "data:text/plain;base64,Zg==A"] {
            assert!(base64_decode(encoded).is_none(), "{encoded:?}");
        }
    }

    #[test]
    fn a_non_integer_colour_transform_is_skipped_not_zeroed() {
        for bad in [serde_json::json!("75000"), serde_json::json!(75000.0), serde_json::json!(0.75), serde_json::json!(3_000_000_000i64)] {
            let c = color_value(&serde_json::json!({"scheme": "accent1", "lumMod": bad})).unwrap();
            assert!(c.mods.is_empty(), "{bad}: {:?}", c.mods);
        }
        let c = color_value(&serde_json::json!({"scheme": "accent1", "lumMod": 75000})).unwrap();
        assert_eq!(c.mods, vec![deckcraft_color::ColorTransform::LumMod(75000)]);
    }

    #[test]
    fn the_palette_skips_a_command_that_needs_a_value() {
        assert!(needs_arguments("{path}"));
        assert!(needs_arguments("{path, format: png|jpeg|pptx, slide?: index}"));
        assert!(needs_arguments("{path? | data: base64, name?, rect?}"));
        assert!(needs_arguments("{rows, cols, rect?}"));
        assert!(needs_arguments("{axis: horizontal|vertical, ids?}"));
        assert!(needs_arguments("{percent}"));
        assert!(!needs_arguments("{}"));
        assert!(needs_arguments("{left?: pt, top?: pt} (at least one key)"));
        assert!(!needs_arguments("{on?: bool}"));
        assert!(!needs_arguments("{theme?: name, size?: [w,h] pt, blank?: bool}"));
        assert!(!needs_arguments("{uid?: one entry, else all}"));
        assert!(!needs_arguments("{locked?: bool (default: toggle), ids?}"));
        assert!(!needs_arguments("{} → [{name, label, category}]"));
        assert!(!needs_arguments("{title?, subject?} → properties"));
        assert!(!needs_arguments("{slides?: [index] | \"1-3,5\", includeHidden?}"));
        let export = command_specs().iter().find(|c| c.id == "file.export").expect("export");
        let save = command_specs().iter().find(|c| c.id == "file.save").expect("save");
        let audio = command_specs().iter().find(|c| c.id == "insert.audio").expect("audio");
        assert!(needs_arguments(export.params));
        assert!(!needs_arguments(save.params));
        assert!(needs_arguments(audio.params));
    }

    #[test]
    fn preset_and_system_colors_keep_their_base() {
        use deckcraft_color::{ColorTransform, Rgba};
        use deckcraft_model::{ColorBase, ColorRef};
        use serde_json::json;
        let preset = color_value(&json!({"preset": "red", "lumMod": 50_000}));
        assert_eq!(preset, Some(ColorRef { base: ColorBase::Preset { name: "red".into() }, mods: vec![ColorTransform::LumMod(50_000)] }));
        let system = color_value(&json!({"system": "windowText", "last": "#123456"}));
        assert_eq!(system, Some(ColorRef { base: ColorBase::System { name: "windowText".into(), last: Rgba::rgb(0x12, 0x34, 0x56) }, mods: vec![] }));
        assert_eq!(color_value(&json!({"system": "windowText"})), None, "a system color needs its last value");
        assert_eq!(color_value(&json!({"preset": "notAColor"})), None);
        assert_eq!(color_value(&json!({"system": "notAColor", "last": "#000000"})), None);
        for name in ["aliceBlue", "darkBlue", "ltSlateGrey"] {
            assert!(color_value(&json!({"preset": name})).is_some(), "{name}");
        }
        assert!(color_value(&json!({"system": "3dDkShadow", "last": "#000000"})).is_some());
        let listed = color_value(&json!({"preset": "red", "mods": [{"op": "inv"}, {"op": "lumOff", "val": 20_000}, {"op": "inv"}]}));
        let mods = vec![ColorTransform::Inv, ColorTransform::LumOff(20_000), ColorTransform::Inv];
        assert_eq!(listed, Some(ColorRef { base: ColorBase::Preset { name: "red".into() }, mods }));
        assert_eq!(color_value(&json!({"preset": "red", "mods": [{"op": "notATransform"}]})), None);
    }

    #[test]
    fn color_mods_lists_follow_keyed_transforms() {
        use deckcraft_color::{ColorTransform, SchemeSlot};
        use deckcraft_model::{ColorBase, ColorRef};
        use serde_json::json;
        let red = ColorRef { base: ColorBase::Preset { name: "red".into() }, mods: vec![] };
        assert_eq!(color_value(&json!({"preset": "red", "mods": []})), Some(red.clone()), "an empty list adds no transforms");
        let two = color_value(&json!({"preset": "red", "mods": [{"op": "lumMod", "val": 75_000}, {"op": "lumOff", "val": 10_000}]}));
        assert_eq!(two, Some(red.with(ColorTransform::LumMod(75_000)).with(ColorTransform::LumOff(10_000))));
        // The keyed `lumMod` comes first, then the list in order.
        let both =
            color_value(&json!({"scheme": "accent2", "lumMod": 75_000, "mods": [{"op": "lumOff", "val": 10_000}, {"op": "lumMod", "val": 50_000}]}));
        let want = ColorRef::scheme(SchemeSlot::Accent2)
            .with(ColorTransform::LumMod(75_000))
            .with(ColorTransform::LumOff(10_000))
            .with(ColorTransform::LumMod(50_000));
        assert_eq!(both, Some(want));
        // An unknown op anywhere in the list, or a `mods` value that is not a list, makes the color invalid.
        assert_eq!(color_value(&json!({"scheme": "accent2", "lumMod": 75_000, "mods": [{"op": "lumOff", "val": 10_000}, {"op": "sparkle"}]})), None);
        assert_eq!(color_value(&json!({"preset": "red", "mods": {"op": "inv"}})), None);
    }

    #[test]
    fn color_mods_lists_longer_than_the_cap_are_invalid() {
        use deckcraft_color::ColorTransform;
        use serde_json::json;
        let at_cap = color_value(&json!({"preset": "red", "mods": vec![json!({"op": "inv"}); MAX_COLOR_MODS]}));
        assert_eq!(at_cap.map(|c| c.mods), Some(vec![ColorTransform::Inv; MAX_COLOR_MODS]));
        assert_eq!(color_value(&json!({"preset": "red", "mods": vec![json!({"op": "inv"}); MAX_COLOR_MODS + 1]})), None);
    }
}
