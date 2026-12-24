//! Spell checking with Hunspell-format dictionaries (`xx_YY.aff` + `xx_YY.dic`).
//!
//! A subset of Hunspell: `SET` (UTF-8 and ISO-8859-1), `FLAG` (default, `long`, `num`, `UTF-8`),
//! `AF` flag aliases, `PFX`/`SFX` with strip, conditions and cross products, continuation flags on affixes (one
//! level: a suffix that allows a further suffix), `NEEDAFFIX`, `FORBIDDENWORD`, `NOSUGGEST`,
//! `KEEPCASE`, `TRY`, `REP` and `WORDCHARS`. Compounding, `ICONV`/`OCONV` and morphology are not
//! read; words they would accept are reported as misspelt.
//!
//! No dictionary ships with DeckCraft. They are looked up in the folders the system's own spell
//! checkers use (and `DECKCRAFT_DICTIONARIES`), so whatever the user installed is used.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

type Flag = u32;

#[derive(Clone, Copy, Debug, PartialEq)]
enum FlagMode {
    Char,
    Long,
    Num,
}

/// Where a part sits in a compound.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pos {
    First,
    Middle,
    Last,
}

#[derive(Clone, Debug)]
enum Cond {
    Any,
    Is(char),
    In(Vec<char>, bool),
}

impl Cond {
    fn matches(&self, c: char) -> bool {
        match self {
            Cond::Any => true,
            Cond::Is(x) => *x == c,
            Cond::In(set, neg) => set.contains(&c) != *neg,
        }
    }
}

fn parse_cond(s: &str) -> Vec<Cond> {
    let mut out = vec![];
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '.' => out.push(Cond::Any),
            '[' => {
                let mut set = vec![];
                let mut neg = false;
                for (i, d) in it.by_ref().enumerate() {
                    if d == ']' {
                        break;
                    }
                    if i == 0 && d == '^' {
                        neg = true;
                    } else {
                        set.push(d);
                    }
                }
                out.push(Cond::In(set, neg));
            }
            c => out.push(Cond::Is(c)),
        }
    }
    out
}

#[derive(Clone, Debug)]
struct Affix {
    flag: Flag,
    cross: bool,
    strip: String,
    add: String,
    cond: Vec<Cond>,
    cont: Vec<Flag>,
}

impl Affix {
    /// Prefix: does `root` start with the condition? Suffix: does it end with it?
    fn cond_ok(&self, root: &[char], prefix: bool) -> bool {
        if self.cond.len() > root.len() {
            return false;
        }
        if prefix {
            self.cond.iter().zip(root).all(|(c, r)| c.matches(*r))
        } else {
            self.cond.iter().rev().zip(root.iter().rev()).all(|(c, r)| c.matches(*r))
        }
    }
}

/// A loaded dictionary.
#[derive(Debug, Default)]
pub struct Dictionary {
    words: HashMap<String, Vec<Vec<Flag>>>,
    pfx: Vec<Affix>,
    sfx: Vec<Affix>,
    try_chars: Vec<char>,
    rep: Vec<(String, String)>,
    word_chars: Vec<char>,
    forbidden: Option<Flag>,
    need_affix: Option<Flag>,
    no_suggest: Option<Flag>,
    keep_case: Option<Flag>,
    only_in_compound: Option<Flag>,
    compound: Option<Flag>,
    compound_begin: Option<Flag>,
    compound_middle: Option<Flag>,
    compound_end: Option<Flag>,
    /// `COMPOUNDPERMITFLAG`: an affix carrying it may sit inside a compound, not only at its ends.
    compound_permit: Option<Flag>,
    compound_min: usize,
    compound_max: usize,
}

fn decode(bytes: &[u8], latin1: bool) -> String {
    if latin1 { bytes.iter().map(|b| char::from(*b)).collect() } else { String::from_utf8_lossy(bytes).into_owned() }
}

fn parse_flags(s: &str, mode: FlagMode) -> Vec<Flag> {
    match mode {
        FlagMode::Char => s.chars().map(|c| c as u32).collect(),
        FlagMode::Long => {
            let c: Vec<char> = s.chars().collect();
            c.chunks(2).map(|p| p.iter().fold(0u32, |a, c| a.wrapping_mul(0x11_0000).wrapping_add(*c as u32))).collect()
        }
        FlagMode::Num => s.split(',').filter_map(|n| n.trim().parse().ok()).collect(),
    }
}

impl Dictionary {
    /// Parse a dictionary from the bytes of its `.aff` and `.dic` files.
    pub fn parse(aff: &[u8], dic: &[u8]) -> Dictionary {
        // A byte order mark would hide the first line's keyword or the word count.
        let bom = [0xef, 0xbb, 0xbf];
        let aff = aff.strip_prefix(&bom).unwrap_or(aff);
        let dic = dic.strip_prefix(&bom).unwrap_or(dic);
        let head = String::from_utf8_lossy(aff);
        let latin1 = head.lines().any(|l| {
            let mut w = l.split_whitespace();
            w.next() == Some("SET") && w.next().is_some_and(|e| e.to_ascii_uppercase().replace('-', "").starts_with("ISO8859"))
        });
        // Flag fields are read byte by byte unless the file says `FLAG UTF-8` (hu_HU is `SET UTF-8`
        // with single bytes above 127 as flags), so both files are kept as one char per byte and
        // only the text fields are decoded.
        let raw = |b: &[u8]| -> String { b.iter().map(|b| char::from(*b)).collect() };
        let text = |s: &str| decode(&s.chars().map(|c| c as u8).collect::<Vec<u8>>(), latin1);
        let aff = raw(aff);
        let flag_type = aff.lines().find_map(|l| {
            let mut w = l.split_ascii_whitespace();
            (w.next() == Some("FLAG")).then(|| w.next().unwrap_or(""))
        });
        let mode = match flag_type {
            Some("long") => FlagMode::Long,
            Some("num") => FlagMode::Num,
            _ => FlagMode::Char,
        };
        let utf8_flags = flag_type == Some("UTF-8");
        // UTF-8 flags are UTF-8 whatever `SET` says about the words.
        let utf8 = |s: &str| String::from_utf8_lossy(&s.chars().map(|c| c as u8).collect::<Vec<u8>>()).into_owned();
        let parse_flags = |s: &str| if utf8_flags { parse_flags(&utf8(s), mode) } else { parse_flags(s, mode) };
        let one_flag = |s: &str| parse_flags(s).first().copied();
        let mut d = Dictionary { compound_min: 3, ..Dictionary::default() };
        // `#` may be a flag, so only a whole line or a field that no record expects is a comment.
        let mut lines = aff.lines().filter(|l| !l.trim_ascii_start().starts_with('#'));
        // `AF` flag aliases: with them, a flag field in the .dic and after an affix's `/` is the
        // 1-based number of an alias line instead of the flags themselves (hu_HU uses them).
        // Read first, as Hunspell does, so a rule above the table resolves its numbers too.
        let mut aliases: Vec<Vec<Flag>> = Vec::new();
        let mut table = lines.clone();
        let count = table.find_map(|l| {
            let mut w = l.split_ascii_whitespace();
            if w.next() != Some("AF") {
                return None;
            }
            w.next()?.parse::<usize>().ok()
        });
        for _ in 0..count.unwrap_or(0) {
            let Some(line) = table.next() else { break };
            let r: Vec<&str> = line.split_ascii_whitespace().collect();
            aliases.push(match r.as_slice() {
                ["AF", f, ..] => parse_flags(f),
                _ => vec![],
            });
        }
        // A field that is no alias number then has no flags (not the flags it spells), as in Hunspell.
        let flags = |s: &str, aliases: &[Vec<Flag>]| {
            if aliases.is_empty() {
                return parse_flags(s);
            }
            s.parse::<usize>().ok().and_then(|n| aliases.get(n.checked_sub(1)?).cloned()).unwrap_or_default()
        };
        while let Some(l) = lines.next() {
            let w: Vec<&str> = l.split_ascii_whitespace().collect();
            match w.as_slice() {
                ["TRY", s, ..] => d.try_chars = text(s).chars().collect(),
                ["WORDCHARS", s, ..] => d.word_chars = text(s).chars().collect(),
                ["FORBIDDENWORD", f, ..] => d.forbidden = one_flag(f),
                ["NEEDAFFIX", f, ..] | ["PSEUDOROOT", f, ..] => d.need_affix = one_flag(f),
                ["NOSUGGEST", f, ..] => d.no_suggest = one_flag(f),
                ["KEEPCASE", f, ..] => d.keep_case = one_flag(f),
                ["ONLYINCOMPOUND", f, ..] => d.only_in_compound = one_flag(f),
                ["COMPOUNDFLAG", f, ..] => d.compound = one_flag(f),
                ["COMPOUNDBEGIN", f, ..] => d.compound_begin = one_flag(f),
                ["COMPOUNDMIDDLE", f, ..] => d.compound_middle = one_flag(f),
                ["COMPOUNDEND", f, ..] | ["COMPOUNDLAST", f, ..] => d.compound_end = one_flag(f),
                ["COMPOUNDPERMITFLAG", f, ..] => d.compound_permit = one_flag(f),
                ["COMPOUNDMIN", n, ..] => d.compound_min = n.parse::<usize>().unwrap_or(3).max(1),
                ["COMPOUNDWORDMAX", n, ..] => d.compound_max = n.parse().unwrap_or(0),
                ["REP", n, ..] => {
                    for _ in 0..n.parse::<usize>().unwrap_or(0) {
                        // The count is the file's claim: stop when the records run out.
                        let Some(line) = lines.next() else { break };
                        let r: Vec<&str> = line.split_ascii_whitespace().collect();
                        if let [_, a, b, ..] = r.as_slice() {
                            d.rep.push((text(a).replace('_', " "), text(b).replace('_', " ")));
                        }
                    }
                }
                [kind @ ("PFX" | "SFX"), flag, cross, n, ..] if n.parse::<usize>().is_ok() => {
                    let prefix = *kind == "PFX";
                    let Some(flag) = one_flag(flag) else { continue };
                    let cross = cross.eq_ignore_ascii_case("y");
                    for _ in 0..n.parse::<usize>().unwrap_or(0) {
                        let Some(line) = lines.next() else { break };
                        let r: Vec<&str> = line.split_ascii_whitespace().collect();
                        let [_, _, strip, add, rest @ ..] = r.as_slice() else { continue };
                        let (add, cont) = match add.split_once('/') {
                            Some((a, c)) => (a, flags(c, &aliases)),
                            None => (*add, vec![]),
                        };
                        let a = Affix {
                            flag,
                            cross,
                            strip: if *strip == "0" { String::new() } else { text(strip) },
                            add: if add == "0" { String::new() } else { text(add) },
                            cond: parse_cond(&text(rest.first().unwrap_or(&"."))),
                            cont,
                        };
                        if prefix { d.pfx.push(a) } else { d.sfx.push(a) }
                    }
                }
                _ => {}
            }
        }
        let dic = raw(dic);
        for (i, l) in dic.lines().enumerate() {
            if i == 0 && l.trim_ascii().parse::<usize>().is_ok() {
                continue;
            }
            let entry = l.split(['\t']).next().unwrap_or("").trim_ascii_end();
            // Morphological fields follow a space (`word/flags po:noun`).
            let entry = entry.split(' ').next().unwrap_or("");
            if entry.is_empty() {
                continue;
            }
            let (word, flags) = match entry.split_once('/') {
                Some((w, f)) if !w.is_empty() => (w, flags(f, &aliases)),
                _ => (entry, vec![]),
            };
            d.words.entry(text(word)).or_default().push(flags);
        }
        d
    }

    /// Add `word` (no flags), as a user's own dictionary entry.
    pub fn add_word(&mut self, word: &str) {
        self.words.entry(word.to_string()).or_default().push(vec![]);
    }

    fn has(&self, flags: &[Flag], f: Option<Flag>) -> bool {
        f.is_some_and(|f| flags.contains(&f))
    }

    /// `word` as a root carrying all of `need` (and not forbidden).
    fn root(&self, word: &str, need: &[Flag], affixed: bool) -> bool {
        self.words.get(word).is_some_and(|hs| {
            hs.iter().any(|f| {
                !self.has(f, self.forbidden)
                    && (affixed || !self.has(f, self.need_affix))
                    && !self.has(f, self.only_in_compound)
                    && need.iter().all(|n| f.contains(n))
            })
        })
    }

    fn forbidden_word(&self, word: &str) -> bool {
        self.words.get(word).is_some_and(|hs| hs.iter().any(|f| self.has(f, self.forbidden)))
    }

    /// An affix that may only be used inside a compound (`ONLYINCOMPOUND` among its continuation
    /// flags): frami's zero suffixes that turn `Vor` into a compound's first part don't make `Vor`
    /// a word of its own (#2145).
    fn only_in_compound_affix(&self, a: &Affix) -> bool {
        self.only_in_compound.is_some_and(|o| a.cont.contains(&o))
    }

    /// An affix that needs a further affix (`NEEDAFFIX` among its continuation flags): it can't be
    /// the last affix of a word or of a compound part.
    fn needs_another_affix(&self, a: &Affix) -> bool {
        self.need_affix.is_some_and(|n| a.cont.contains(&n))
    }

    /// Strip suffixes from `w` (one, or two through continuation flags); `extra` flags must also be
    /// on the root, `cross` means the suffix must allow a prefix. `completed`: a prefix that needs
    /// nothing more is already on the word, so a suffix that needs another affix has it
    /// (`work/US` with `SFX S 0 s/N` makes `unworks`, not `works`).
    fn suffixed(&self, w: &[char], extra: &[Flag], cross: bool, completed: bool) -> bool {
        for s in &self.sfx {
            if (cross && !s.cross) || self.only_in_compound_affix(s) || (self.needs_another_affix(s) && !completed) {
                continue;
            }
            let Some(stem) = strip_end(w, &s.add, &s.strip) else { continue };
            if !s.cond_ok(&stem, false) {
                continue;
            }
            let root: String = stem.iter().collect();
            let mut need = extra.to_vec();
            need.push(s.flag);
            if self.root(&root, &need, true) {
                return true;
            }
            // A second suffix whose continuation allows this one (`walk/A` + `ing/B`…).
            for s2 in &self.sfx {
                if !s.cont.is_empty() || !s2.cont.contains(&s.flag) || self.only_in_compound_affix(s2) {
                    continue;
                }
                let Some(stem2) = strip_end(&stem, &s2.add, &s2.strip) else { continue };
                if s2.cond_ok(&stem2, false) {
                    let mut need = extra.to_vec();
                    need.push(s2.flag);
                    if self.root(&stem2.iter().collect::<String>(), &need, true) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// A root carrying `flag`, or a root with one affix, as a compound part at `pos`.
    fn compound_part(&self, part: &[char], flag: Flag, pos: Pos) -> bool {
        let word: String = part.iter().collect();
        let ok = self.words.get(&word).is_some_and(|hs| hs.iter().any(|f| !self.has(f, self.forbidden) && f.contains(&flag)));
        ok || self.affixed_compound_part(part, flag, pos)
    }

    /// A compound part made of a root and one affix, as Hunspell reads them: a suffix ends the last
    /// part and a prefix starts the first; anywhere else the affix needs `COMPOUNDPERMITFLAG`.
    /// An affix that carries `NEEDAFFIX` needs a second one and doesn't count. A suffix found
    /// through the plain compound flag whose continuation flags carry `COMPOUNDEND` may only be on
    /// the last part. The compound `flag`
    /// may be on the root or among the affix's continuation flags. German frami gives many first
    /// parts their flag that way: `Vor/hij` with `SFX j 0 0/xoc` begins `Vorschlag` (#2145).
    fn affixed_compound_part(&self, w: &[char], flag: Flag, pos: Pos) -> bool {
        let permit = |a: &Affix| self.compound_permit.is_some_and(|p| a.cont.contains(&p));
        // An affix that itself needs another (`NEEDAFFIX` among its continuation flags) doesn't
        // finish a part on its own.
        let fits = |a: &Affix, stem: &[char], suffix: bool| {
            !self.needs_another_affix(a)
                // Only the last part may take a suffix found through the plain compound flag whose
                // continuation flags carry the compound end flag; the begin, middle and prefix
                // lookups don't check it, as in Hunspell.
                && (pos == Pos::Last || !suffix || Some(flag) != self.compound || !self.compound_end.is_some_and(|e| a.cont.contains(&e)))
                && self.words.get(&stem.iter().collect::<String>()).is_some_and(|hs| {
                    hs.iter().any(|f| !self.has(f, self.forbidden) && f.contains(&a.flag) && (f.contains(&flag) || a.cont.contains(&flag)))
                })
        };
        let suffixed = self
            .sfx
            .iter()
            // At the end of a compound, Hunspell refuses a suffix that adds letters and may only be
            // used inside compounds; a zero-length one is accepted.
            .filter(|s| if pos == Pos::Last { s.add.is_empty() || !self.only_in_compound_affix(s) } else { permit(s) })
            .any(|s| strip_end(w, &s.add, &s.strip).is_some_and(|stem| s.cond_ok(&stem, false) && fits(s, &stem, true)));
        suffixed
            || self
                .pfx
                .iter()
                .filter(|p| pos == Pos::First || permit(p))
                .any(|p| strip_start(w, &p.add, &p.strip).is_some_and(|stem| p.cond_ok(&stem, true) && fits(p, &stem, false)))
    }

    /// `w` made of dictionary parts allowed in compounds (`COMPOUNDFLAG`, or the begin, middle and
    /// end flags), each at least `COMPOUNDMIN` characters long.
    fn compounded(&self, w: &[char], index: usize, failed: &mut HashSet<(usize, usize)>) -> bool {
        // `w` is always a tail of the checked word, so its length names it: a (tail, part index)
        // that failed once fails again however the earlier parts were split.
        if failed.contains(&(w.len(), index)) {
            return false;
        }
        if self.compound.is_none() && self.compound_end.is_none() {
            return false;
        }
        let min = self.compound_min.max(1);
        if index >= 8 || (self.compound_max > 0 && index + 1 >= self.compound_max) || w.len() < 2 * min {
            return false;
        }
        let role = if index == 0 { self.compound_begin } else { self.compound_middle };
        for i in min..=w.len() - min {
            let (head, rest) = w.split_at(i);
            let pos = if index == 0 { Pos::First } else { Pos::Middle };
            let head_ok = [self.compound, role].into_iter().flatten().any(|f| self.compound_part(head, f, pos));
            if !head_ok {
                continue;
            }
            if [self.compound, self.compound_end].into_iter().flatten().any(|f| self.compound_part(rest, f, Pos::Last)) {
                return true;
            }
            if self.compounded(rest, index + 1, failed) {
                return true;
            }
        }
        failed.insert((w.len(), index));
        false
    }

    fn check_exact(&self, word: &str) -> bool {
        if self.forbidden_word(word) {
            return false;
        }
        if self.root(word, &[], false) {
            return true;
        }
        let w: Vec<char> = word.chars().collect();
        if self.suffixed(&w, &[], false, false) {
            return true;
        }
        for p in &self.pfx {
            if self.only_in_compound_affix(p) {
                continue;
            }
            let Some(stem) = strip_start(&w, &p.add, &p.strip) else { continue };
            if !p.cond_ok(&stem, true) {
                continue;
            }
            if !self.needs_another_affix(p) && self.root(&stem.iter().collect::<String>(), &[p.flag], true) {
                return true;
            }
            if p.cross && self.suffixed(&stem, &[p.flag], true, !self.needs_another_affix(p)) {
                return true;
            }
        }
        self.compounded(&w, 0, &mut HashSet::new())
    }

    /// Whether `w` is entered with a `KEEPCASE` flag, so its other case forms do not pass.
    fn keep_case(&self, w: &str) -> bool {
        self.words.get(w).is_some_and(|hs| hs.iter().any(|f| self.has(f, self.keep_case)))
    }

    /// Is `word` spelt correctly? Capitalised and upper-case forms of a lower-case word pass.
    /// Words longer than 100 characters are not checked (they pass).
    pub fn check(&self, word: &str) -> bool {
        // Compound splitting tries every split point, so checking costs O(n²) in the word's
        // length: a 100,000-character "word" took seconds per check under a compounding
        // dictionary, on every edit (#1175).
        if word.chars().nth(MAX_CHECK_CHARS).is_some() {
            return true;
        }
        if word.contains('\u{2019}') {
            return self.check(&word.replace('\u{2019}', "'"));
        }
        if word.is_empty() || word.chars().all(|c| !c.is_alphabetic()) {
            return true;
        }
        if self.check_exact(word) {
            return true;
        }
        let lower = word.to_lowercase();
        let (cap_only, upper_tail) = case_forms(word);
        if (cap_only || upper_tail) && !self.keep_case(&lower) && self.check_exact(&lower) {
            return true;
        }
        if upper_tail && !cap_only {
            let cap = capitalise(&lower);
            if !self.keep_case(&cap) && self.check_exact(&cap) {
                return true;
            }
        }
        // A trailing full stop on an abbreviation (`etc.`) is part of the word in some dictionaries.
        false
    }

    /// Is `word` right where a hyphen follows it and stands for the rest of a compound
    /// (`Arbeits-` in "Arbeits- und Sozialministerium")? A word that checks on its own is; so is
    /// one the dictionary only lets begin a compound, such as a first part with its linking `s`
    /// that is not a word by itself (#2546). Capitalised and upper-case forms pass as in
    /// [`Dictionary::check`].
    pub fn check_before_hyphen(&self, word: &str) -> bool {
        if self.check(word) {
            return true;
        }
        let word = word.replace('\u{2019}', "'");
        let first_part = |w: &str| {
            let chars: Vec<char> = w.chars().collect();
            chars.len() >= self.compound_min.max(1)
                && !self.forbidden_word(w)
                && [self.compound, self.compound_begin].into_iter().flatten().any(|f| self.compound_part(&chars, f, Pos::First))
        };
        // Case forms pass the same way as in `check`: the lowercase form only for a capitalised
        // or all-caps word, the capitalised form only for an all-caps one, and neither past a
        // KEEPCASE entry (#2765).
        let lower = word.to_lowercase();
        let (cap_only, upper_tail) = case_forms(&word);
        first_part(&word)
            || ((cap_only || upper_tail) && !self.keep_case(&lower) && first_part(&lower))
            || (upper_tail && !cap_only && !self.keep_case(&capitalise(&lower)) && first_part(&capitalise(&lower)))
    }

    fn suggestible(&self, w: &str) -> bool {
        self.check(w) && !self.words.get(w).is_some_and(|hs| hs.iter().all(|f| self.has(f, self.no_suggest) && !f.is_empty()))
    }

    /// Up to `n` corrections for a misspelt `word`, best first.
    pub fn suggest(&self, word: &str, n: usize) -> Vec<String> {
        // Edit-distance candidates grow with the word: nothing is suggested for a run-on token.
        if word.chars().count() > MAX_SUGGEST_CHARS {
            return vec![];
        }
        let cap = word.chars().next().is_some_and(char::is_uppercase);
        let upper = word.chars().count() > 1 && word.chars().any(char::is_uppercase) && !word.chars().any(char::is_lowercase);
        let lower = if upper || (cap && word.chars().skip(1).all(|c| !c.is_uppercase())) { word.to_lowercase() } else { word.to_string() };
        let w: Vec<char> = lower.chars().collect();
        let mut out: Vec<String> = vec![];
        let mut seen = HashSet::new();
        let mut push = |s: String, out: &mut Vec<String>| {
            if s == lower {
                return;
            }
            // Checked in capitals, so a KEEPCASE entry ("NASA") is offered for an all-caps word.
            let s = if upper { s.to_uppercase() } else { s };
            if seen.insert(s.to_lowercase()) && s.split(' ').all(|p| self.suggestible(p)) {
                out.push(s);
            }
        };
        for (a, b) in &self.rep {
            let mut from = 0;
            while let Some(i) = lower.get(from..).and_then(|t| t.find(a.as_str())) {
                let at = from + i;
                push(format!("{}{}{}", &lower[..at], b, &lower[at + a.len()..]), &mut out);
                from = at + a.len().max(1);
            }
        }
        let try_chars: Vec<char> = if self.try_chars.is_empty() { "esianrtolcdugmphbyfvkwzxjq".chars().collect() } else { self.try_chars.clone() };
        let s = |v: &[char]| v.iter().collect::<String>();
        for i in 0..w.len().saturating_sub(1) {
            let mut v = w.clone();
            v.swap(i, i + 1);
            push(s(&v), &mut out);
        }
        for i in 0..w.len() {
            let mut v = w.clone();
            v.remove(i);
            push(s(&v), &mut out);
        }
        for i in 0..w.len() {
            for c in &try_chars {
                if *c != w[i] {
                    let mut v = w.clone();
                    v[i] = *c;
                    push(s(&v), &mut out);
                }
            }
        }
        for i in 0..=w.len() {
            for c in &try_chars {
                let mut v = w.clone();
                v.insert(i, *c);
                push(s(&v), &mut out);
            }
        }
        for i in 1..w.len() {
            push(format!("{} {}", s(&w[..i]), s(&w[i..])), &mut out);
        }
        out.truncate(n);
        if cap && !upper {
            out = out.into_iter().map(|x| capitalise(&x)).collect();
        }
        out
    }

    /// Characters that belong inside words besides letters and digits (the `WORDCHARS` list).
    pub fn word_chars(&self) -> &[char] {
        &self.word_chars
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The case forms of `word` that [`Dictionary::check`] accepts for a differently-cased entry:
/// `(capitalised only, no lowercase after the first letter)`.
fn case_forms(word: &str) -> (bool, bool) {
    let upper_tail = word.chars().skip(1).all(|c| !c.is_lowercase());
    let cap_only = word.chars().next().is_some_and(char::is_uppercase) && word.chars().skip(1).all(|c| !c.is_uppercase());
    (cap_only, upper_tail)
}

fn strip_end(w: &[char], add: &str, strip: &str) -> Option<Vec<char>> {
    let add: Vec<char> = add.chars().collect();
    if w.len() <= add.len() && strip.is_empty() || !w.ends_with(&add) {
        return None;
    }
    let mut v = w.get(..w.len() - add.len())?.to_vec();
    v.extend(strip.chars());
    (!v.is_empty()).then_some(v)
}

fn strip_start(w: &[char], add: &str, strip: &str) -> Option<Vec<char>> {
    let add: Vec<char> = add.chars().collect();
    if w.len() <= add.len() && strip.is_empty() || !w.starts_with(&add) {
        return None;
    }
    let mut v: Vec<char> = strip.chars().collect();
    v.extend_from_slice(w.get(add.len()..)?);
    (!v.is_empty()).then_some(v)
}

/// The folders searched for dictionaries, in order.
pub fn search_dirs() -> Vec<PathBuf> {
    let mut out = vec![];
    if let Some(v) = std::env::var_os("DECKCRAFT_DICTIONARIES") {
        out.extend(std::env::split_paths(&v));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        out.extend(home.iter().map(|h| h.join("Library/Application Support/DeckCraft/Dictionaries")));
        out.extend(home.iter().map(|h| h.join("Library/Spelling")));
        out.push("/Library/Spelling".into());
    } else if cfg!(target_os = "windows") {
        out.extend(std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("DeckCraft").join("Dictionaries")));
    } else {
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home.as_ref().map(|h| h.join(".local/share")));
        out.extend(data.iter().map(|d| d.join("deckcraft/dictionaries")));
        out.extend(data.iter().map(|d| d.join("hunspell")));
        for d in ["/usr/share/hunspell", "/usr/share/myspell", "/usr/share/myspell/dicts", "/usr/local/share/hunspell", "/app/share/hunspell"] {
            out.push(d.into());
        }
    }
    out
}

/// `en-US` → `en_US`; the language alone (`en`) as a fallback.
fn names(lang: &str) -> (String, String) {
    let full = lang.replace('-', "_");
    let base = full.split('_').next().unwrap_or("").to_lowercase();
    (full, base)
}

/// A language tag as dictionaries are named: 1–16 ASCII letters, digits, `-` or `_`.
fn valid_lang(lang: &str) -> bool {
    (1..=16).contains(&lang.len()) && lang.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The script a language tag or a dictionary's name states, lowercased: a script subtag
/// (`sr-Latn`, `sr_Latn_RS`) or a `@latin`/`@cyrillic` modifier (Fedora's `sr_RS@latin`). Only
/// the scripts a dictionary is chosen by are read (Latin and Cyrillic), so another part of a name
/// (a variant such as `de-1996`, a suffix such as `en_US-wiki`) is never taken for one.
fn named_script(name: &str) -> Option<String> {
    name.split(['-', '_', '@']).skip(1).find_map(|p| match p.to_ascii_lowercase().as_str() {
        "latn" | "latin" => Some("latn".to_string()),
        "cyrl" | "cyrillic" => Some("cyrl".to_string()),
        _ => None,
    })
}

/// The script of a language written in more than one, when a tag or a dictionary's name doesn't
/// state it: Serbian is Cyrillic (`sr-RS`, and LibreOffice's and Hunspell's `sr` dictionary), its
/// Latin dictionary says so (`sr-Latn`, `sr_Latn_RS`, `sr_RS@latin`).
fn default_script(base: &str) -> Option<&'static str> {
    match base {
        "sr" => Some("cyrl"),
        _ => None,
    }
}

/// Another language code a language's dictionaries are filed under, and their script: Serbian
/// Latin dictionaries are often Serbo-Croatian ones (Hunspell's `sh_RS`, `sh_YU`).
fn alias(base: &str) -> Option<(&'static str, &'static str)> {
    match base {
        "sr" => Some(("sh", "latn")),
        _ => None,
    }
}

/// The language code a dictionary is named for (`sr_Latn_RS`, `sr-Latn` → `sr`), lowercased.
fn stem_language(stem: &str) -> String {
    stem.split(['-', '_', '@']).next().unwrap_or("").to_ascii_lowercase()
}

/// Is the dictionary named `stem` for text in the script of `lang` (language `base`)? A Cyrillic
/// dictionary would flag every word of Latin text, and the other way round. The run's language tag
/// decides, not the letters of the text. When either side's script is unknown, any dictionary of
/// the language fits, as before.
fn same_script(lang: &str, stem: &str, base: &str) -> bool {
    let default = || default_script(base).map(str::to_string);
    let aliased = alias(base).filter(|(code, _)| stem_language(stem) == *code).map(|(_, script)| script.to_string());
    match (named_script(lang).or_else(default), named_script(stem).or(aliased).or_else(default)) {
        (Some(want), Some(have)) => want == have,
        _ => true,
    }
}

/// The `.aff`/`.dic` pair for `lang` in `dirs`: the exact locale first, then any of its language
/// (or the language its dictionaries are also filed under, [`alias`]) in the same script.
pub fn find_in(dirs: &[PathBuf], lang: &str) -> Option<(PathBuf, PathBuf)> {
    // A language tag names a file in the dictionary folders and nothing else: no `..`, no separators.
    if !valid_lang(lang) {
        return None;
    }
    let (full, base) = names(lang);
    let pair = |d: &Path, stem: &str| {
        let (a, b) = (d.join(format!("{stem}.aff")), d.join(format!("{stem}.dic")));
        (a.is_file() && b.is_file()).then_some((a, b))
    };
    for d in dirs {
        if let Some(p) = pair(d, &full).or_else(|| pair(d, lang)) {
            return Some(p);
        }
    }
    // The language's own dictionaries first, in every folder; then those filed under its alias
    // (a Serbian Latin dictionary before a Serbo-Croatian one).
    let codes = std::iter::once(base.as_str()).chain(alias(&base).map(|(code, _)| code));
    for code in codes {
        for d in dirs {
            if same_script(lang, code, &base)
                && let Some(p) = pair(d, code)
            {
                return Some(p);
            }
            let Ok(rd) = std::fs::read_dir(d) else { continue };
            // `sr_Latn_RS`, LibreOffice's `sr-Latn` and Fedora's `sr_RS@latin` all name a Serbian
            // dictionary.
            let mut stems: Vec<String> = rd
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter_map(|n| n.strip_suffix(".aff").map(str::to_string))
                .filter(|n| stem_language(n) == code && !n.eq_ignore_ascii_case(code))
                .filter(|n| same_script(lang, n, &base))
                .collect();
            stems.sort();
            if let Some(p) = stems.iter().find_map(|s| pair(d, s)) {
                return Some(p);
            }
        }
    }
    None
}

/// Longest word `Dictionary::suggest` generates corrections for.
const MAX_SUGGEST_CHARS: usize = 64;

/// Longest word `Dictionary::check` checks, as Hunspell's word length limit.
const MAX_CHECK_CHARS: usize = 100;

type Cache = Mutex<HashMap<String, Option<Arc<Dictionary>>>>;

fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Language strings remembered by [`dictionary`]; a string past it is resolved again on each call.
const MAX_CACHED_LANGS: usize = 256;

/// Parsed dictionaries by their affix file, so aliases of one language share it.
fn by_files() -> &'static Mutex<HashMap<PathBuf, Arc<Dictionary>>> {
    static M: OnceLock<Mutex<HashMap<PathBuf, Arc<Dictionary>>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

/// The dictionary for `lang` (a BCP-47 tag such as `en-US`), loaded once per process.
pub fn dictionary(lang: &str) -> Option<Arc<Dictionary>> {
    let cache = cache();
    let key = lang.to_string();
    if let Ok(c) = cache.lock()
        && let Some(d) = c.get(&key)
    {
        return d.clone();
    }
    let loaded = find_in(&search_dirs(), lang).and_then(|(a, d)| {
        // Tags that resolve to the same files share one parsed dictionary.
        if let Ok(m) = by_files().lock()
            && let Some(dict) = m.get(&a)
        {
            return Some(dict.clone());
        }
        let (bytes_a, bytes_d) = (std::fs::read(&a).ok()?, std::fs::read(d).ok()?);
        let dict = Arc::new(Dictionary::parse(&bytes_a, &bytes_d));
        // A concurrent loader of the same files may have inserted first: share its copy.
        if let Ok(mut m) = by_files().lock() {
            return Some(m.entry(a).or_insert(dict).clone());
        }
        Some(dict)
    });
    if let Ok(mut c) = cache.lock()
        && c.len() < MAX_CACHED_LANGS
    {
        c.insert(key, loaded.clone());
    }
    loaded
}

/// Where Add to Dictionary keeps words: `user.dic` in DeckCraft's own dictionaries folder, one
/// word per line (the Hunspell `.dic` format without a count).
pub fn user_dictionary_path() -> Option<PathBuf> {
    if let Ok(p) = user_override().lock()
        && let Some(p) = p.clone()
    {
        return Some(p);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let dir = if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Application Support/DeckCraft/Dictionaries"))
    } else if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("DeckCraft").join("Dictionaries"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| home.map(|h| h.join(".local/share")))
            .map(|d| d.join("deckcraft/dictionaries"))
    };
    dir.map(|d| d.join("user.dic"))
}

fn user_override() -> &'static Mutex<Option<PathBuf>> {
    static P: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

struct UserWords {
    words: Option<HashSet<String>>,
    generation: u64,
}

fn user_state() -> &'static Mutex<UserWords> {
    static U: OnceLock<Mutex<UserWords>> = OnceLock::new();
    U.get_or_init(|| Mutex::new(UserWords { words: None, generation: 0 }))
}

/// Keep the user dictionary at `path` instead (tests, or a portable install).
pub fn set_user_dictionary_path(path: PathBuf) {
    if let Ok(mut p) = user_override().lock() {
        *p = Some(path);
    }
    if let Ok(mut u) = user_state().lock() {
        u.words = None;
        u.generation += 1;
    }
}

/// Bumped whenever the user dictionary changes, so cached results can be dropped.
pub fn user_generation() -> u64 {
    user_state().lock().map(|u| u.generation).unwrap_or(0)
}

fn with_user<T>(f: impl FnOnce(&HashSet<String>) -> T) -> Option<T> {
    let mut u = user_state().lock().ok()?;
    if u.words.is_none() {
        let text = user_dictionary_path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        u.words = Some(text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_string).collect());
    }
    u.words.as_ref().map(f)
}

/// Add `word` to the user dictionary file (and to checks from now on).
pub fn add_user_word(word: &str) -> std::io::Result<()> {
    use std::io::Write;
    let word = word.trim();
    if word.is_empty() || word.contains(['\n', '\r']) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a word"));
    }
    if with_user(|u| u.contains(word)).unwrap_or(false) {
        return Ok(());
    }
    let path = user_dictionary_path().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no folder for the user dictionary"))?;
    // A confined automation client may write only inside its write roots, this file included.
    crate::file_access::check_write_path(&path).map_err(|e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e))?;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(f, "{word}")?;
    if let Ok(mut u) = user_state().lock() {
        if let Some(w) = u.words.as_mut() {
            w.insert(word.to_string());
        }
        u.generation += 1;
    }
    Ok(())
}

/// Is `word` right: in the user dictionary (as written, or lower-case), else by `d`.
pub fn is_correct(d: &Dictionary, word: &str) -> bool {
    with_user(|u| u.contains(word) || u.contains(&word.to_lowercase())).unwrap_or(false) || d.check(word)
}

/// A word of a paragraph: its characters `start..end` (paragraph character offsets, as text
/// positions count them) and the language of the run it starts in.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub lang: String,
    /// The same word twice in a row: this is the second, and deleting `cut..end` removes it with
    /// the space before it.
    pub repeated: Option<usize>,
    /// A hyphen follows the word (`Arbeits-` in "Arbeits- und Sozialministerium", or `well` in
    /// "well-known"), so it may be the first part of a compound: see [`word_is_correct`].
    pub before_hyphen: bool,
}

/// Is `w` right: [`is_correct`], or, with a hyphen after it, a first part of a compound
/// ([`Dictionary::check_before_hyphen`]).
pub fn word_is_correct(d: &Dictionary, w: &Word) -> bool {
    is_correct(d, &w.text) || (w.before_hyphen && d.check_before_hyphen(&w.text))
}

/// Longest language tag a word is checked in. BCP 47 tags in documents are a few bytes; a longer
/// value from a file is no language we have a dictionary for, and copying it into every word of
/// a paragraph would multiply it.
const MAX_LANG_LEN: usize = 64;

/// The words of `p`, each with its run's language (`lang` on the run, else `default`). Words
/// with digits are skipped; apostrophes inside a word belong to it; hyphenated words are checked
/// part by part. A language over [`MAX_LANG_LEN`] counts as none.
pub fn paragraph_words(p: &deckcraft_model::Paragraph, default: &str) -> Vec<Word> {
    let mut chars: Vec<(char, usize)> = vec![];
    for (ri, r) in p.runs.iter().enumerate() {
        chars.extend(r.content().chars().map(|c| (c, ri)));
    }
    let default = if default.len() > MAX_LANG_LEN { "" } else { default };
    let lang_of = |ri: usize| {
        p.runs
            .get(ri)
            .and_then(|r| r.props.lang.as_deref())
            .filter(|l| !l.is_empty())
            .map(|l| if l.len() > MAX_LANG_LEN { "" } else { l })
            .unwrap_or(default)
            .to_string()
    };
    // Combining marks (decomposed accents) belong to the letter before them.
    let inside = |c: char| c.is_alphanumeric() || deckcraft_model::words::is_combining_mark(c) || c == '\'' || c == '’' || c == '-';
    let mut out = vec![];
    let mut i = 0;
    while i < chars.len() {
        if !inside(chars[i].0) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && inside(chars[i].0) {
            i += 1;
        }
        let (mut a, mut b) = (start, i);
        while a < b && !chars[a].0.is_alphanumeric() {
            a += 1;
        }
        // Trim back to the last letter or digit, keeping only the marks that sit on it
        // (a mark on a trailing apostrophe goes with the apostrophe).
        while b > a {
            let k = (a..b).rev().find(|&k| !deckcraft_model::words::is_combining_mark(chars[k].0)).unwrap_or(a);
            if chars[k].0.is_alphanumeric() {
                break;
            }
            b = k;
        }
        let text: String = chars[a..b].iter().map(|c| c.0).collect();
        if text.is_empty() || text.chars().any(|c| c.is_ascii_digit()) || !text.chars().any(char::is_alphabetic) {
            continue;
        }
        // A hyphen right after the trimmed word ("Arbeits- und …") counts like one inside it.
        let trailing_hyphen = chars.get(b).is_some_and(|c| c.0 == '-') && b < i;
        let parts: Vec<&str> = text.split('-').collect();
        let mut k = a;
        for (pi, part) in parts.iter().enumerate() {
            let n = part.chars().count();
            let before_hyphen = pi + 1 < parts.len() || trailing_hyphen;
            if !part.is_empty()
                && let Some(c) = chars.get(k)
            {
                if p.runs.get(c.1).is_some_and(|r| r.props.no_proof == Some(true)) {
                    // Marked "do not check spelling".
                } else {
                    out.push(Word { start: k, end: k + n, text: part.to_string(), lang: lang_of(c.1), repeated: None, before_hyphen });
                }
            }
            k += n + 1;
        }
    }
    out
}

/// Words that repeat the word just before them (`the the`), with only spaces between, as
/// PowerPoint flags them. Hyphenated parts and different languages don't count.
pub fn repeated(p: &deckcraft_model::Paragraph, default: &str) -> Vec<Word> {
    let words = paragraph_words(p, default);
    let chars: Vec<char> = p.runs.iter().flat_map(|r| r.content().chars()).collect();
    let mut out = vec![];
    for pair in words.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let gap = chars.get(a.end..b.start).unwrap_or(&[]);
        if !gap.is_empty()
            && gap.iter().all(|c| *c == ' ' || *c == '\u{a0}' || *c == '\t')
            && a.lang == b.lang
            && a.text.to_lowercase() == b.text.to_lowercase()
        {
            out.push(Word { repeated: Some(a.end), ..b.clone() });
        }
    }
    out
}

/// The misspelt and repeated words of `p`, each checked in its own language (languages with no dictionary
/// installed are skipped), leaving out `ignore` (lower-case).
pub fn misspelt(p: &deckcraft_model::Paragraph, default: &str, ignore: &[String]) -> Vec<Word> {
    let mut dicts: HashMap<String, Option<Arc<Dictionary>>> = HashMap::new();
    paragraph_words(p, default)
        .into_iter()
        .filter(|w| !ignore.contains(&w.text.to_lowercase()))
        .filter(|w| {
            let d = dicts.entry(w.lang.clone()).or_insert_with(|| dictionary(&w.lang));
            d.as_ref().is_some_and(|d| !word_is_correct(d, w))
        })
        .chain(repeated(p, default))
        .collect::<Vec<_>>()
        .into_iter()
        .fold((vec![], HashMap::new()), |(mut v, mut at): (Vec<Word>, HashMap<usize, usize>), w| {
            // A repeated misspelt word is reported once, as repeated.
            match at.get(&w.start).and_then(|&i| v.get_mut(i)) {
                Some(x) => *x = w,
                None => {
                    at.insert(w.start, v.len());
                    v.push(w);
                }
            }
            (v, at)
        })
        .0
}

/// Use `d` for `lang` from now on in this process (a dictionary the app loaded itself).
pub fn install(lang: &str, d: Dictionary) {
    if let Ok(mut c) = cache().lock() {
        c.insert(lang.to_string(), Some(Arc::new(d)));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    // A contributor-original miniature dictionary in Hunspell format.
    pub(crate) const AFF: &str = "SET UTF-8\nTRY esianrtolcdugmphbyfvkwzxjq\nFORBIDDENWORD !\nNEEDAFFIX ?\nKEEPCASE K\n\
REP 1\nREP f ph\n\
PFX U Y 1\nPFX U 0 un .\n\
SFX S Y 2\nSFX S y ies [^aeiou]y\nSFX S 0 s [^y]\n\
SFX G Y 2\nSFX G e ing e\nSFX G 0 ing [^e]\n\
SFX D Y 1\nSFX D 0 ed/S .\n";
    pub(crate) const DIC: &str = "9\nslide/S\nmake/G\nhappy\ncity/S\ndo/U\nwork/USG\nphoto/S\nNASA/K\nfoo/?S\n";

    fn d() -> Dictionary {
        Dictionary::parse(AFF.as_bytes(), DIC.as_bytes())
    }

    #[test]
    fn nfd_word_not_split() {
        let p = deckcraft_model::Paragraph::new("Das na\u{ef}ve Caf\u{e9} und cafe\u{301} na\u{308}ive");
        let w: Vec<String> = paragraph_words(&p, "en-US").into_iter().map(|w| w.text).collect();
        assert_eq!(w, ["Das", "na\u{ef}ve", "Caf\u{e9}", "und", "cafe\u{301}", "na\u{308}ive"]);
    }

    #[test]
    fn a_mark_on_trailing_punctuation_is_trimmed_with_it() {
        let p = deckcraft_model::Paragraph::new("word'\u{301} cafe\u{301}' x");
        let w: Vec<String> = paragraph_words(&p, "en-US").into_iter().map(|w| w.text).collect();
        assert_eq!(w, ["word", "cafe\u{301}", "x"]);
    }

    #[test]
    fn curly_apostrophe_matches_ascii_entry() {
        let d = Dictionary::parse(AFF.as_bytes(), "2\ndon't\nwork\n".as_bytes());
        assert!(d.check("don't"));
        assert!(d.check("don\u{2019}t"));
    }

    #[test]
    fn roots_affixes_and_cross_products_check() {
        let d = d();
        for w in ["slide", "slides", "making", "cities", "undo", "unworks", "working", "Slide", "SLIDES", "NASA", "foos"] {
            assert!(d.check(w), "{w}");
        }
        for w in ["slidez", "makeing", "citys", "unslide", "Nasa", "nasa", "foo", "teh"] {
            assert!(!d.check(w), "{w}");
        }
    }

    #[test]
    fn a_language_tag_cannot_leave_the_dictionary_folders() {
        let dir = std::env::temp_dir().join(format!("deckcraft-dict-lang-{}", std::process::id()));
        let inner = dir.join("dicts");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(dir.join("evil.aff"), "SET UTF-8\n").unwrap();
        std::fs::write(dir.join("evil.dic"), "1\nword\n").unwrap();
        assert!(find_in(std::slice::from_ref(&inner), "../evil").is_none());
        assert!(find_in(std::slice::from_ref(&inner), "en/../../evil").is_none());
        assert!(!valid_lang("") && !valid_lang("a".repeat(17).as_str()) && valid_lang("en-US") && valid_lang("pt_BR"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn suggestions_come_from_edits_and_replacements() {
        let d = d();
        assert_eq!(d.suggest("sldie", 3).first().map(String::as_str), Some("slide"));
        assert!(d.suggest("foto", 5).contains(&"photo".to_string()));
        assert!(d.suggest("Slidse", 5).contains(&"Slides".to_string()));
        assert!(d.suggest("workingslides", 5).contains(&"working slides".to_string()));
    }

    /// An affix header can claim billions of records; parsing stops where the file does.
    #[test]
    fn a_header_count_past_the_records_ends_with_them() {
        let aff = b"SFX S Y 4000000000\nSFX S 0 s .\nREP 4000000000\nREP a b\n";
        let d = Dictionary::parse(aff, b"1\ncat/S\n".as_slice());
        assert!(d.check("cats"));
    }

    /// #1175: compound splitting is quadratic in the word's length, so a word longer than
    /// `MAX_CHECK_CHARS` is not checked; shorter ones still are.
    #[test]
    fn a_word_longer_than_the_check_limit_is_not_checked() {
        let d = Dictionary::parse(b"COMPOUNDFLAG X\nCOMPOUNDMIN 3\n", b"2\nfoot/X\nball/X\n".as_slice());
        assert!(d.check("footballfoot"), "a compound is checked");
        let under: String = "footb".repeat(MAX_CHECK_CHARS / 5);
        assert_eq!(under.chars().count(), MAX_CHECK_CHARS);
        assert!(!d.check(&under), "a word at the limit is still checked");
        // Unchecked, not seconds of compound splitting.
        assert!(d.check(&"footb".repeat(20_000)));
        assert!(d.check(&format!("{under}x")));
    }

    #[test]
    fn all_caps_words_get_uppercase_suggestions() {
        let d = d();
        assert!(d.suggest("SLDE", 5).contains(&"SLIDE".to_string()));
        assert!(d.suggest("FOTO", 5).contains(&"PHOTO".to_string()));
        assert!(d.suggest("NSSA", 5).contains(&"NASA".to_string()));
    }

    #[test]
    fn compounds_join_flagged_parts() {
        let aff = "COMPOUNDFLAG X\nCOMPOUNDMIN 3\nONLYINCOMPOUND O\nSFX S Y 1\nSFX S 0 en .\n";
        let d = Dictionary::parse(aff.as_bytes(), b"4\nhaus/X\ntuer/XS\nschluessel/X\nfugs/OX\n".as_slice());
        for w in ["haustuer", "haustueren", "haustuerschluessel", "haus", "hausfugstuer"] {
            assert!(d.check(w), "{w}");
        }
        for w in ["hausx", "fugs", "tuerhausz"] {
            assert!(!d.check(w), "{w}");
        }
    }

    #[test]
    fn affixes_give_compound_parts_their_flags() {
        // #2145, the way German frami builds compounds: the first and middle parts get their flags
        // from zero affixes' continuation classes, not from the root, and those roots need an affix.
        let aff = "COMPOUNDBEGIN B\nCOMPOUNDMIDDLE M\nCOMPOUNDEND E\nCOMPOUNDPERMITFLAG P\nONLYINCOMPOUND O\nNEEDAFFIX N\n\
            COMPOUNDMIN 2\nSFX j Y 1\nSFX j 0 0/BOP .\nSFX m Y 1\nSFX m 0 0/MOP .\nPFX q Y 1\nPFX q 0 0/BO .\n\
            SFX s Y 1\nSFX s 0 e .\nSFX u Y 1\nSFX u 0 s .\nPFX v Y 1\nPFX v 0 un .\nSFX t Y 1\nSFX t 0 0/BNP .\n";
        let dic = "8\nvor/Nj\nschlag/OEs\nwerk/Njm\nzeug/OEs\nding/Nq\nhaus/Ev\ntag/Bs\ntor/t\n";
        let d = Dictionary::parse(aff.as_bytes(), dic.as_bytes());
        // First part through SFX j, middle part through SFX m (it carries the permit flag), last
        // part from its root, with or without a suffix there.
        for w in ["vorschlag", "vorschlage", "werkzeug", "werkzeuge", "vorwerkzeug", "werkhaus", "dinghaus"] {
            assert!(d.check(w), "{w}");
        }
        for w in [
            // A NEEDAFFIX or ONLYINCOMPOUND root alone, or a part with no compound flag at all.
            "vor",
            "werk",
            "schlag",
            "hausvor",
            "schlagzeug",
            // A suffix on the first part without the permit flag (s), and a prefix on a later part
            // without it (v).
            "vorschlageschlag",
            "werkunhaus",
            // tag carries B but its suffix s has no permit flag; SFX t gives B but carries NEEDAFFIX.
            "tageschlag",
            "torhaus",
            // Not words.
            "vorschlagx",
            "xvorschlag",
        ] {
            assert!(!d.check(w), "{w}");
        }
    }

    #[test]
    fn a_first_part_before_a_hyphen_may_end_in_its_linking_s() {
        // #2546, frami's way: `arbeit` takes a compound-only linking `s` (SFX f) that makes it a
        // first part, so "Arbeits" is no word alone but "Arbeits-" stands for a compound's start.
        let aff = "COMPOUNDBEGIN B\nCOMPOUNDEND E\nCOMPOUNDPERMITFLAG P\nONLYINCOMPOUND O\nCOMPOUNDMIN 2\n\
            SFX f Y 1\nSFX f 0 s/BOP .\n";
        let d = Dictionary::parse(aff.as_bytes(), "4\narbeit/f\nplatz/E\nund\nsozialministerium/E\n".as_bytes());
        assert!(d.check("Arbeitsplatz") && !d.check("Arbeits"), "the linking s only lives in compounds");
        install("xx-HY", d);
        let flagged =
            |text: &str| -> Vec<String> { misspelt(&deckcraft_model::Paragraph::new(text), "xx-HY", &[]).into_iter().map(|w| w.text).collect() };
        assert!(flagged("Arbeits- und Sozialministerium").is_empty(), "a shortened compound is right");
        assert!(flagged("Arbeits-Platz").is_empty(), "so is a first part joined by a hyphen");
        assert!(flagged("ARBEITS- und Sozialministerium").is_empty(), "in capitals too");
        // Without a hyphen after it the linking form stays wrong, and a part that begins no
        // compound stays wrong before a hyphen.
        assert_eq!(flagged("Arbeits und Platz"), ["Arbeits"]);
        assert_eq!(flagged("Platzs- und Arbeit"), ["Platzs"]);
        assert_eq!(flagged("und- Platz"), Vec::<String>::new(), "a word that is right alone stays right");
    }

    /// #2765: the compound-first-part fallback uses the same case forms as `check` does, so a
    /// mixed-case word ("ArBeits") is not saved by its lowercase compound form while the same
    /// mixed-case word on its own is flagged. Capitalised and all-caps forms still pass.
    #[test]
    fn mixed_case_before_a_hyphen_gets_no_lowercase_compound_fallback() {
        let aff = "COMPOUNDBEGIN B\nCOMPOUNDEND E\nCOMPOUNDPERMITFLAG P\nONLYINCOMPOUND O\nCOMPOUNDMIN 2\n\
            SFX f Y 1\nSFX f 0 s/BOP .\n";
        let d = Dictionary::parse(aff.as_bytes(), "4\narbeit/f\nplatz/E\nund\nsozialministerium/E\n".as_bytes());
        assert!(d.check_before_hyphen("Arbeits"), "capitalised first part");
        assert!(d.check_before_hyphen("ARBEITS"), "all-caps first part");
        assert!(!d.check("ArBeits") && !d.check_before_hyphen("ArBeits"), "mixed case gets no lowercase fallback, as in check");
        assert!(!d.check_before_hyphen("ArbeitS"), "a capital inside the word is mixed case too");
    }

    #[test]
    fn affixes_that_need_another_or_only_live_in_compounds_follow_hunspell() {
        // Each row as Hunspell 1.7.6 reads the same dictionary: `sun/X` and `cat/S`, `SFX S` adding
        // the compound flag X and NEEDAFFIX (N) or ONLYINCOMPOUND (O).
        let dict = |sfx: &str| {
            let aff = format!("COMPOUNDFLAG X\nCOMPOUNDMIN 3\nNEEDAFFIX N\nONLYINCOMPOUND O\nSFX S Y 1\nSFX S {sfx} .\n");
            Dictionary::parse(aff.as_bytes(), b"2\nsun/X\ncat/S\n".as_slice())
        };
        let rows: [(&str, &[&str], &[&str]); 4] = [
            // An affix that needs another finishes neither a word nor a compound part.
            ("0 s/XN", &["sun", "cat"], &["cats", "suncats", "catssun"]),
            ("0 0/XN", &["sun", "cat"], &["suncat"]),
            // At the end of a compound a compound-only suffix may be empty, not add letters.
            ("0 s/XO", &["sun", "cat"], &["cats", "suncats"]),
            ("0 0/XO", &["sun", "cat", "suncat"], &["catsun", "suncatsun"]),
        ];
        for (sfx, good, bad) in rows {
            let d = dict(sfx);
            for w in good {
                assert!(d.check(w), "{sfx}: {w}");
            }
            for w in bad {
                assert!(!d.check(w), "{sfx}: {w}");
            }
        }
    }

    #[test]
    fn a_prefix_completes_a_suffix_that_needs_another_affix() {
        // As Hunspell 1.7.6 reads it: `work/US`, a suffix needing another affix (N). The prefix
        // completes it (`unworks`); alone it doesn't (`works`); when both need another, neither
        // completes the other.
        for (pfx, good, bad) in
            [("0 un", &["work", "unwork", "unworks"][..], &["works"][..]), ("0 un/N", &["work"][..], &["works", "unwork", "unworks"][..])]
        {
            let aff = format!("NEEDAFFIX N\nPFX U Y 1\nPFX U {pfx} .\nSFX S Y 1\nSFX S 0 s/N .\n");
            let d = Dictionary::parse(aff.as_bytes(), b"1\nwork/US\n".as_slice());
            for w in good {
                assert!(d.check(w), "{pfx}: {w}");
            }
            for w in bad {
                assert!(!d.check(w), "{pfx}: {w}");
            }
        }
    }

    #[test]
    fn an_affix_carrying_the_compound_end_flag_only_ends_a_compound() {
        let aff = "COMPOUNDFLAG X\nCOMPOUNDEND E\nCOMPOUNDPERMITFLAG P\nCOMPOUNDMIN 3\nSFX S Y 1\nSFX S 0 s/XEP .\n";
        let d = Dictionary::parse(aff.as_bytes(), b"2\nsun/X\ncat/S\n".as_slice());
        assert!(d.check("suncats"));
        assert!(d.check("cats"));
        assert!(!d.check("catssun"));
        // Through the begin flag, the end flag on the suffix doesn't matter: Hunspell 1.7.6
        // accepts `catssun` here (and `cats`), and rejects `catsun`, `suncats` and `suncat`.
        let aff = "COMPOUNDBEGIN B\nCOMPOUNDEND E\nCOMPOUNDPERMITFLAG P\nCOMPOUNDMIN 3\nSFX S Y 1\nSFX S 0 s/BEP .\n";
        let d = Dictionary::parse(aff.as_bytes(), b"2\nsun/E\ncat/S\n".as_slice());
        assert!(d.check("catssun"));
        assert!(d.check("cats"));
        for w in ["catsun", "suncats", "suncat"] {
            assert!(!d.check(w), "{w}");
        }
    }

    #[test]
    fn overlapping_compound_roots_with_a_failing_ending_stay_cheap() {
        // Roots a..aaaaaaaa overlap, so many splits of "aaa…ab" reach the same (tail, part) state; unmemoized that is millions of searches.
        let d = Dictionary::parse(
            b"COMPOUNDFLAG X\nCOMPOUNDMIN 1\n".as_slice(),
            b"8\na/X\naa/X\naaa/X\naaaa/X\naaaaa/X\naaaaaa/X\naaaaaaa/X\naaaaaaaa/X\n".as_slice(),
        );
        assert!(!d.check(&format!("{}b", "a".repeat(99))));
        assert!(d.check(&"a".repeat(20)));
    }

    #[test]
    fn runs_give_words_their_language() {
        use deckcraft_model::{Paragraph, Run, RunProps};
        let p = Paragraph {
            runs: vec![
                Run::with("Hello wor", RunProps { lang: Some("en-GB".into()), ..Default::default() }),
                Run::with("ld, Grüße well-known 3rd l'été", RunProps { lang: Some("de-DE".into()), ..Default::default() }),
            ],
            ..Default::default()
        };
        let w = paragraph_words(&p, "en-US");
        let got: Vec<(&str, &str, usize)> = w.iter().map(|w| (w.text.as_str(), w.lang.as_str(), w.start)).collect();
        assert_eq!(
            got,
            vec![
                ("Hello", "en-GB", 0),
                ("world", "en-GB", 6),
                ("Grüße", "de-DE", 13),
                ("well", "de-DE", 19),
                ("known", "de-DE", 24),
                ("l'été", "de-DE", 34)
            ]
        );
    }

    #[test]
    fn repeated_words_and_no_proof_runs() {
        use deckcraft_model::{Paragraph, Run, RunProps};
        let p = Paragraph::new("See the the plan, plan. The THE end");
        let r: Vec<(usize, usize, Option<usize>)> = repeated(&p, "en-US").iter().map(|w| (w.start, w.end, w.repeated)).collect();
        assert_eq!(r, vec![(8, 11, Some(7)), (28, 31, Some(27))]);
        let p = Paragraph {
            runs: vec![Run::new("check "), Run::with("xyzzy qq", RunProps { no_proof: Some(true), ..Default::default() }), Run::new(" done")],
            ..Default::default()
        };
        let w: Vec<String> = paragraph_words(&p, "en-US").into_iter().map(|w| w.text).collect();
        assert_eq!(w, vec!["check", "done"]);
    }

    #[test]
    fn a_confined_client_cannot_write_the_user_dictionary_outside_its_roots() {
        let root = std::env::temp_dir().join(format!("deckcraft-dict-root-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let roots = crate::file_access::AutomationRoots::new(std::slice::from_ref(&root), std::slice::from_ref(&root)).unwrap();
        // The user dictionary is a file of its own outside `root`, not whatever HOME points at.
        let outside = std::env::temp_dir().join(format!("deckcraft-dict-outside-{}", std::process::id()));
        set_user_dictionary_path(outside.join("user.dic"));
        let r = crate::file_access::confine(roots.as_ref(), || add_user_word("zqxconfinedword"));
        assert_eq!(r.map_err(|e| e.kind()), Err(std::io::ErrorKind::PermissionDenied));
        assert!(!outside.exists(), "the refused write created nothing");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_long_paragraph_with_a_huge_language_is_checked_in_linear_work() {
        use deckcraft_model::{Paragraph, Run, RunProps};
        // 100,000 copies of one word under a 1 MB language value: every word after the first is
        // a repeat, and no word carries a copy of the value.
        let lang = "x".repeat(1 << 20);
        let p =
            Paragraph { runs: vec![Run::with("the ".repeat(100_000), RunProps { lang: Some(lang), ..Default::default() })], ..Default::default() };
        let words = paragraph_words(&p, "en-US");
        assert_eq!(words.len(), 100_000);
        assert!(words.iter().all(|w| w.lang.is_empty()));
        let bad = misspelt(&p, "en-US", &[]);
        assert_eq!(bad.len(), 99_999);
        assert!(bad.iter().all(|w| w.repeated.is_some()));
        assert!(paragraph_words(&Paragraph::new("word"), &"y".repeat(100)).iter().all(|w| w.lang.is_empty()));
    }

    #[test]
    fn long_and_numeric_flags_and_latin1() {
        let d = Dictionary::parse(b"FLAG long\nSFX Aa Y 1\nSFX Aa 0 s .\n", b"1\ncat/Aa\n");
        assert!(d.check("cats"));
        let d = Dictionary::parse(b"FLAG num\nSFX 101 Y 1\nSFX 101 0 s .\n", b"1\ndog/7,101\n");
        assert!(d.check("dogs"));
        let d = Dictionary::parse(b"SET ISO8859-1\n", b"1\ncaf\xe9\n");
        assert!(d.check("café"));
    }

    #[test]
    fn a_byte_order_mark_does_not_hide_the_flag_mode() {
        let aff = "\u{feff}FLAG UTF-8\nSFX é Y 1\nSFX é 0 s .\nSFX á Y 1\nSFX á 0 t .\n";
        let d = Dictionary::parse(aff.as_bytes(), "\u{feff}1\ncat/é\n".as_bytes());
        assert!(d.check("cats"));
        assert!(!d.check("catt"));
        // A `.dic` mark before the first entry must not stick to the first word.
        let d = Dictionary::parse(aff.as_bytes(), "\u{feff}cat/é\n".as_bytes());
        assert!(d.check("cats"));
    }

    #[test]
    fn a_stray_byte_or_an_indented_line_does_not_change_how_flags_read() {
        // One byte that isn't UTF-8, in a word or in a morphological field, spoils that text only:
        // the byte flags of the other entries stay.
        let aff = b"SET UTF-8\nFORBIDDENWORD \xe1\nSFX \xe9 Y 1\nSFX \xe9 0 s .\n";
        for stray in [&b"caf\xe9\n"[..], b"dog po:\xe9\n"] {
            let mut dic = b"3\ncat/\xe9\nbad/\xe1\n".to_vec();
            dic.extend_from_slice(stray);
            let d = Dictionary::parse(aff, &dic);
            assert!(d.check("cat") && d.check("cats"));
            assert!(!d.check("bad"));
        }
        let d = Dictionary::parse(b"NEEDAFFIX \xe1\nSFX \xe9 Y 1\nSFX \xe9 0 s .\n", b"2\ndog/\xe1\xe9\ncaf\xe9\n");
        assert!(d.check("dogs") && !d.check("dog"));
        // An indented `SET` line still names the encoding.
        let d = Dictionary::parse(b"  SET ISO8859-1\n", b"1\ncaf\xe9\n");
        assert!(d.check("café"));
        // `FLAG long` pairs bytes: `é` (two bytes in UTF-8) is one flag, `AB` another.
        let aff = "SET UTF-8\nFLAG long\nSFX AB Y 1\nSFX AB 0 s .\n";
        let d = Dictionary::parse(aff.as_bytes(), "1\ncat/éAB\n".as_bytes());
        assert!(d.check("cats"));
    }

    #[test]
    fn a_flag_field_that_is_no_alias_number_has_no_flags() {
        let d = Dictionary::parse(b"AF 1\nAF S\nSFX S Y 1\nSFX S 0 s .\n", b"2\nhouse/S\ncat/1\n".as_slice());
        assert!(d.check("cats"));
        assert!(d.check("house"));
        assert!(!d.check("houses"));
    }

    #[test]
    fn a_commented_line_inside_a_table_is_no_record() {
        let aff = "REP 1\n# teh photo\nREP f ph\nSFX S Y 2\n# note 0 x .\nSFX S 0 s .\nSFX S 0 es .\n";
        let d = Dictionary::parse(aff.as_bytes(), b"1\ncat/S\n".as_slice());
        assert!(d.check("cats") && d.check("cates"));
        assert!(!d.check("catx"));
        assert_eq!(d.rep, [("f".to_string(), "ph".to_string())]);
    }

    #[test]
    fn utf8_flags_read_as_utf8_whatever_set_says_about_words() {
        let aff = "SET ISO8859-1\nFLAG UTF-8\nSFX é Y 1\nSFX é 0 s .\nSFX á Y 1\nSFX á 0 ed .\n";
        let d = Dictionary::parse(aff.as_bytes(), "1\ncat/é\n".as_bytes());
        assert!(d.check("cats"));
        assert!(!d.check("cated"));
    }

    #[test]
    fn an_af_table_below_the_affix_rules_still_resolves_their_numbers() {
        let aff = "SFX A Y 1\nSFX A 0 ban/1 .\nSFX B Y 1\nSFX B 0 i .\nAF 2\nAF B\nAF A\n";
        let d = Dictionary::parse(aff.as_bytes(), b"1\nhaz/2\n".as_slice());
        assert!(d.check("hazban") && d.check("hazbani"));
    }

    #[test]
    fn af_aliases_stand_for_flags_in_the_dic_and_after_an_affix() {
        // hu_HU writes every flag field as an alias number: `ház/2` means the flags of `AF` line 2.
        let aff = "AF 2\nAF B\nAF AC\nSFX A Y 1\nSFX A 0 ban/1 .\nSFX B Y 1\nSFX B 0 i .\nSFX C Y 1\nSFX C 0 ak .\n";
        let d = Dictionary::parse(aff.as_bytes(), "1\nház/2\n".as_bytes());
        for w in ["ház", "házban", "házak", "házbani"] {
            assert!(d.check(w), "{w}");
        }
        // The number names an alias, not the flag `2`, and a number without a line has no flags.
        let d = Dictionary::parse(format!("{aff}SFX 2 Y 1\nSFX 2 0 x .\n").as_bytes(), "2\nház/2\nkert/9\n".as_bytes());
        assert!(!d.check("házx"));
        assert!(d.check("kert") && !d.check("kertban"));
    }

    #[test]
    fn flags_are_bytes_unless_the_file_says_flag_utf8() {
        // hu_HU is `SET UTF-8`, but its flags are single bytes, many above 127.
        let aff = b"SET UTF-8\nAF 3\nAF \xe1\nAF \xe9\nAF \xc3\xa9\nSFX \xe1 Y 1\nSFX \xe1 0 ban .\nSFX \xe9 Y 1\nSFX \xe9 0 \xc3\xa9rt .\nSFX \xc3 Y 1\nSFX \xc3 0 nak .\nSFX \xa9 Y 1\nSFX \xa9 0 om .\n";
        let d = Dictionary::parse(aff, "2\nház/1\nkert/3\n".as_bytes());
        assert!(d.check("házban"));
        assert!(!d.check("házért"), "two different bytes must not be the same flag");
        // Two flag bytes that happen to form one UTF-8 character are still two flags.
        assert!(d.check("kertnak") && d.check("kertom"));
        // With `FLAG UTF-8` a character is one flag.
        let aff = "SET UTF-8\nFLAG UTF-8\nSFX é Y 1\nSFX é 0 s .\nSFX á Y 1\nSFX á 0 t .\n";
        let d = Dictionary::parse(aff.as_bytes(), "1\ncat/é\n".as_bytes());
        assert!(d.check("cats") && !d.check("catt"));
    }

    #[test]
    fn a_hash_can_be_a_flag() {
        // hu_HU's `AF` lines use `#` as a flag and end in a `# n` comment.
        let aff = "# comment\nAF 1 # comment\nAF A# # 1\nSFX A Y 1 # comment\nSFX A 0 s . # comment\nSFX # Y 1\nSFX # 0 t .\n";
        let d = Dictionary::parse(aff.as_bytes(), b"1\ncat/1\n");
        assert!(d.check("cats") && d.check("catt"));
    }

    #[test]
    fn an_affix_condition_starting_with_a_hash_is_a_condition() {
        // The condition is a field the rule expects, so `#x` is the condition, not a comment.
        let d = Dictionary::parse(b"SFX A Y 1\nSFX A 0 s #x\n", b"2\ncat/A\ncat#x/A\n");
        assert!(d.check("cat#xs"));
        assert!(!d.check("cats"));
    }

    #[test]
    fn dictionaries_are_found_by_locale_then_language() {
        let dir = std::env::temp_dir().join(format!("deckcraft-dict-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        for n in ["en_GB", "de_DE"] {
            let _ = std::fs::write(dir.join(format!("{n}.aff")), "");
            let _ = std::fs::write(dir.join(format!("{n}.dic")), "");
        }
        let dirs = vec![dir.clone()];
        let stem = |l: &str| find_in(&dirs, l).and_then(|(a, _)| a.file_stem().map(|s| s.to_string_lossy().into_owned()));
        assert_eq!(stem("de-DE").as_deref(), Some("de_DE"));
        assert_eq!(stem("en-US").as_deref(), Some("en_GB"));
        assert_eq!(stem("fr-FR"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Serbian is written in two scripts, and each finds its own dictionary: LibreOffice names
    /// the Cyrillic one `sr` and the Latin one `sr-Latn`, Hunspell packages `sr_RS` and
    /// `sr_Latn_RS`, Fedora `sr_RS` and `sr_RS@latin`, and Latin ones may be Serbo-Croatian
    /// (`sh_RS`, `sh_YU`). A dictionary of the other script is never used: it would flag every word.
    #[test]
    fn serbian_finds_the_dictionary_of_its_script() {
        let dir = std::env::temp_dir().join(format!("deckcraft-dict-sr-{}", std::process::id()));
        let stem = |names: &[&str], l: &str| {
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::create_dir_all(&dir);
            for n in names {
                let _ = std::fs::write(dir.join(format!("{n}.aff")), "");
                let _ = std::fs::write(dir.join(format!("{n}.dic")), "");
            }
            find_in(std::slice::from_ref(&dir), l).and_then(|(a, _)| a.file_stem().map(|s| s.to_string_lossy().into_owned()))
        };
        let libreoffice = ["sr", "sr-Latn"];
        assert_eq!(stem(&libreoffice, "sr-Cyrl-RS").as_deref(), Some("sr"));
        assert_eq!(stem(&libreoffice, "sr-RS").as_deref(), Some("sr"));
        assert_eq!(stem(&libreoffice, "sr-Latn-RS").as_deref(), Some("sr-Latn"));
        let hunspell = ["sr_Latn_RS", "sr_RS"];
        assert_eq!(stem(&hunspell, "sr-Cyrl-RS").as_deref(), Some("sr_RS"));
        assert_eq!(stem(&hunspell, "sr-Latn-RS").as_deref(), Some("sr_Latn_RS"));
        let fedora = ["sr_RS", "sr_RS@latin"];
        assert_eq!(stem(&fedora, "sr-Cyrl-RS").as_deref(), Some("sr_RS"));
        assert_eq!(stem(&fedora, "sr-Latn-RS").as_deref(), Some("sr_RS@latin"));
        assert_eq!(stem(&["sr_RS@latin"], "sr-Cyrl-RS"), None);
        // Serbo-Croatian dictionaries are Latin: they serve Serbian Latin, never Cyrillic.
        assert_eq!(stem(&["sh_RS"], "sr-Latn-RS").as_deref(), Some("sh_RS"));
        assert_eq!(stem(&["sh_YU"], "sr-Latn-RS").as_deref(), Some("sh_YU"));
        assert_eq!(stem(&["sh"], "sr-Latn-RS").as_deref(), Some("sh"));
        assert_eq!(stem(&["sh_RS"], "sr-Cyrl-RS"), None);
        assert_eq!(stem(&["sh_RS", "sr"], "sr-RS").as_deref(), Some("sr"));
        // A Serbian Latin dictionary comes before a Serbo-Croatian one.
        assert_eq!(stem(&["sh_RS", "sr-Latn"], "sr-Latn-RS").as_deref(), Some("sr-Latn"));
        assert_eq!(stem(&["sh", "sr_RS@latin"], "sr-Latn-RS").as_deref(), Some("sr_RS@latin"));
        // Only the other script installed: no dictionary, so no marks, rather than every word.
        assert_eq!(stem(&["sr"], "sr-Latn-RS"), None);
        assert_eq!(stem(&["sr-Latn"], "sr-Cyrl-RS"), None);
        // Languages in one script are unchanged.
        assert_eq!(stem(&["de_DE"], "de-AT").as_deref(), Some("de_DE"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The script is read from a script subtag or a `@latin`/`@cyrillic` modifier, in tags and
    /// dictionary names alike; a variant, a region or another suffix is not a script.
    #[test]
    fn a_script_is_read_only_from_a_script_subtag() {
        let script = |n| named_script(n);
        assert_eq!(script("sr-Cyrl").as_deref(), Some("cyrl"));
        assert_eq!(script("sr-Cyrl-RS").as_deref(), Some("cyrl"));
        assert_eq!(script("sr-Latn").as_deref(), Some("latn"));
        assert_eq!(script("sr_Latn_RS").as_deref(), Some("latn"));
        assert_eq!(script("sr_RS@latin").as_deref(), Some("latn"));
        assert_eq!(script("sr_RS@cyrillic").as_deref(), Some("cyrl"));
        for none in ["sr", "sr-RS", "sr_RS", "de-1996", "de_DE", "en_US-wiki", "en-GB-oxendict", "zh-Hans"] {
            assert_eq!(script(none), None, "{none}");
        }
        // Plain Serbian, with no script, is Cyrillic.
        assert!(same_script("sr", "sr", "sr") && same_script("sr-RS", "sr_Cyrl_RS", "sr"));
        assert!(!same_script("sr", "sr-Latn", "sr"));
    }
}
