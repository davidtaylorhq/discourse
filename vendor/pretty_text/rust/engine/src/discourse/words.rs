//! features/censored.js and features/watched-words.js.
//!
//! Discourse wraps plain watched words in word-boundary lookarounds (`WordWatcher.match_word_regexp`).
//! Those lists are matched here without compiling a regex: the boundaries are checked in code and the
//! words are found through an index of their first characters, with the same backtracking order as
//! JavaScript. Anything else is a regular expression and goes through `jsregex`.

use super::jsregex;
use crate::mdit::core::{replace_tokens, StateCore};
use crate::mdit::token::Token;
use crate::mdit::utils::{is_js_space, js_len, utf16_to_byte};
use fancy_regex::Regex;
use regex_syntax::hir::{Class, ClassUnicode, ClassUnicodeRange, HirKind};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

const MAX_MATCHES: usize = 100;
const CENSOR_LETTER: &str = "\u{25A0}";
const WORD_CLASS: &str = r"[\p{L}\p{M}\p{N}\p{Pc}]";

/// `WORD_CLASS` as ranges, case-sensitive and case-closed.
static WORD_CHARS: LazyLock<[Vec<(char, char)>; 2]> = LazyLock::new(|| {
    [false, true].map(|ignore_case| {
        let hir = regex_syntax::ParserBuilder::new().case_insensitive(ignore_case).build().parse(WORD_CLASS).unwrap();
        match hir.kind() {
            HirKind::Class(Class::Unicode(c)) => c.iter().map(|r| (r.start(), r.end())).collect(),
            _ => unreachable!(),
        }
    })
});

fn in_ranges(ranges: &[(char, char)], c: char) -> bool {
    ranges
        .binary_search_by(|&(a, b)| {
            if b < c {
                std::cmp::Ordering::Less
            } else if a > c {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

enum Piece {
    /// One character, as every character equal to it under the regex's case rules.
    Char(Vec<char>),
    /// `\S*`, for a wildcard at the end of a word.
    Any,
    /// `\S{0,n}`, for one inside a word.
    UpTo(usize),
    /// `WordWatcher.leading_wildcard_regexp`, for one at the start: up to the next space, or inside a run of other characters, up to the end of a word.
    Leading,
}

/// The alternation of plain words inside `match_word_regexp`'s boundaries.
pub struct WordSet {
    alts: Vec<Vec<Piece>>,
    ignore_case: bool,
    /// Without the `u` flag, `[\p{L}\p{M}\p{N}\p{Pc}]` is just these characters.
    unicode: bool,
    spaceless: Vec<(char, char)>,
}

const NON_UNICODE_WORD: &[char] = &['p', '{', 'L', '}', 'M', 'N', 'P', 'c'];

impl WordSet {
    /// Recognises `(?:(?<!W)|(?<=[S])|(?=[S]))(words)(?:(?!W)|(?=[S])|(?<=[S]))`, where each word is literal text and wildcards.
    fn parse(source: &str, ignore_case: bool) -> Option<WordSet> {
        Self::parse_with(source, ignore_case, true)
    }

    fn parse_with(source: &str, ignore_case: bool, unicode: bool) -> Option<WordSet> {
        let rest = source.strip_prefix(&format!("(?:(?<!{WORD_CLASS})|(?<=["))?;
        let s = &rest[..rest.find("])|(?=[")?];
        let rest = rest[s.len()..].strip_prefix("])|(?=[")?.strip_prefix(s)?.strip_prefix("]))(")?;
        let inner = rest.strip_suffix(&format!(")(?:(?!{WORD_CLASS})|(?=[{s}])|(?<=[{s}]))"))?;
        Some(WordSet { alts: parse_words(inner, s, ignore_case)?, ignore_case, unicode, spaceless: parse_ranges(s)? })
    }

    fn is_word(&self, c: char) -> bool {
        if !self.unicode {
            return NON_UNICODE_WORD.contains(&c);
        }
        if c.is_ascii() {
            return c.is_ascii_alphanumeric() || c == '_';
        }
        in_ranges(&WORD_CHARS[self.ignore_case as usize], c)
    }

    fn is_spaceless(&self, c: char) -> bool {
        in_ranges(&self.spaceless, c)
    }

    fn leading(&self, text: &str, pos: usize) -> bool {
        let before = text[..pos].chars().next_back();
        before.is_none_or(|c| !self.is_word(c))
            || before.is_some_and(|c| self.is_spaceless(c))
            || text[pos..].chars().next().is_some_and(|c| self.is_spaceless(c))
    }

    fn trailing(&self, text: &str, pos: usize) -> bool {
        let next = text[pos..].chars().next();
        next.is_none_or(|c| !self.is_word(c))
            || next.is_some_and(|c| self.is_spaceless(c))
            || text[..pos].chars().next_back().is_some_and(|c| self.is_spaceless(c))
    }

    /// The end of the first way `pieces` match at `pos` and pass the trailing boundary, trying `\S*` longest first.
    fn match_at(&self, pieces: &[Piece], text: &str, pos: usize, runs: &mut Runs) -> Option<usize> {
        let Some((first, rest)) = pieces.split_first() else {
            return self.trailing(text, pos).then_some(pos);
        };
        match first {
            Piece::Char(set) => {
                let c = text[pos..].chars().next()?;
                if set.contains(&c) {
                    self.match_at(rest, text, pos + c.len_utf8(), runs)
                } else {
                    None
                }
            }
            Piece::UpTo(limit) => {
                let mut ends = vec![pos];
                let mut left = *limit;
                for (i, c) in text[pos..].char_indices() {
                    let size = if self.unicode { 1 } else { c.len_utf16() };
                    if is_js_space(c) || size > left {
                        break;
                    }
                    left -= size;
                    ends.push(pos + i + c.len_utf8());
                }
                ends.into_iter().rev().find_map(|e| self.match_at(rest, text, e, runs))
            }
            Piece::Any | Piece::Leading => {
                let word_only = matches!(first, Piece::Leading) && text[..pos].chars().next_back().is_some_and(|c| !is_js_space(c));
                let ends_run = |c: char| if word_only { !self.is_word(c) || self.is_spaceless(c) } else { is_js_space(c) };
                let key = (first as *const Piece, word_only);
                let mut run = Run::at(runs.get(&key), text, pos, ends_run);
                while run.found.is_none() && run.tried.is_none_or(|t| t > pos) {
                    let e = run.tried.map_or(run.end, |t| t - text[..t].chars().next_back().unwrap().len_utf8());
                    run.found = self.match_at(rest, text, e, runs).map(|end| (e, end));
                    run.tried = Some(e);
                }
                runs.insert(key, run);
                run.found.filter(|&(e, _)| e >= pos).map(|(_, end)| end)
            }
        }
    }
}

/// What an unlimited wildcard found in one run of characters that it takes. The longest end that lets the rest of a word match is the same from every start before it.
#[derive(Clone, Copy)]
struct Run {
    start: usize,
    end: usize,
    /// The lowest end tried so far, from `end` down.
    tried: Option<usize>,
    /// The end that worked, and where the whole word ends then.
    found: Option<(usize, usize)>,
}

impl Run {
    fn at(last: Option<&Run>, text: &str, pos: usize, ends_run: impl Fn(char) -> bool) -> Run {
        match last {
            Some(r) if pos <= r.end && (pos >= r.start || !text[pos..r.start].contains(&ends_run)) => Run { start: r.start.min(pos), ..*r },
            _ => Run { start: pos, end: text[pos..].find(&ends_run).map_or(text.len(), |i| pos + i), tried: None, found: None },
        }
    }
}

/// By the wildcard and whether it stops at the end of a word, for one text.
type Runs = HashMap<(*const Piece, bool), Run>;

impl WordSet {
    /// How many matches `text.match` finds with a `g` flag.
    fn count(&self, text: &str) -> usize {
        let mut runs = Runs::new();
        let mut from = 0;
        let mut count = 0;
        while let Some((start, end)) = self.find_with(text, from, &mut runs) {
            count += 1;
            from = if end > start { end } else { start + text[start..].chars().next().map_or(1, char::len_utf8) };
            if from > text.len() {
                break;
            }
        }
        count
    }

    /// The first match at or after `from`, as `exec` with `lastIndex` finds it.
    fn find_at(&self, text: &str, from: usize) -> Option<(usize, usize)> {
        self.find_with(text, from, &mut Runs::new())
    }

    fn find_with(&self, text: &str, from: usize, runs: &mut Runs) -> Option<(usize, usize)> {
        let positions = text[from..].char_indices().map(|(i, _)| from + i).chain(std::iter::once(text.len()));
        for pos in positions {
            let c = text[pos..].chars().next();
            let may_start = self.alts.iter().any(|alt| match alt.first() {
                Some(Piece::Char(set)) => c.is_some_and(|c| set.contains(&c)),
                _ => true,
            });
            if !may_start || !self.leading(text, pos) {
                continue;
            }
            if let Some(end) = self.alts.iter().find_map(|alt| self.match_at(alt, text, pos, runs)) {
                return Some((pos, end));
            }
        }
        None
    }
}

/// Every character equal to `c` under simple case folding, as JavaScript's `iu` flags compare them.
fn fold_class(c: char) -> Vec<char> {
    match c {
        'k' | 'K' => vec!['K', 'k', '\u{212A}'],
        's' | 'S' => vec!['S', 's', '\u{17F}'],
        c if c.is_ascii_alphabetic() => vec![c.to_ascii_uppercase(), c.to_ascii_lowercase()],
        c if c.is_ascii() => vec![c],
        c => {
            let mut class = ClassUnicode::new([ClassUnicodeRange::new(c, c)]);
            class.case_fold_simple();
            class.iter().flat_map(|r| r.start()..=r.end()).collect()
        }
    }
}

fn parse_ranges(s: &str) -> Option<Vec<(char, char)>> {
    let hex = |s: &str| s.strip_prefix(r"\u").filter(|h| h.len() == 4).and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32);
    let mut out = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        let a = hex(rest.get(..6)?)?;
        rest = &rest[6..];
        let b = match rest.strip_prefix('-') {
            Some(r) => {
                rest = &r[6.min(r.len())..];
                hex(r.get(..6)?)?
            }
            None => a,
        };
        out.push((a, b));
    }
    out.sort();
    Some(out)
}

/// `WordWatcher.word_to_regexp` output: literal text with `.*+?^${}()|[]\` escaped, and wildcards, joined with `|`.
fn parse_words(inner: &str, spaceless: &str, ignore_case: bool) -> Option<Vec<Vec<Piece>>> {
    let leading = format!(r"(?:(?<!\S)\S*|(?<=\S)(?:(?![{spaceless}]){WORD_CLASS})*)");
    let mut alts = vec![Vec::new()];
    let mut rest = inner;
    while let Some(c) = rest.chars().next() {
        let alt = alts.last_mut().unwrap();
        let (piece, after) = if let Some(after) = rest.strip_prefix(&leading) {
            (Piece::Leading, after)
        } else if let Some(after) = rest.strip_prefix(r"\S*") {
            // `\S*\S*` tries the same ends in the same order as `\S*`.
            if matches!(alt.last(), Some(Piece::Any)) {
                rest = after;
                continue;
            }
            (Piece::Any, after)
        } else if let Some(after) = rest.strip_prefix(r"\S{0,") {
            let (limit, after) = after.split_once('}')?;
            (Piece::UpTo(limit.parse().ok()?), after)
        } else if let Some(after) = rest.strip_prefix('|') {
            alts.push(Vec::new());
            rest = after;
            continue;
        } else {
            let c = match c {
                '\\' => rest[1..].chars().next().filter(|&e| r".*+?^${}()|[]\/".contains(e))?,
                c if "^$.*+?()[]{}".contains(c) => return None,
                c => c,
            };
            let length = c.len_utf8() + usize::from(rest.starts_with('\\'));
            (Piece::Char(if ignore_case { fold_class(c) } else { vec![c] }), &rest[length..])
        };
        alt.push(piece);
        rest = after;
    }
    Some(alts)
}

/// Finds the matches of several word sets in one pass, each as a global JavaScript regex would.
pub struct Scanner {
    sets: Vec<WordSet>,
    /// (set, alternative) by their first one or two characters, or that can start anywhere.
    first: HashMap<char, Vec<(u32, u32)>>,
    pairs: HashMap<(char, char), Vec<(u32, u32)>>,
    anywhere: Vec<(u32, u32)>,
    starts_ascii: [bool; 128],
    starts_other: bool,
}

impl Default for Scanner {
    fn default() -> Self {
        Scanner::new(Vec::new())
    }
}

impl Scanner {
    fn new(sets: Vec<WordSet>) -> Scanner {
        let mut s =
            Scanner { sets: Vec::new(), first: HashMap::new(), pairs: HashMap::new(), anywhere: Vec::new(), starts_ascii: [false; 128], starts_other: false };
        for (si, set) in sets.iter().enumerate() {
            for (ai, alt) in set.alts.iter().enumerate() {
                let key = (si as u32, ai as u32);
                match (alt.first(), alt.get(1)) {
                    (Some(Piece::Char(a)), Some(Piece::Char(b))) => {
                        for &x in a {
                            for &y in b {
                                s.pairs.entry((x, y)).or_default().push(key);
                            }
                        }
                    }
                    (Some(Piece::Char(a)), _) => a.iter().for_each(|&x| s.first.entry(x).or_default().push(key)),
                    _ => s.anywhere.push(key),
                }
                if let Some(Piece::Char(a)) = alt.first() {
                    for &x in a {
                        if x.is_ascii() {
                            s.starts_ascii[x as usize] = true;
                        } else {
                            s.starts_other = true;
                        }
                    }
                }
            }
        }
        s.sets = sets;
        s
    }

    /// The (start, end) of each set's matches, at most `limit` per set; `skip[i]` leaves set `i` out.
    fn scan(&self, text: &str, skip: &[bool], limit: usize) -> Vec<Vec<(usize, usize)>> {
        let n = self.sets.len();
        let mut out = vec![Vec::new(); n];
        if n == 0 {
            return out;
        }
        let mut next = vec![0usize; n];
        let mut runs = Runs::new();
        let mut cand: Vec<(u32, u32)> = Vec::new();
        let mut iter = text.char_indices().map(Some).chain(std::iter::once(None)).peekable();
        while let Some(item) = iter.next() {
            let (pos, c0) = match item {
                Some((p, c)) => (p, Some(c)),
                None => (text.len(), None),
            };
            cand.clear();
            if let Some(c) = c0 {
                let may_start = if c.is_ascii() { self.starts_ascii[c as usize] } else { self.starts_other };
                if may_start {
                    if let Some(v) = self.first.get(&c) {
                        cand.extend_from_slice(v);
                    }
                    if let Some(Some((_, c1))) = iter.peek() {
                        if let Some(v) = self.pairs.get(&(c, *c1)) {
                            cand.extend_from_slice(v);
                        }
                    }
                }
            }
            cand.extend_from_slice(&self.anywhere);
            if cand.is_empty() {
                continue;
            }
            cand.sort_unstable();
            let mut i = 0;
            while i < cand.len() {
                let si = cand[i].0 as usize;
                let j = i + cand[i..].iter().take_while(|k| k.0 as usize == si).count();
                let set = &self.sets[si];
                if !skip[si] && next[si] <= pos && out[si].len() < limit && set.leading(text, pos) {
                    if let Some(end) = cand[i..j].iter().find_map(|&(_, ai)| set.match_at(&set.alts[ai as usize], text, pos, &mut runs)) {
                        out[si].push((pos, end));
                        next[si] = if end > pos { end } else { pos + c0.map_or(1, |c| c.len_utf8()) };
                    }
                }
                i = j;
            }
        }
        out
    }
}

/// The matches of a global JavaScript regex, which keeps an empty match right after another match.
fn js_captures<'t>(re: &Regex, text: &'t str) -> impl Iterator<Item = fancy_regex::Captures<'t>> {
    let re = re.clone();
    let mut pos = 0;
    std::iter::from_fn(move || {
        if pos > text.len() {
            return None;
        }
        let caps = re.captures_from_pos(text, pos).ok()??;
        let m = caps.get(0).unwrap();
        pos = if m.end() > m.start() { m.end() } else { m.end() + text[m.end()..].chars().next().map_or(1, |c| c.len_utf8()) };
        Some(caps)
    })
}

/// Fails like `censored` and `watched` would, without building the word sets.
pub fn check(options: &Value) -> Result<(), String> {
    let plain = |source: &str| WordSet::parse_with(source, false, true).is_some();
    for entry in options.get("censoredRegexp").and_then(|v| v.as_array()).into_iter().flatten() {
        if let Some((source, opts)) = entry.as_object().and_then(|o| o.iter().next()) {
            if !plain(source) {
                jsregex::compile(source, !case_sensitive(opts)).map_err(|e| format!("censoredRegexp {e}"))?;
            }
        }
    }
    for key in ["watchedWordsReplace", "watchedWordsLink"] {
        for (source, opts) in options.get(key).and_then(|v| v.as_object()).into_iter().flatten() {
            let ignore_case = !case_sensitive(opts);
            if let Some(r) = opts.get("regexp").and_then(|v| v.as_str()) {
                jsregex::compile(r, ignore_case).map_err(|e| format!("watched words {e}"))?;
            }
            if !plain(source) {
                jsregex::compile(source, ignore_case).map_err(|e| format!("watched words {e}"))?;
            }
        }
    }
    Ok(())
}

fn case_sensitive(options: &Value) -> bool {
    options.get("case_sensitive").and_then(|v| v.as_bool()).unwrap_or(false)
}

pub enum Censor {
    Words(Scanner),
    Regex(Regex),
}

/// `censoredRegexp`: `[{source: {case_sensitive}}]`.
pub fn censored(options: &Value) -> Result<Vec<Censor>, String> {
    let mut out = Vec::new();
    for entry in options.get("censoredRegexp").and_then(|v| v.as_array()).into_iter().flatten() {
        if let Some((source, opts)) = entry.as_object().and_then(|o| o.iter().next()) {
            let ignore_case = !case_sensitive(opts);
            out.push(match WordSet::parse(source, ignore_case) {
                Some(set) => Censor::Words(Scanner::new(vec![set])),
                None => Censor::Regex(jsregex::compile(source, ignore_case)?),
            });
        }
    }
    Ok(out)
}

pub struct WatchedWord {
    /// `options.regexp`, which the server leaves out, so it is usually `None` and matches everything.
    word: Option<Regex>,
    /// `None` when the pattern is a word set in `Watched::scanner`.
    pattern: Option<Regex>,
    replacement: String,
    link: bool,
    html: bool,
}

#[derive(Default)]
pub struct Watched {
    words: Vec<WatchedWord>,
    scanner: Scanner,
    /// The word each scanner set belongs to.
    set_word: Vec<usize>,
}

impl Watched {
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }
}

/// `watchedWordsReplace` then `watchedWordsLink`: `{source: {replacement, case_sensitive, html}}`.
pub fn watched(options: &Value) -> Result<Watched, String> {
    let mut words = Vec::new();
    let mut sets = Vec::new();
    let mut set_word = Vec::new();
    for (key, link) in [("watchedWordsReplace", false), ("watchedWordsLink", true)] {
        for (source, opts) in options.get(key).and_then(|v| v.as_object()).into_iter().flatten() {
            let ignore_case = !case_sensitive(opts);
            let word = match opts.get("regexp").and_then(|v| v.as_str()) {
                Some(r) => Some(jsregex::compile(r, ignore_case)?),
                None => None,
            };
            let pattern = match WordSet::parse(source, ignore_case) {
                Some(set) => {
                    sets.push(set);
                    set_word.push(words.len());
                    None
                }
                None => Some(jsregex::compile(source, ignore_case)?),
            };
            words.push(WatchedWord {
                word,
                pattern,
                replacement: match opts.get("replacement") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => "undefined".into(),
                    Some(v) => v.to_string(),
                },
                link,
                html: !link && opts.get("html").and_then(|v| v.as_bool()).unwrap_or(false),
            });
        }
    }
    Ok(Watched { words, scanner: Scanner::new(sets), set_word })
}

/// `censorFn`: each letter of the captured word becomes the replacement letter.
fn censor_text(text: &str, censors: &[Censor]) -> String {
    let mut text = text.to_string();
    for censor in censors {
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        match censor {
            Censor::Words(scanner) => {
                for (start, end) in scanner.scan(&text, &[false], usize::MAX).remove(0) {
                    out.push_str(&text[last..start]);
                    out.push_str(&CENSOR_LETTER.repeat(text[start..end].encode_utf16().count()));
                    last = end;
                }
            }
            Censor::Regex(re) => {
                for caps in js_captures(re, &text) {
                    let full = caps.get(0).unwrap();
                    let word = (1..caps.len()).find_map(|i| caps.get(i)).map(|m| m.as_str()).unwrap_or(&text);
                    out.push_str(&text[last..full.start()]);
                    out.push_str(&full.as_str().replacen(word, &CENSOR_LETTER.repeat(word.encode_utf16().count()), 1));
                    last = full.end();
                }
            }
        }
        out.push_str(&text[last..]);
        text = out;
    }
    text
}

fn censor_tokens(tokens: &mut [Token], censors: &[Censor]) {
    for token in tokens {
        if token.is("html_raw") {
            continue;
        }
        if !token.content.is_empty() {
            token.content = censor_text(&token.content, censors);
        }
        if let Some(children) = token.children.as_mut() {
            censor_tokens(children, censors);
        }
    }
}

pub fn censor_rule(state: &mut StateCore) {
    let censors = &state.md.discourse.censored;
    censor_tokens(&mut state.tokens, censors);
}

/// (index, matched text, word) in index order, as `findAllMatches` collects them.
fn find_all_matches(text: &str, watched: &Watched) -> Vec<(usize, String, usize)> {
    let words = &watched.words;
    let enabled: Vec<bool> = words.iter().map(|w| w.word.as_ref().is_none_or(|re| re.is_match(text).unwrap_or(false))).collect();
    let skip: Vec<bool> = watched.set_word.iter().map(|&w| !enabled[w]).collect();
    let mut by_set = watched.scanner.scan(text, &skip, MAX_MATCHES).into_iter();
    let mut set_matches: Vec<Vec<(usize, usize)>> = vec![Vec::new(); words.len()];
    for &w in &watched.set_word {
        set_matches[w] = by_set.next().unwrap();
    }
    let mut matches = Vec::new();
    for (wi, w) in words.iter().enumerate() {
        if matches.len() >= MAX_MATCHES {
            break;
        }
        if !enabled[wi] {
            continue;
        }
        match &w.pattern {
            None => {
                for &(start, end) in &set_matches[wi] {
                    matches.push((start, text[start..end].to_string(), wi));
                    if matches.len() >= MAX_MATCHES {
                        break;
                    }
                }
            }
            Some(pattern) => {
                for caps in js_captures(pattern, text) {
                    let whole = caps.get(0).unwrap();
                    let group = caps.get(1).map_or("undefined", |m| m.as_str());
                    let offset = whole.as_str().find(group).unwrap_or(0);
                    matches.push((whole.start() + offset, group.to_string(), wi));
                    if matches.len() >= MAX_MATCHES {
                        break;
                    }
                }
            }
        }
    }
    matches.sort_by_key(|m| m.0);
    matches
}

fn is_link_open(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 3 && b[..2].eq_ignore_ascii_case(b"<a") && s[2..].chars().next().is_some_and(|c| c == '>' || is_js_space(c))
}

fn is_link_close(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 3 || !b[..3].eq_ignore_ascii_case(b"</a") {
        return false;
    }
    s[3..].trim_start_matches(is_js_space).starts_with('>')
}

fn has_class(t: &Token, names: &[&str]) -> bool {
    t.attrs.iter().any(|(k, v)| k == "class" && names.contains(&v.as_str()))
}

pub fn watched_rule(state: &mut StateCore) {
    let md = state.md;
    let words = &md.discourse.watched;
    let previewing = md.discourse.previewing;
    let mut cache: HashMap<String, Vec<(usize, String, usize)>> = HashMap::new();
    for j in 0..state.tokens.len() {
        if !state.tokens[j].is("inline") {
            continue;
        }
        let Some(mut tokens) = state.tokens[j].children.take() else { continue };
        let mut html_link_level = 0i32;

        const NONE: u8 = 0;
        const MENTION: u8 = 1;
        const HASHTAG_LINK: u8 = 2;
        const HASHTAG_SPAN: u8 = 3;
        let (mut last_type, mut icon_span) = (NONE, false);
        for t in tokens.iter_mut() {
            if t.is("mention_open") {
                last_type = MENTION;
            } else if (t.is("link_open") || t.is("span_open")) && has_class(t, &["hashtag", "hashtag-cooked", "hashtag-raw"]) {
                last_type = if t.is("link_open") { HASHTAG_LINK } else { HASHTAG_SPAN };
            }
            if t.is("span_open") && has_class(t, &["hashtag-icon-placeholder"]) {
                icon_span = true;
            }
            if last_type != NONE {
                t.skip_replace = true;
            }
            if (last_type == MENTION && t.is("mention_close"))
                || (last_type == HASHTAG_LINK && t.is("link_close"))
                || (last_type == HASHTAG_SPAN && t.is("span_close") && !icon_span)
            {
                last_type = NONE;
            }
        }

        let mut replacements = Vec::new();
        let mut i = tokens.len() as isize - 1;
        while i >= 0 {
            let iu = i as usize;
            if tokens[iu].is("link_close") {
                let level = tokens[iu].level;
                i -= 1;
                while i >= 0 && tokens[i as usize].level != level && !tokens[i as usize].is("link_open") {
                    i -= 1;
                }
                i -= 1;
                continue;
            }
            if tokens[iu].is("html_inline") {
                if is_link_open(&tokens[iu].content) && html_link_level > 0 {
                    html_link_level -= 1;
                }
                if is_link_close(&tokens[iu].content) {
                    html_link_level += 1;
                }
            }
            if tokens[iu].skip_replace || !tokens[iu].is("text") {
                i -= 1;
                continue;
            }
            let text = tokens[iu].content.clone();
            let matches = cache.entry(text.clone()).or_insert_with(|| find_all_matches(&text, words)).clone();
            if matches.is_empty() {
                i -= 1;
                continue;
            }
            let mut nodes = Vec::new();
            let mut level = tokens[iu].level;
            let mut last_pos = 0;
            for (index, matched, w) in matches {
                let w = &words.words[w];
                if index < last_pos {
                    continue;
                }
                if index > last_pos {
                    let mut t = Token::text(&text[last_pos..index]);
                    t.level = level;
                    nodes.push(t);
                }
                if w.link {
                    let url = md.normalize_link(&w.replacement);
                    if html_link_level == 0 && md.validate_link(&url) {
                        let mut t = Token::new("link_open", "a", 1);
                        t.attrs = vec![("href".into(), url)];
                        if previewing {
                            t.attrs.push(("data-word".into(), String::new()));
                        }
                        t.level = level;
                        level += 1;
                        t.markup = "linkify".into();
                        t.info = "auto".into();
                        nodes.push(t);
                        let mut t = Token::text(matched.clone());
                        t.level = level;
                        nodes.push(t);
                        let mut t = Token::new("link_close", "a", -1);
                        level -= 1;
                        t.level = level;
                        t.markup = "linkify".into();
                        t.info = "auto".into();
                        nodes.push(t);
                    }
                } else {
                    let mut t = Token::new(if w.html { "html_inline" } else { "text" }, "", 0);
                    t.content = w.replacement.clone();
                    t.level = level;
                    nodes.push(t);
                }
                last_pos = index + matched.len();
            }
            if last_pos < text.len() {
                let mut t = Token::text(&text[last_pos..]);
                t.level = level;
                nodes.push(t);
            }
            replacements.push((iu, nodes));
            i -= 1;
        }
        state.tokens[j].children = Some(replace_tokens(tokens, replacements));
    }
}

enum EmojiPattern {
    Words(usize),
    Regex(Regex),
}

/// `watchedWordsReplace` as `applyEmoji` uses it: each source as a case-sensitive regex without the `u` flag.
#[derive(Default)]
pub struct EmojiWords {
    words: Vec<(EmojiPattern, String)>,
    scanner: Scanner,
}

pub fn emoji_words(options: &Value) -> EmojiWords {
    let mut words = Vec::new();
    let mut sets = Vec::new();
    for (source, opts) in options.get("watchedWordsReplace").and_then(|v| v.as_object()).into_iter().flatten() {
        let pattern = match WordSet::parse_with(source, false, false) {
            Some(set) => {
                sets.push(set);
                EmojiPattern::Words(sets.len() - 1)
            }
            None => match jsregex::compile(source, false) {
                Ok(re) => EmojiPattern::Regex(re),
                Err(_) => continue,
            },
        };
        let replacement = match opts.get("replacement") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => "undefined".into(),
            Some(v) => v.to_string(),
        };
        words.push((pattern, replacement));
    }
    EmojiWords { words, scanner: Scanner::new(sets) }
}

impl EmojiWords {
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// The first group and the end of the match at or after `from`.
    fn find_at<'t>(&self, pattern: &EmojiPattern, text: &'t str, from: usize) -> Option<(&'t str, usize)> {
        match pattern {
            EmojiPattern::Words(i) => self.scanner.sets[*i].find_at(text, from).map(|(s, e)| (&text[s..e], e)),
            EmojiPattern::Regex(re) => {
                let caps = re.captures_from_pos(text, from).ok()??;
                Some((caps.get(1).map_or("undefined", |m| m.as_str()), caps.get(0).unwrap().end()))
            }
        }
    }

    /// The loop in `applyEmoji`: one `exec` and one string `replace` for each match a word has before its own replacements.
    pub fn apply(&self, mut content: String) -> String {
        let skip = vec![false; self.scanner.sets.len()];
        let counts: Vec<usize> = self.scanner.scan(&content, &skip, usize::MAX).iter().map(|m| m.len()).collect();
        let mut changed = false;
        for (pattern, replacement) in &self.words {
            let count = match pattern {
                EmojiPattern::Words(i) if changed => self.scanner.sets[*i].count(&content),
                EmojiPattern::Words(i) => counts[*i],
                EmojiPattern::Regex(re) => js_captures(re, &content).count(),
            };
            let mut last_index = 0usize;
            for _ in 0..count {
                let from = utf16_to_byte(&content, last_index);
                match from.and_then(|from| self.find_at(pattern, &content, from)) {
                    Some((group, end)) => {
                        last_index = js_len(&content[..end]);
                        content = replace_first(&content, group, replacement);
                        changed = true;
                    }
                    None => last_index = 0,
                }
            }
        }
        content
    }
}

/// `String.prototype.replace` with a string pattern and a replacement string.
fn replace_first(text: &str, search: &str, replacement: &str) -> String {
    let Some(at) = text.find(search) else { return text.to_string() };
    let after = at + search.len();
    let mut out = String::with_capacity(text.len() + replacement.len());
    out.push_str(&text[..at]);
    let mut chars = replacement.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '$' {
            match chars.peek() {
                Some('$') => out.push('$'),
                Some('&') => out.push_str(search),
                Some('`') => out.push_str(&text[..at]),
                Some('\'') => out.push_str(&text[after..]),
                _ => {
                    out.push('$');
                    continue;
                }
            }
            chars.next();
            continue;
        }
        out.push(c);
    }
    out.push_str(&text[after..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards_match_like_a_backtracking_regex() {
        let boundary = r"[\p{L}\p{M}\p{N}\p{Pc}]";
        let leading = format!(r"(?:(?<!\S)\S*|(?<=\S)(?:(?![\u4E00-\u9FFF]){boundary})*)");
        let source = |words: &str| {
            format!(r"(?:(?<!{boundary})|(?<=[\u4E00-\u9FFF])|(?=[\u4E00-\u9FFF]))({words})(?:(?!{boundary})|(?=[\u4E00-\u9FFF])|(?<=[\u4E00-\u9FFF]))")
        };
        let mut state = 1u32;
        let mut next = |n: usize| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) as usize % n
        };
        for words in
            [r"\S*ab", r"a\S*b", r"a\S*b\S*c", r"\S*a\S*", r"\S*a\S*b\S*\.", r"b\S*|\S*c|ab", r"a\S{0,2}b", r"Lb", r"La\S{0,3}c\S*", r"L", r"Lc|a\S{0,1}\.|Lb"]
        {
            let words = words.replace('L', &leading);
            let set = WordSet::parse(&source(&words), true).unwrap();
            let re = jsregex::compile(&source(&words), true).unwrap();
            let scanner = Scanner::new(vec![set]);
            for _ in 0..200 {
                let text: String = (0..next(16)).map(|_| ['a', 'b', 'c', ' ', '.', '中', 'é'][next(7)]).collect();
                let expected: Vec<(usize, usize)> = js_captures(&re, &text).map(|c| c.get(0).unwrap()).map(|m| (m.start(), m.end())).collect();
                assert_eq!(scanner.scan(&text, &[false], usize::MAX).remove(0), expected, "{words} on {text:?}");
            }
        }
    }

    #[test]
    fn ascii_fold_classes_match_regex_syntax() {
        for c in (0u8..128).map(char::from) {
            let mut class = ClassUnicode::new([ClassUnicodeRange::new(c, c)]);
            class.case_fold_simple();
            let expected: Vec<char> = class.iter().flat_map(|r| r.start()..=r.end()).collect();
            let mut got = fold_class(c);
            got.sort();
            assert_eq!(got, expected, "{c:?}");
        }
    }
}
