//! features/emoji.js and the parts of pretty-text/emoji.ts it uses.

use super::EngineConfig;
use crate::gen::emoji_data::*;
use crate::mdit::token::Token;
use crate::mdit::utils::{is_punct_code, is_space};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

struct Data {
    names: HashSet<&'static str>,
    aliases: HashMap<&'static str, &'static str>,
    sequences: HashMap<char, Vec<&'static str>>,
    /// ASCII characters that start a sequence, as a bit set.
    ascii_starts: u128,
    /// The smallest non-ASCII character that starts a sequence.
    min_start: char,
}

impl Data {
    #[inline]
    fn may_start(&self, c: char) -> bool {
        if c.is_ascii() {
            self.ascii_starts >> c as u32 & 1 == 1
        } else {
            c >= self.min_start
        }
    }
}

static DATA: LazyLock<Data> = LazyLock::new(|| {
    let mut sequences: HashMap<char, Vec<&'static str>> = HashMap::new();
    for s in EMOJI_SEQUENCES {
        if let Some(c) = s.chars().next() {
            sequences.entry(c).or_default().push(s);
        }
    }
    for v in sequences.values_mut() {
        v.sort_by(|a, b| b.len().cmp(&a.len()));
    }
    let ascii_starts = sequences.keys().filter(|c| c.is_ascii()).fold(0u128, |m, c| m | 1 << *c as u32);
    let min_start = sequences.keys().copied().filter(|c| !c.is_ascii()).min().unwrap_or(char::MAX);
    Data { names: EMOJI_NAMES.iter().copied().collect(), aliases: EMOJI_ALIASES.iter().copied().collect(), sequences, ascii_starts, min_start }
});

#[derive(Default)]
struct TrieNode {
    children: Vec<(u16, TrieNode)>,
    value: Option<String>,
}

pub struct Translations {
    root: TrieNode,
    /// ASCII code units that start a translation, as a bit set.
    ascii_starts: u128,
}

impl Translations {
    /// The trie for these custom translations; the one without any is shared.
    pub fn shared(custom: &[(String, String)]) -> std::sync::Arc<Translations> {
        static DEFAULT: LazyLock<std::sync::Arc<Translations>> = LazyLock::new(|| std::sync::Arc::new(Translations::new(&[])));
        if custom.is_empty() {
            DEFAULT.clone()
        } else {
            std::sync::Arc::new(Translations::new(custom))
        }
    }

    pub fn new(custom: &[(String, String)]) -> Translations {
        let mut all: Vec<(String, String)> = EMOJI_TRANSLATIONS.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        for (k, v) in custom {
            if let Some(e) = all.iter_mut().find(|(n, _)| n == k) {
                e.1 = v.clone();
            } else {
                all.push((k.clone(), v.clone()));
            }
        }
        let mut root = TrieNode::default();
        // `lastNode` outlives each key, as in the original.
        let mut last_path: Vec<usize> = Vec::new();
        for (k, v) in all {
            let mut node = &mut root;
            let mut path = Vec::new();
            for code in k.encode_utf16() {
                let idx = match node.children.iter().position(|(c, _)| *c == code) {
                    Some(i) => i,
                    None => {
                        node.children.push((code, TrieNode::default()));
                        let i = node.children.len() - 1;
                        path.push(i);
                        last_path = path.clone();
                        node = &mut node.children[i].1;
                        continue;
                    }
                };
                path.push(idx);
                node = &mut node.children[idx].1;
            }
            let mut n = &mut root;
            for &i in &last_path {
                n = &mut n.children[i].1;
            }
            if !last_path.is_empty() {
                n.value = Some(v);
            }
        }
        let ascii_starts = root.children.iter().filter(|(c, _)| *c < 128).fold(0u128, |m, (c, _)| m | 1 << *c);
        Translations { root, ascii_starts }
    }

    #[inline]
    fn starts(&self, u: u16) -> bool {
        if u < 128 {
            self.ascii_starts >> u & 1 == 1
        } else {
            self.root.children.iter().any(|(c, _)| *c == u)
        }
    }
}

pub fn is_custom(code: &str, cfg: &EngineConfig) -> bool {
    cfg.custom_emoji.contains_key(&code.to_lowercase())
}

pub fn build_url(code: &str, cfg: &EngineConfig) -> Option<String> {
    let code = code.to_lowercase();
    let mut url = cfg.custom_emoji.get(&code).cloned();
    if url.is_none() && !cfg.emoji_set.is_empty() {
        let no_tone = code.split(':').find(|s| !s.is_empty()).unwrap_or("");
        if !no_tone.is_empty() && (DATA.names.contains(no_tone) || DATA.aliases.contains_key(no_tone)) {
            let base = if cfg.emoji_cdn_url.is_empty() { "/images/emoji" } else { cfg.emoji_cdn_url.as_str() };
            let path = code.replacen(":t", "/", 1);
            url = Some(cfg.paths.get_url(&format!("{base}/{}/{path}.png", cfg.emoji_set)));
        }
    }
    url.map(|u| format!("{u}?v=16"))
}

pub fn get_url(url: &str, base_uri: &str) -> String {
    if url.is_empty() {
        return url.to_string();
    }
    let b = url.as_bytes();
    if url != "/" && !(b[0] == b'/' && b.len() > 1 && b[1] != b'/') {
        return url.to_string();
    }
    if url.starts_with(&format!("{base_uri}/")) || url == base_uri {
        return url.to_string();
    }
    format!("{base_uri}{url}")
}

/// `emojiUnicodeReplacer` from the Ruby interface.
pub fn replace_unicode(text: &str, map: &HashMap<String, String>) -> Option<String> {
    if text.is_ascii() || map.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut last = 0;
    let mut i = 0;
    let mut changed = false;
    while i < text.len() {
        let c = text[i..].chars().next().unwrap();
        let mut matched = None;
        if !DATA.may_start(c) {
            i += c.len_utf8();
            continue;
        }
        if let Some(cands) = DATA.sequences.get(&c) {
            matched = cands.iter().find(|s| text[i..].starts_with(**s)).copied();
        }
        let Some(m) = matched else {
            i += c.len_utf8();
            continue;
        };
        let rep = map.get(m).or_else(|| m.strip_suffix('\u{FE0F}').and_then(|s| map.get(s)));
        if let Some(name) = rep {
            out.push_str(&text[last..i]);
            let prev_word = text[..i].bytes().next_back().map(|b| b.is_ascii_alphanumeric() || b == b'_').unwrap_or(false);
            if prev_word {
                out.push('\u{200B}');
            }
            out.push(':');
            out.push_str(name);
            out.push(':');
            last = i + m.len();
            changed = true;
        }
        i += m.len();
    }
    out.push_str(&text[last..]);
    if out.contains('\u{FE0F}') {
        out = out.replace('\u{FE0F}', "");
        changed = true;
    }
    changed.then_some(out)
}

fn valid_preceding(code: u32) -> bool {
    is_space(code) || is_punct_code(code) || code == 0x200B
}

fn emoji_token(name: &str, cfg: &EngineConfig) -> Option<Token> {
    let code = name.to_lowercase();
    let url = build_url(&code, cfg)?;
    let title = format!(":{code}:");
    let class = if is_custom(&code, cfg) { "emoji emoji-custom" } else { "emoji" };
    let mut t = Token::new("emoji", "img", 0);
    t.attrs = vec![
        ("src".into(), url),
        ("title".into(), title.clone()),
        ("class".into(), class.into()),
        ("alt".into(), title),
        ("loading".into(), "lazy".into()),
        ("width".into(), "20".into()),
        ("height".into(), "20".into()),
    ];
    Some(t)
}

const MAX_NAME_LENGTH: usize = 60;

/// `getEmojiName` over UTF-16 units; returns the name's unit range.
fn emoji_name(u: &[u16], pos: usize, inline: bool) -> Option<(usize, usize)> {
    let at = |i: usize| u.get(i).copied().map(|x| x as u32);
    if at(pos) != Some(58) {
        return None;
    }
    if pos > 0 && !inline && !valid_preceding(u[pos - 1] as u32) {
        return None;
    }
    let pos = pos + 1;
    if at(pos) == Some(58) {
        return None;
    }
    let mut length = 0;
    while length < MAX_NAME_LENGTH {
        length += 1;
        if at(pos + length) == Some(58) {
            let s = pos + length + 1;
            if u.len() >= s + 3 && u[s] == b't' as u16 && (b'2' as u16..=b'6' as u16).contains(&u[s + 1]) && u[s + 2] == b':' as u16 {
                length += 3;
            }
            break;
        }
        if pos + length > u.len() {
            return None;
        }
    }
    if length == MAX_NAME_LENGTH {
        return None;
    }
    Some((pos, (pos + length).min(u.len())))
}

fn by_translation(u: &[u16], start: usize, tr: &Translations, cfg: &EngineConfig) -> Option<(usize, Token)> {
    if !tr.starts(*u.get(start)?) {
        return None;
    }
    let mut node = &tr.root;
    let mut pos = start;
    let mut found: Option<&String> = None;
    while !node.children.is_empty() && pos < u.len() {
        let code = u[pos];
        let (_, n) = node.children.iter().find(|(c, _)| *c == code)?;
        found = n.value.as_ref();
        node = n;
        pos += 1;
    }
    let found = found?;
    if start > 0 && !valid_preceding(u[start - 1] as u32) {
        return None;
    }
    if pos < u.len() && !is_space(u[pos] as u32) {
        return None;
    }
    let t = emoji_token(found, cfg)?;
    Some((pos, t))
}

fn could_have_emoji(content: &str, shortcuts: bool, tr: &Translations) -> bool {
    if content.contains(':') {
        return true;
    }
    shortcuts && content.encode_utf16().any(|u| tr.starts(u))
}

pub fn apply(content: &str, cfg: &EngineConfig, tr: &Translations) -> Option<Vec<Token>> {
    let mut content: Cow<str> = replace_unicode(content, &cfg.emoji_unicode_replacements).map_or(Cow::Borrowed(content), Cow::Owned);
    if !content.is_empty() && !cfg.emoji_watched.is_empty() {
        content = Cow::Owned(cfg.emoji_watched.apply(content.into_owned()));
    }
    for e in &cfg.emoji_deny_list {
        let t = format!(":{e}:");
        if content.contains(&t) {
            content = Cow::Owned(content.replace(&t, ""));
        }
    }
    if !could_have_emoji(&content, cfg.emoji_rule_shortcuts, tr) {
        return None;
    }
    let u: Vec<u16> = content.encode_utf16().collect();
    let mut result: Vec<Token> = Vec::new();
    let mut start = 0usize;
    let mut end = u.len();
    let mut i = 0usize;
    while i + 1 < u.len() {
        let mut offset = 0;
        let mut token = None;
        if let Some((s, e)) = emoji_name(&u, i, cfg.emoji_rule_inline) {
            let name = String::from_utf16_lossy(&u[s..e]);
            if !name.is_empty() {
                token = emoji_token(&name, cfg);
                if token.is_some() {
                    offset = (e - s) + 2;
                }
            }
        }
        if cfg.emoji_rule_shortcuts && token.is_none() {
            if let Some((p, t)) = by_translation(&u, i, tr, cfg) {
                offset = p - i;
                token = Some(t);
            }
        }
        if let Some(t) = token {
            if i > start {
                result.push(Token::text(String::from_utf16_lossy(&u[start..i])));
            }
            result.push(t);
            start = i + offset;
            end = start;
            i += offset;
            continue;
        }
        i += 1;
    }
    if result.is_empty() {
        return None;
    }
    if end < u.len() {
        result.push(Token::text(String::from_utf16_lossy(&u[end..])));
    }
    if result.len() <= 5 && result[0].is("emoji") && result.last().unwrap().is("emoji") && result.iter().filter(|r| r.is("emoji")).count() <= 3 {
        let mut only = true;
        for (idx, t) in result.iter().enumerate() {
            if !t.is("emoji") && !t.is("text") {
                only = false;
            }
            if t.is("text") && ((idx > 0 && !result[idx - 1].is("emoji")) || t.content != " ") {
                only = false;
            }
            if !only {
                break;
            }
        }
        if only {
            for r in result.iter_mut().filter(|r| r.is("emoji")) {
                for a in r.attrs.iter_mut() {
                    if a.0 == "class" {
                        a.1 = format!("{} only-emoji", a.1);
                    }
                }
            }
        }
    }
    Some(result)
}

static REPLACEMENTS: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| EMOJI_REPLACEMENTS.iter().copied().collect());
static BASE_TRANSLATIONS: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| EMOJI_TRANSLATIONS.iter().copied().collect());

fn sequence_at(text: &str, i: usize) -> Option<&'static str> {
    let c = text[i..].chars().next()?;
    DATA.sequences.get(&c)?.iter().find(|s| text[i..].starts_with(**s)).copied()
}

fn is_ascii_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `isReplaceableInlineEmoji`, given the text before the match.
fn replaceable_after(before: &str, inline: bool) -> bool {
    if inline || before.is_empty() {
        return true;
    }
    let last = before.chars().next_back().unwrap();
    if crate::mdit::utils::is_js_space(last) || ">.,/#!$%^&*;:{}=-_`~()".contains(last) {
        return true;
    }
    before.char_indices().any(|(i, _)| sequence_at(before, i).is_some_and(|s| i + s.len() == before.len()))
}

/// The end of a `textEmojiRegex` match that starts at `i`, a colon.
fn text_emoji_end(text: &str, i: usize, inline: bool) -> Option<usize> {
    let before = text[..i].chars().next_back();
    if !inline && is_ascii_word(before) {
        return None;
    }
    let body_start = i + 1;
    let run: Vec<usize> = text[body_start..]
        .char_indices()
        .take_while(|(_, c)| *c != ':' && !crate::mdit::utils::is_js_space(*c))
        .map(|(j, c)| body_start + j + c.len_utf8())
        .collect();
    for &run_end in run.iter().rev() {
        let rest = &text[run_end..];
        let b = rest.as_bytes();
        let tone = (b.len() >= 3 && b[0] == b':' && b[1] == b't' && b[2].is_ascii_digit()).then_some(run_end + 3);
        for after_tone in tone.into_iter().chain([run_end]) {
            let colon = text[after_tone..].starts_with(':').then_some(after_tone + 1);
            for end in colon.into_iter().chain([after_tone]) {
                if inline || !is_ascii_word(text[end..].chars().next()) == !is_ascii_word(text[..end].chars().next_back()) {
                    return Some(end);
                }
            }
        }
        if inline {
            break;
        }
    }
    None
}

/// `performEmojiUnescape` with the options the quote feature passes.
pub fn unescape(text: &str, cfg: &EngineConfig) -> String {
    let render = |m: &str, before: &str| -> Option<String> {
        let first_unit = m.chars().next().filter(|c| c.len_utf16() == 1).map(|c| &m[..c.len_utf8()]);
        let emoticon = if cfg.emoji_shortcuts { BASE_TRANSLATIONS.get(m).copied() } else { None };
        let unicode = REPLACEMENTS.get(m).or_else(|| first_unit.and_then(|f| REPLACEMENTS.get(f))).copied();
        let value: String = match (emoticon, unicode) {
            (Some(v), _) | (None, Some(v)) => v.to_string(),
            _ => {
                let units: Vec<u16> = m.encode_utf16().collect();
                String::from_utf16_lossy(&units[1.min(units.len())..units.len().saturating_sub(1).max(1)])
            }
        };
        let ending_colon = m.ends_with(':');
        let url = standard_url(&value, cfg)?;
        let replaceable = (emoticon.is_some() || ending_colon || unicode.is_some()) && replaceable_after(before, cfg.inline_emoji);
        replaceable.then(|| format!("<img width=\"20\" height=\"20\" src='{url}' title='{value}' loading='lazy' alt='{value}' class='emoji'>"))
    };

    let mut first = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if let Some(m) = sequence_at(text, i) {
            first.push_str(&render(m, &text[..i]).unwrap_or_else(|| m.to_string()));
            i += m.len();
        } else {
            let c = text[i..].chars().next().unwrap();
            first.push(c);
            i += c.len_utf8();
        }
    }

    // The original reads the text before a match from the unescaped string at the new string's offset.
    let original: Vec<u16> = text.encode_utf16().collect();
    let mut out = String::with_capacity(first.len());
    let (mut i, mut unit) = (0, 0);
    while i < first.len() {
        if first.as_bytes()[i] == b':' {
            if let Some(end) = text_emoji_end(&first, i, cfg.inline_emoji) {
                let m = &first[i..end];
                let before = String::from_utf16_lossy(&original[..unit.min(original.len())]);
                out.push_str(&render(m, &before).unwrap_or_else(|| m.to_string()));
                unit += m.encode_utf16().count();
                i = end;
                continue;
            }
        }
        let c = first[i..].chars().next().unwrap();
        out.push(c);
        unit += c.len_utf16();
        i += c.len_utf8();
    }
    out
}

/// `buildEmojiUrl` without custom emoji.
fn standard_url(code: &str, cfg: &EngineConfig) -> Option<String> {
    if cfg.emoji_set.is_empty() {
        return None;
    }
    let code = code.to_lowercase();
    let no_tone = code.split(':').find(|s| !s.is_empty())?;
    if !(DATA.names.contains(no_tone) || DATA.aliases.contains_key(no_tone)) {
        return None;
    }
    let base = if cfg.emoji_cdn_url.is_empty() { "/images/emoji" } else { cfg.emoji_cdn_url.as_str() };
    let path = code.replacen(":t", "/", 1);
    Some(format!("{}?v=16", cfg.paths.get_url(&format!("{base}/{}/{path}.png", cfg.emoji_set))))
}
